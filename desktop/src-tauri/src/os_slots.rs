// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop's glue to `apprafter-os-slots` (D.4b B9, B15, B16, B30, B55, B82, B88):
//! reads `APPRAFTER_SANDBOX` via [`AllowListEnv::sandbox_for_os_slots`] (in every build) and
//! admits a real OS backend only through [`fence::admit`].

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use apprafter_core::lock::{
    self, AccountChecked, AccountPasswordCheck, BackoffFact, CheckBackend, HostOs, MachineFact,
    PasswordChangedFact, PasswordFact, SlotFacts, WayFacts,
};
use apprafter_core::vault::{MachineId, NewSlot};
use apprafter_core::SecretString;
use apprafter_os_slots::{
    fence, AccountPassword, BackoffState, BackoffWait, CheckOutcome, HostFacts, InputRefused,
    NoMachineId, Os, PasswordChanged, PasswordState, PasswordStatus, SystemHost, Unavailable,
};
use cli_core::{AccountCheckUnavailable, AccountPasswordRefusal, AccountPasswordUnusable};
use zeroize::Zeroizing;

use crate::env::AllowListEnv;

/// This process's account-password backend and host facts.
pub struct OsSlots {
    backend: Backend,
}

enum Backend {
    Absent(Option<fence::Fenced>),
    Ready {
        account: Arc<dyn AccountPassword>,
        host: Arc<dyn HostFacts>,
    },
}

/// The process's OS-slots backend, made once. Unit tests always get an absent backend (G-OS1).
pub fn process() -> Arc<OsSlots> {
    static SLOTS: OnceLock<Arc<OsSlots>> = OnceLock::new();
    SLOTS
        .get_or_init(|| {
            if cfg!(test) {
                return Arc::new(OsSlots::absent());
            }
            let env = AllowListEnv::from_process(cfg!(feature = "test-build"));
            let roots: Option<Vec<PathBuf>> = env
                .sandbox_for_os_slots()
                .map(|raw| std::env::split_paths(&raw).collect());
            Arc::new(admit_real(roots.as_deref(), env.wsl_interop()))
        })
        .clone()
}

impl OsSlots {
    /// No backend: every fact is unknown and nothing touches the host account DB.
    pub fn absent() -> OsSlots {
        OsSlots {
            backend: Backend::Absent(None),
        }
    }

    /// Construct over an explicit backend + host pair (stand-in or admitted real backend).
    pub fn over(account: Arc<dyn AccountPassword>, host: Arc<dyn HostFacts>) -> OsSlots {
        OsSlots {
            backend: Backend::Ready { account, host },
        }
    }

    pub fn account_name(&self) -> Option<String> {
        match &self.backend {
            Backend::Absent(_) => None,
            Backend::Ready { account, .. } => account.account_name(),
        }
    }

    pub fn fenced_by(&self) -> Option<String> {
        match &self.backend {
            Backend::Absent(fenced) => fenced.as_ref().map(ToString::to_string),
            Backend::Ready { .. } => None,
        }
    }
}

/// G-OS1 (`ADMIT_WRAPPERS`): only this wrapper calls `fence::admit` in desktop production code.
fn admit_real(sandbox_roots: Option<&[PathBuf]>, wsl_interop: bool) -> OsSlots {
    match fence::admit(sandbox_roots) {
        Ok(admitted) => OsSlots::over(Arc::new(admitted), Arc::new(SystemHost::new(wsl_interop))),
        Err(fenced) => OsSlots {
            backend: Backend::Absent(Some(fenced)),
        },
    }
}

impl fmt::Debug for OsSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let backend = match self.backend {
            Backend::Absent(_) => "absent",
            Backend::Ready { .. } => "ready",
        };
        f.debug_struct("OsSlots")
            .field("backend", &backend)
            .finish()
    }
}

impl SlotFacts for OsSlots {
    fn os(&self) -> HostOs {
        match &self.backend {
            Backend::Absent(_) => HostOs::this(),
            Backend::Ready { account, .. } => host_os(account.os()),
        }
    }

