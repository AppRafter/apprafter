// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The honest capability decision (WI-988): the pure contract between the
//! facts the OS reports and the notice hook and sender the start gets.
//! Nothing here touches Windows, the plugin or COM: the facts are
//! injected — the identity ([`super::identity`]) and the OS's toast
//! setting ([`Setting`]) — so this table compiles and is tested on every
//! OS, while the concrete Windows readers that feed it live behind the
//! parent's `#[cfg(windows)]` native module.
//!
//! The rule keeps the axes apart:
//!
//! - **Identity first**: [`Identity::Development`] (the plugin's path
//!   rule) and [`Identity::Unverified`] (no Start Menu shortcut naming
//!   the configured id was found to target this exe) refuse the route
//!   before and regardless of any status read — a query for ANY supplied
//!   id is not identity proof, so it can never rescue an unclaimed
//!   identity.
//! - **The supplied id's status** decides only for a verified identity:
//!   [`Setting::Enabled`] is [`Capability::Available`]; a typed
//!   [`Denial`] is [`Capability::Denied`]; a failed read is
//!   [`Capability::Indeterminate`]. There is no registry guess and no
//!   absence-of-record interpretation anywhere.
//!
//! Binding a verified installation records a non-prompting [`SettingReader`],
//! not a permission grant. Each actual send reads the current setting; a
//! refusal does not disable future reads. The plugin’s constant desktop
//! permission result is not used.

use std::sync::Arc;

use crate::notifier::runtime::{NoticeHook, NoticeOutcome, NoticePreference, NoticeTransport};

use super::identity::Identity;

/// The single injected reader: the fresh, non-prompting OS toast setting
/// for the supplied id (`ToastNotifier.Setting()` on Windows). One Arc
/// per start serves each send gate; the test
/// fixtures inject a mutable stand-in so deny/allow/revoke run on ONE
/// bound sender.
pub type SettingReader = Arc<dyn Fn() -> Setting + Send + Sync>;

/// The OS's own toast setting for the supplied id, as the real
/// `ToastNotifier.Setting()` read answered — no prompt, no poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// The OS's record enables toasts for this id.
    Enabled,
    /// The OS's record turns this id's toasts off, naming the kind of
    /// denial.
    Disabled(Denial),
    /// The read itself failed (the query errored, or the OS answered a
    /// kind this build does not know): the OS said nothing.
    Failed,
}

/// The kinds of denial `ToastNotifier.Setting()` names, kept typed so the
/// log carries the exact one — the route's word is one refusal, the log
/// line is the detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// Notifications are off for this application.
    ForApplication,
    /// Notifications are off for this user account.
    ForUser,
    /// Group policy turns notifications off.
    ByGroupPolicy,
    /// The app's own manifest turns notifications off.
    ByManifest,
}

/// The start's capability, decided from the injected facts alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The verified installed identity's toasts are on per the OS's own
    /// answer.
    Available,
    /// The OS's own answer turns this id's toasts off.
    Denied,
    /// The status read failed: indeterminate, never granted.
    Indeterminate,
    /// No Start Menu shortcut naming the configured id was verified to
    /// target this exe: the id stays unclaimed — exactly said, never
    /// granted.
    UnverifiedIdentity,
    /// A development binary (`target\debug`/`target\release`): the
    /// configured id is never named from one, and nothing else is read.
    Development,
}

impl Capability {
    /// Whether this capability carries the transport. The ONLY granted
    /// outcome: every other variant stays out of the delivery path.
    pub fn is_available(self) -> bool {
        self == Capability::Available
    }

    /// The fixed refusal word for a capability that is not
    /// [`Capability::Available`]; `None` for the available one (whose live
    /// hook needs no reason).
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Capability::Available => None,
            Capability::Denied => Some(super::DENIED),
            Capability::Indeterminate => Some(super::INDETERMINATE),
            Capability::UnverifiedIdentity => Some(super::UNVERIFIED_IDENTITY),
            Capability::Development => Some(super::DEVELOPMENT_BINARY),
        }
    }
}