    fn machine_id(&self) -> MachineFact {
        match &self.backend {
            Backend::Absent(_) => MachineFact::Unknown,
            Backend::Ready { host, .. } => machine_fact(host.machine_id()),
        }
    }

    fn machine_id_may_change(&self) -> Option<bool> {
        match &self.backend {
            Backend::Absent(_) => None,
            Backend::Ready { host, .. } => Some(host.environment().machine_id_may_change()),
        }
    }

    fn account_password_changed(&self) -> PasswordChangedFact {
        match &self.backend {
            Backend::Absent(_) => PasswordChangedFact::Unknown,
            Backend::Ready { account, .. } => changed_fact(account.password_status().changed),
        }
    }
}

impl WayFacts for OsSlots {
    fn fenced(&self) -> bool {
        matches!(self.backend, Backend::Absent(_))
    }

    fn account_check(&self) -> CheckBackend {
        match &self.backend {
            Backend::Absent(_) => CheckBackend::NoAccount,
            Backend::Ready { account, .. } => check_backend(account.backend()),
        }
    }

    fn backoff(&self) -> BackoffFact {
        match &self.backend {
            Backend::Absent(_) => BackoffFact::NoRecord,
            Backend::Ready { account, .. } => {
                let now = SystemTime::now();
                backoff_fact(account.backoff(now), now)
            }
        }
    }

    fn password_status(&self) -> PasswordFact {
        match &self.backend {
            Backend::Absent(_) => PasswordFact::Unknown,
            Backend::Ready { account, .. } => password_fact(account.password_status()),
        }
    }
}

impl AccountPasswordCheck for OsSlots {
    fn check(&self, typed: &SecretString, machine: &MachineId) -> AccountChecked {
        let Backend::Ready { account, host } = &self.backend else {
            return AccountChecked::Refused {
                reason: AccountPasswordRefusal::Unavailable {
                    what: AccountCheckUnavailable::NoAccount,
                },
                messages: Vec::new(),
            };
        };
        let now = SystemTime::now();
        let checked = account.check(&Zeroizing::new(typed.expose().to_owned()), now);
        match refusal(checked.outcome, now) {
            None => AccountChecked::Verified(NewSlot::OsPassword {
                secret: typed.clone(),
                label: lock::account_password_label(
                    &account
                        .account_name()
                        .unwrap_or_else(|| "this account".to_owned()),
                    &host
                        .host_name()
                        .unwrap_or_else(|| "this computer".to_owned()),
                ),
                enrolled_at: unix_seconds(now),
                machine: machine.clone(),
            }),
            Some(reason) => AccountChecked::Refused {
                reason,
                messages: checked.messages,
            },
        }
    }
}

fn host_os(os: Os) -> HostOs {
    match os {
        Os::Linux => HostOs::Linux,
        Os::Macos => HostOs::Macos,
        Os::Windows => HostOs::Windows,
    }
}

fn machine_fact(read: Result<apprafter_os_slots::MachineId, NoMachineId>) -> MachineFact {
    match read.map(|id| MachineId::new(id.expose())) {
        Ok(Ok(id)) => MachineFact::Id(id),
        Ok(Err(_)) | Err(_) => MachineFact::NoId,
    }
}

fn check_backend(answer: Result<(), Unavailable>) -> CheckBackend {
    match answer {
        Ok(()) => CheckBackend::Ready,
        Err(Unavailable::NoLibpam { .. }) => CheckBackend::NoLibpam,
        Err(Unavailable::NoService) => CheckBackend::NoService,
        Err(Unavailable::NoAccount) => CheckBackend::NoAccount,
        Err(Unavailable::NoNewPrivs) => CheckBackend::NoNewPrivs,
        Err(
            Unavailable::NoCheckRoute
            | Unavailable::NotOnThisOs
            | Unavailable::NoBackoffRecord { .. },
        ) => CheckBackend::NoCheckRoute,
    }
}

fn wait_secs(wait: BackoffWait, now: SystemTime) -> Option<u64> {
    wait.until.map(|until| seconds_until(now, until))
}

fn backoff_fact(state: Result<BackoffState, Unavailable>, now: SystemTime) -> BackoffFact {
    match state {
        Ok(BackoffState::Clear) => BackoffFact::Clear,
        Ok(BackoffState::Wait(wait)) => BackoffFact::Wait {
            wait_secs: wait_secs(wait, now),
        },
        Err(_) => BackoffFact::NoRecord,
    }
}

fn password_fact(status: PasswordStatus) -> PasswordFact {
    match status.state {
        PasswordState::Usable => PasswordFact::Usable,
        PasswordState::Locked | PasswordState::Empty => PasswordFact::NoPassword,
        PasswordState::Unknown => PasswordFact::Unknown,
    }
}

fn changed_fact(changed: PasswordChanged) -> PasswordChangedFact {
    match changed {
        PasswordChanged::Day { days_since_epoch } => PasswordChangedFact::Day { days_since_epoch },
        PasswordChanged::At { unix_seconds } => PasswordChangedFact::At { unix_seconds },
        PasswordChanged::Unknown => PasswordChangedFact::Unknown,
    }
}

fn refusal(outcome: CheckOutcome, now: SystemTime) -> Option<AccountPasswordRefusal> {
    let unavailable = |what| AccountPasswordRefusal::Unavailable { what };
    Some(match outcome {
        CheckOutcome::Verified => return None,
        CheckOutcome::Wrong => AccountPasswordRefusal::Wrong,
        CheckOutcome::NotChecked(_) => AccountPasswordRefusal::NotChecked,
        CheckOutcome::SystemError { name, .. } => {
            unavailable(AccountCheckUnavailable::SystemError {
                name: name.to_owned(),
            })
        }
        CheckOutcome::Refused(InputRefused::Empty) => AccountPasswordRefusal::NoPassword,
        CheckOutcome::Refused(InputRefused::ContainsNul) => AccountPasswordRefusal::Unusable {
            why: AccountPasswordUnusable::ContainsNul,
        },
        CheckOutcome::Backoff(wait) => AccountPasswordRefusal::Backoff {
            wait_secs: wait_secs(wait, now),
        },
        CheckOutcome::Unavailable(why) => unavailable(match why {
            Unavailable::NoLibpam { .. } => AccountCheckUnavailable::NoLibpam,
            Unavailable::NoService => AccountCheckUnavailable::NoService,
            Unavailable::NoAccount => AccountCheckUnavailable::NoAccount,
            Unavailable::NoNewPrivs => AccountCheckUnavailable::NoNewPrivs,
            Unavailable::NoBackoffRecord { .. } => AccountCheckUnavailable::NoBackoffRecord,
            Unavailable::NoCheckRoute | Unavailable::NotOnThisOs => {
                AccountCheckUnavailable::NoCheckRoute
            }
        }),
    })
}