/// The decision table: identity first — the veto and the verification
/// decide before and regardless of any status read — then the OS's own
/// answer for the supplied id.
pub fn capability_of(identity: Identity, setting: Setting) -> Capability {
    match identity {
        Identity::Development => Capability::Development,
        Identity::Unverified => Capability::UnverifiedIdentity,
        Identity::Installed => match setting {
            Setting::Enabled => Capability::Available,
            Setting::Disabled(_) => Capability::Denied,
            Setting::Failed => Capability::Indeterminate,
        },
    }
}

/// Identity is fixed for this start; the Windows notification setting is not.
/// Bind a reader for a verified installation, without sampling it until a send.
pub fn hook_of(
    identity: Identity,
    transport: Option<NoticeTransport>,
    reader: SettingReader,
    os_notify: NoticePreference,
) -> NoticeHook {
    match (identity, transport) {
        (Identity::Installed, Some(raw)) => {
            NoticeHook::live(gated_transport(reader, raw), os_notify)
        }
        (Identity::Installed, None) => NoticeHook::unavailable(super::ROUTE_UNBUILT),
        (Identity::Unverified, _) => NoticeHook::unavailable(super::UNVERIFIED_IDENTITY),
        (Identity::Development, _) => NoticeHook::unavailable(super::DEVELOPMENT_BINARY),
    }
}

/// The bound sender: the ONE injected reader wrapped around the raw
/// queue, so every send gates on a FRESH read — deny, allow and revoke
/// are honored at send time, not at bind time. A denied or revoked moment
/// (or a failed read) answers `NoticeOutcome::Unavailable` with the exact
/// word and the raw queue is never invoked; only an `Enabled` read lets
/// the raw queue run. No polling: one read per send attempt.
pub fn gated_transport(reader: SettingReader, raw: NoticeTransport) -> NoticeTransport {
    Arc::new(
        move |notice| match capability_of(Identity::Installed, reader()).refusal() {
            None => raw(notice),
            Some(reason) => NoticeOutcome::Unavailable(reason),
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{
        capability_of, gated_transport, hook_of, Capability, Denial, Setting, SettingReader,
    };
    use crate::notifier::runtime::{NoticeOutcome, NoticePreference, NoticeTransport};
    use crate::notifier::windows_notice::identity::Identity;
    use crate::notifier::words::ApprovalNotice;

    fn notice() -> ApprovalNotice {
        ApprovalNotice {
            target: "prod-eu".into(),
            eligible: 1,
            title: "Approval needed".into(),
            body: "prod-eu: 1 change waits for your approval".into(),
        }
    }

    /// A stand-in raw transport that records its notices and queues.
    fn raw_stand_in() -> (
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        NoticeTransport,
    ) {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&calls);
        let transport = std::sync::Arc::new(move |notice: &ApprovalNotice| {
            recorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(notice.target.clone());
            NoticeOutcome::Queued { id: 7 }
        });
        (calls, transport)
    }

    /// The decision table: identity first, then the OS's answer for the
    /// supplied id.
    #[test]
    fn identity_decides_first_and_a_supplied_id_rescues_nothing() {
        let settings = [
            Setting::Enabled,
            Setting::Disabled(Denial::ForApplication),
            Setting::Failed,
        ];
        for setting in settings {
            assert_eq!(
                capability_of(Identity::Development, setting),
                Capability::Development,
                "the veto decides before any read: {setting:?}"
            );
            assert_eq!(
                capability_of(Identity::Unverified, setting),
                Capability::UnverifiedIdentity,
                "an unverified identity cannot be rescued by any status: {setting:?}"
            );
        }
        assert_eq!(
            capability_of(Identity::Installed, Setting::Enabled),
            Capability::Available,
        );
        for denial in [
            Denial::ForApplication,
            Denial::ForUser,
            Denial::ByGroupPolicy,
            Denial::ByManifest,
        ] {
            assert_eq!(
                capability_of(Identity::Installed, Setting::Disabled(denial)),
                Capability::Denied,
                "{denial:?} is a denial, never a grant"
            );
        }
        assert_eq!(
            capability_of(Identity::Installed, Setting::Failed),
            Capability::Indeterminate,
            "a failed read grants nothing"
        );
        assert!(Capability::Available.is_available());
        for other in [
            Capability::Denied,
            Capability::Indeterminate,
            Capability::UnverifiedIdentity,
            Capability::Development,
        ] {
            assert!(!other.is_available());
            let word = other.refusal().expect("each refusal carries its word");
            assert!(
                !word.to_lowercase().contains("grant"),
                "{word} grants nothing"
            );
        }
        assert!(Capability::Available.refusal().is_none());
    }

    /// Every non-available capability carries its own fixed word, and no
    /// word claims availability or a grant.
    #[test]
    fn every_refusal_has_its_own_word_that_claims_nothing() {
        let words = [
            Capability::Denied.refusal().unwrap(),
            Capability::Indeterminate.refusal().unwrap(),
            Capability::UnverifiedIdentity.refusal().unwrap(),
            Capability::Development.refusal().unwrap(),
            super::super::ROUTE_UNBUILT,
        ];
        assert!(Capability::Available.refusal().is_none());
        for word in &words {
            assert!(!word.is_empty());
            assert!(!word.to_lowercase().contains("grant"));
        }
        let mut sorted = words.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), words.len(), "the words are distinct");
    }

    /// The hook mapping: the transport rides ONLY an available capability;
    /// every other capability is the explicit unavailable hook with its
    /// own word.
    #[test]
    fn the_transport_rides_only_an_available_capability() {
        let preference: NoticePreference = std::sync::Arc::new(|| true);
        let (_, transport) = raw_stand_in();
        let live = hook_of(
            Identity::Installed,
            Some(transport),
            std::sync::Arc::new(|| Setting::Enabled),
            std::sync::Arc::clone(&preference),
        );
        assert_eq!(live.capability(), "available");
        assert!(live.transport.is_some());
        for (identity, word) in [
            (Identity::Unverified, super::super::UNVERIFIED_IDENTITY),
            (Identity::Development, super::super::DEVELOPMENT_BINARY),
        ] {
            let hook = hook_of(
                identity,
                Some(raw_stand_in().1),
                std::sync::Arc::new(|| panic!("unverified identities cannot read OS permission")),
                std::sync::Arc::clone(&preference),
            );
            assert!(hook.transport.is_none(), "{word}: nothing rides");
            assert_eq!(hook.capability(), word, "the exact fixed word");
        }
        let unbuilt = hook_of(
            Identity::Installed,
            None,
            std::sync::Arc::new(|| Setting::Failed),
            preference,
        );
        assert!(unbuilt.transport.is_none());
        assert_eq!(unbuilt.capability(), super::super::ROUTE_UNBUILT);
    }

    /// Deny, allow and revoke on ONE bound sender: every send consults
    /// the injected reader fresh, the raw queue runs only under an
    /// Enabled read, and a failed read answers its own word.
    #[test]
    fn one_bound_sender_gates_every_send_on_a_fresh_read() {
        let (calls, raw) = raw_stand_in();
        let state = std::sync::Arc::new(Mutex::new(Setting::Disabled(Denial::ForApplication)));
        let reader_state = std::sync::Arc::clone(&state);
        let reader: SettingReader =
            std::sync::Arc::new(move || *reader_state.lock().unwrap_or_else(|e| e.into_inner()));
        let sender = gated_transport(reader, raw);

        // DENIED: no raw send, the exact word.
        assert_eq!(
            sender(&notice()),
            NoticeOutcome::Unavailable(super::super::DENIED),
        );
        assert!(calls.lock().unwrap_or_else(|e| e.into_inner()).is_empty());

        // ALLOWED: the raw queue runs.
        *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Enabled;
        assert_eq!(sender(&notice()), NoticeOutcome::Queued { id: 7 });
        assert_eq!(
            *calls.lock().unwrap_or_else(|e| e.into_inner()),
            ["prod-eu"],
        );

        // REVOKED: the fresh read refuses; no second raw send.
        *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Disabled(Denial::ForUser);
        assert_eq!(
            sender(&notice()),
            NoticeOutcome::Unavailable(super::super::DENIED),
        );
        assert_eq!(
            calls.lock().unwrap_or_else(|e| e.into_inner()).len(),
            1,
            "the revoked moment queues nothing"
        );

        // A failed read answers its own word, also without a send.
        *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Failed;
        assert_eq!(
            sender(&notice()),
            NoticeOutcome::Unavailable(super::super::INDETERMINATE),
        );
        assert_eq!(calls.lock().unwrap_or_else(|e| e.into_inner()).len(), 1);
    }
}