fn seconds_until(now: SystemTime, until: SystemTime) -> u64 {
    let Ok(left) = until.duration_since(now) else {
        return 0;
    };
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

fn unix_seconds(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
pub mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::SystemTime;

    use apprafter_os_slots::{
        AccountPassword, BackoffState, CheckOutcome, Environment, HostFacts, MachineId,
        NoMachineId, Os, PasswordChanged, PasswordCheck, PasswordState, PasswordStatus,
        Unavailable,
    };
    use zeroize::Zeroizing;

    use super::OsSlots;

    pub struct FakeSpec {
        pub os: Os,
        pub account_name: Option<String>,
        pub host_name: Option<String>,
        pub machine_id: Result<Vec<u8>, NoMachineId>,
        pub environment: Environment,
        pub backend: Result<(), Unavailable>,
        pub backoff: Result<BackoffState, Unavailable>,
        pub password_status: PasswordStatus,
        pub expected_password: String,
        pub wrong_outcome: Option<CheckOutcome>,
        pub messages: Vec<String>,
        pub check_count: Arc<AtomicUsize>,
    }

    impl Default for FakeSpec {
        fn default() -> Self {
            Self {
                os: Os::Linux,
                account_name: Some("alex".to_owned()),
                host_name: Some("workstation".to_owned()),
                machine_id: Ok(b"0123456789abcdef0123456789abcdef".to_vec()),
                environment: Environment::default(),
                backend: Ok(()),
                backoff: Ok(BackoffState::Clear),
                password_status: PasswordStatus {
                    state: PasswordState::Usable,
                    changed: PasswordChanged::Unknown,
                },
                expected_password: "account-secret".to_owned(),
                wrong_outcome: None,
                messages: Vec::new(),
                check_count: Arc::default(),
            }
        }
    }

    impl FakeSpec {
        pub fn build(self) -> Arc<OsSlots> {
            let host = FakeHost {
                machine_id: self.machine_id.clone(),
                environment: self.environment,
                host_name: self.host_name.clone(),
            };
            let account = FakeAccount {
                os: self.os,
                account_name: self.account_name,
                backend: self.backend,
                backoff: self.backoff,
                password_status: self.password_status,
                expected_password: self.expected_password,
                wrong_outcome: self.wrong_outcome,
                messages: self.messages,
                check_count: self.check_count,
            };
            Arc::new(OsSlots::over(Arc::new(account), Arc::new(host)))
        }
    }

    struct FakeHost {
        machine_id: Result<Vec<u8>, NoMachineId>,
        environment: Environment,
        host_name: Option<String>,
    }

    impl HostFacts for FakeHost {
        fn machine_id(&self) -> Result<MachineId, NoMachineId> {
            self.machine_id.clone().map(MachineId::new)
        }

        fn environment(&self) -> Environment {
            self.environment
        }

        fn host_name(&self) -> Option<String> {
            self.host_name.clone()
        }
    }

    struct FakeAccount {
        os: Os,
        account_name: Option<String>,
        backend: Result<(), Unavailable>,
        backoff: Result<BackoffState, Unavailable>,
        password_status: PasswordStatus,
        expected_password: String,
        wrong_outcome: Option<CheckOutcome>,
        messages: Vec<String>,
        check_count: Arc<AtomicUsize>,
    }

    impl AccountPassword for FakeAccount {
        fn os(&self) -> Os {
            self.os
        }

        fn account_name(&self) -> Option<String> {
            self.account_name.clone()
        }

        fn backend(&self) -> Result<(), Unavailable> {
            self.backend.clone()
        }

        fn backoff(&self, _now: SystemTime) -> Result<BackoffState, Unavailable> {
            self.backoff.clone()
        }

        fn password_status(&self) -> PasswordStatus {
            self.password_status
        }

        fn check(&self, password: &Zeroizing<String>, _now: SystemTime) -> PasswordCheck {
            self.check_count.fetch_add(1, Ordering::SeqCst);
            let outcome = if **password == self.expected_password {
                CheckOutcome::Verified
            } else {
                self.wrong_outcome.clone().unwrap_or(CheckOutcome::Wrong)
            };
            PasswordCheck {
                outcome,
                messages: self.messages.clone(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_slots_stay_fenced_and_unit_test_process_is_absent() {
        let slots = OsSlots::absent();
        assert!(slots.fenced());
        assert!(matches!(slots.machine_id(), MachineFact::Unknown));
        assert_eq!(
            slots.account_password_changed(),
            PasswordChangedFact::Unknown
        );
        assert!(slots.account_name().is_none());
        assert!(slots.fenced_by().is_none());

        let proc_slots = process();
        assert!(proc_slots.fenced());
        assert!(matches!(proc_slots.machine_id(), MachineFact::Unknown));
    }
}
