// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! PAM: the password typed into the app's own field, checked by the system's PAM stack where
//! polkit cannot prompt (the routing is [`crate::linux::OsAuthenticator`]'s).
//!
//! One check is:
//! 1. The service: the first of [`SERVICES`] that is a file in one of [`SERVICE_DIRS`], the
//!    directories libpam reads a service from, in its order. The names go from the auth-only
//!    stacks to the console login's, so a name found in either directory beats the next name in
//!    both. None found is `Unavailable { NoPamService }`: libpam would run a name it cannot find
//!    as the `other` service, whose answer says nothing about this user.
//! 2. The account: `getpwuid_r(getuid())`, the user running the app, never a name from the UI.
//!    `pam_unix` cannot read `/etc/shadow` for a user who is not root and checks the password
//!    through the set-group-id `unix_chkpwd`, which verifies the caller's own account only.
//! 3. An empty password is `Failed` without asking PAM.
//! 4. `pam_authenticate` with `PAM_DISALLOW_NULL_AUTHTOK`, and nothing else: no
//!    `pam_acct_mgmt`, `pam_setcred` or `pam_open_session`. The app asks who is at the keyboard;
//!    it logs nobody in.
//!
//! Steps 3 and 4 are two guards against one hole. Debian, Ubuntu, Fedora and Arch ship
//! `pam_unix.so nullok`, under which an account without a password is verified without a prompt,
//! whatever was typed; `PAM_DISALLOW_NULL_AUTHTOK` overrides `nullok` for this call, and is what
//! stops a non-empty password from verifying such an account. Step 3 keeps the empty password
//! out of PAM whatever the stack or the flag does. The container case
//! `an_empty_password_is_never_verified` (`tests/pam_container.rs`) runs both against Debian's
//! `pam_unix` with the account's password removed.
//!
//! The conversation answers the first hidden prompt with the password. Any other prompt — a
//! second hidden one, as a one-time-code module asks, one that echoes, Linux-PAM's radio and
//! binary kinds — is refused: the field holds one secret. Info and error messages are
//! acknowledged and returned with the outcome, e.g. fprintd's "Place your finger on the reader".
//!
//! The outcome comes from this module's own record before PAM's code, in this order:
//! - the token tripped during the check: `Cancelled { by: App }`, whatever PAM answers (as for
//!   polkit: a stack can turn the conversation's refusal into `PAM_AUTH_ERR`);
//! - `PAM_SUCCESS`: `Verified`, if `PAM_USER` is still the app's user (a module may change it,
//!   and another account's success is not the owner's), else `Failed`;
//! - a prompt the conversation refused: `Unavailable { NotInteractive }`;
//! - `PAM_CONV_ERR`: a message nonstick could not hand to the conversation, so `NotInteractive`
//!   too; `PAM_ABORT`: `Failed`. [`map_pam`] makes both `Cancelled { by: App }`, which only the
//!   token decides here;
//! - any other code: [`map_pam`].
//!
//! Back-off ([`Backoff`], one per [`Pam`], so per process): every check that reached PAM and did
//! not end `Verified` is a failure, `NotInteractive` and cancels included, and so is an empty
//! password, which never reaches it. With a `requisite` password module before a one-time-code
//! module, "a second prompt came" says the password was right, so it costs what a wrong one
//! does. The failure that starts a refusal answers `Failed { exhausted: true }`, and so does
//! every check the refusal turns away, without calling PAM: that is how "refused by the
//! back-off" reads. Each says how long the refusal still runs (`retry_in_ms`), by the clock the
//! caller passes, so the page counts down what is left rather than a guess. Checks run one at a
//! time: one asked while another runs is `Busy`, since parallel checks would each pass the
//! back-off before any failed.
//!
//! Memory: the password is a [`Zeroizing`] string, wiped when the check ends, and nothing here
//! formats or logs it (the conversation's `Debug` leaves it out). nonstick hands the answer to
//! libpam through an `OsString` it frees without wiping, and libpam owns the C copy from then
//! on: one short-lived copy per check that this crate cannot reach. One more, only when a
//! module sends several messages in one call and the conversation refuses one after the hidden
//! prompt (an OTP prompt in the same call): nonstick 0.1.2's `Answers::build` has by then copied
//! the password to the C heap, stops at the refusal, and frees that copy without wiping it (a
//! text answer gives up its zero-on-drop wrapper when it is filled). It is never handed to
//! libpam, and this crate cannot reach it either.
//!
//! Blocking: PAM sleeps a few seconds after a failure and a fingerprint module waits for a
//! finger, so a check runs on a blocking worker, never on an async worker or the main thread.
//! Nothing interrupts `pam_authenticate`: the token refuses any later prompt and decides the
//! outcome.

use std::ffi::{CStr, OsStr, OsString};
use std::fmt;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

use apprafter_core::CancellationToken;
use apprafter_desktop_ipc::{AuthOutcome, CancelledBy, UnavailableReason};
use nonstick::constants::ReturnCode;
use nonstick::conv::Exchange;
use nonstick::items::Items;
use nonstick::{AuthnFlags, ErrorCode, PamShared, Transaction, TransactionBuilder};
use zeroize::Zeroizing;

use crate::outcome::{map_pam, Backoff, PamCode, Refused};

/// The PAM services a check may use, in the order they are tried: the auth-only stacks of
/// Debian, Ubuntu and openSUSE (`common-auth`) and of Fedora, RHEL and Arch (`system-auth`),
/// then the console login's.
pub const SERVICES: [&str; 3] = ["common-auth", "system-auth", "login"];

/// Where libpam reads a service from, relative to `/`: the administrator's directory, then the
/// vendor's (openSUSE keeps its services in the second).
pub const SERVICE_DIRS: [&str; 2] = ["etc/pam.d", "usr/lib/pam.d"];

/// `PAM_SUCCESS`.
const SUCCESS: i32 = 0;

const APP_CANCELLED: AuthOutcome = AuthOutcome::Cancelled {
    by: CancelledBy::App,
};
const FAILED: AuthOutcome = AuthOutcome::Failed {
    exhausted: false,
    retry_in_ms: None,
};

/// What the back-off answers while it refuses: no attempt is left, for `refused`'s time.
const fn exhausted(refused: Refused) -> AuthOutcome {
    AuthOutcome::Failed {
        exhausted: true,
        retry_in_ms: Some(refused.remaining_ms),
    }
}

const fn unavailable(reason: UnavailableReason) -> AuthOutcome {
    AuthOutcome::Unavailable { reason }
}

/// How a password check ended, with what the PAM stack said on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordCheck {
    pub outcome: AuthOutcome,
    /// PAM's info and error messages, in the order it sent them.
    pub messages: Vec<String>,
}

impl PasswordCheck {
    /// An outcome reached without asking PAM: nothing was said.
    const fn unasked(outcome: AuthOutcome) -> Self {
        Self {
            outcome,
            messages: Vec::new(),
        }
    }
}

trait AbiPreflight: Send + Sync {
    fn check(&self, root: &Path, service: &str) -> Result<(), UnavailableReason>;
}

struct SystemAbiPreflight;

impl AbiPreflight for SystemAbiPreflight {
    fn check(&self, root: &Path, service: &str) -> Result<(), UnavailableReason> {
        super::pam_abi::check_system_pam_abi(root, service)
    }
}

#[cfg(test)]
struct AlwaysCompatibleAbi;

#[cfg(test)]
impl AbiPreflight for AlwaysCompatibleAbi {
    fn check(&self, _root: &Path, _service: &str) -> Result<(), UnavailableReason> {
        Ok(())
    }
}

/// Checks the device owner's password through PAM, with this process's back-off.
pub struct Pam {
    /// What [`SERVICE_DIRS`] are relative to: `/`, or a directory a test builds.
    root: PathBuf,
    library: Box<dyn Library>,
    /// The account a check is for: [`current_user`], or a test's.
    account: fn() -> Option<OsString>,
    /// Whether this process runs with `no_new_privs` (Flatpak, bubblewrap, `NoNewPrivileges=`).
    no_new_privs: fn() -> bool,
    abi_preflight: Box<dyn AbiPreflight>,
    backoff: Mutex<Backoff>,
    pam_calls: AtomicUsize,
}

impl Default for Pam {
    fn default() -> Self {
        Self::new()
    }
}

impl Pam {
    /// The system's PAM, for the user running the app.
    #[must_use]
    pub fn new() -> Self {
        Self::with_abi_preflight(
            Path::new("/"),
            Box::new(LibPam),
            current_user,
            system_no_new_privs,
            Box::new(SystemAbiPreflight),
        )
    }

    #[cfg(test)]
    fn with_no_new_privs(
        root: &Path,
        library: Box<dyn Library>,
        account: fn() -> Option<OsString>,
        no_new_privs: fn() -> bool,
    ) -> Self {
        Self::with_abi_preflight(
            root,
            library,
            account,
            no_new_privs,
            Box::new(AlwaysCompatibleAbi),
        )
    }

    fn with_abi_preflight(
        root: &Path,
        library: Box<dyn Library>,
        account: fn() -> Option<OsString>,
        no_new_privs: fn() -> bool,
        abi_preflight: Box<dyn AbiPreflight>,
    ) -> Self {
        Self {
            root: root.to_owned(),
            library,
            account,
            no_new_privs,
            abi_preflight,
            backoff: Mutex::default(),
            pam_calls: AtomicUsize::new(0),
        }
    }

    /// Number of times this instance actually invoked PAM authentication.
    pub fn pam_calls(&self) -> usize {
        self.pam_calls.load(Ordering::SeqCst)
    }

    /// Whether a check could run here: not under `no_new_privs`, a service, compatible PAM ABI,
    /// and an account. Asks PAM nothing.
    pub fn available(&self) -> Result<(), UnavailableReason> {
        self.target().map(drop)
    }

    /// The service and the account a check uses. Refuses `no_new_privs` and incompatible PAM ABI
    /// before looking up the account or asking PAM, so an incompatible stack never rejects the
    /// right password and counts it as a failed login.
    fn target(&self) -> Result<(&'static str, OsString), UnavailableReason> {
        if (self.no_new_privs)() {
            return Err(UnavailableReason::NoNewPrivs);
        }
        let service = find_service(&self.root).ok_or(UnavailableReason::NoPamService)?;
        self.abi_preflight.check(&self.root, service)?;
        // No passwd entry for the running uid: there is no account to authenticate.
        let user = (self.account)().ok_or(UnavailableReason::NotConfigured)?;
        Ok((service, user))
    }

    /// Checks `password` for the user running the app (the module docs give the steps).
    /// `now_monotonic_ms` is the shell's monotonic clock, which the back-off counts in. Blocks
    /// until PAM answers; a token already tripped asks nothing.
    pub fn verify_password(
        &self,
        password: Zeroizing<String>,
        cancel: &CancellationToken,
        now_monotonic_ms: u64,
    ) -> PasswordCheck {
        if cancel.is_cancelled() {
            return PasswordCheck::unasked(APP_CANCELLED);
        }
        let mut backoff = match self.backoff.try_lock() {
            Ok(backoff) => backoff,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return PasswordCheck::unasked(AuthOutcome::Busy),
        };
        if let Err(refused) = backoff.allow(now_monotonic_ms) {
            return PasswordCheck::unasked(exhausted(refused));
        }
        let (service, user) = match self.target() {
            Ok(target) => target,
            Err(reason) => return PasswordCheck::unasked(unavailable(reason)),
        };
        let (outcome, messages) = if password.is_empty() {
            // Never asked (the module docs say why), and counted below as a wrong one.
            (FAILED, Vec::new())
        } else {
            let dialogue = Dialogue::new(password, cancel.clone());
            self.pam_calls.fetch_add(1, Ordering::SeqCst);
            let answer = self.library.authenticate(service, &user, &dialogue);
            let record = dialogue.into_record();
            let outcome = decide(&answer, &user, &record, cancel.is_cancelled());
            (outcome, record.messages)
        };
        let outcome = if outcome == AuthOutcome::Verified {
            backoff.record_success();
            outcome
        } else {
            backoff.record_failure(now_monotonic_ms);
            // A wrong password that starts the refusal says how long it lasts; the stack's own
            // limit (`PAM_MAXTRIES`) keeps its unknown end.
            match (outcome, backoff.allow(now_monotonic_ms)) {
                (FAILED, Err(refused)) => exhausted(refused),
                (other, _) => other,
            }
        };
        PasswordCheck { outcome, messages }
    }
}

/// Whether this process runs with `no_new_privs` (Linux 3.5+): reads `/proc/self/status`
/// `NoNewPrivs:` first, falling back to `prctl(PR_GET_NO_NEW_PRIVS)` where `/proc` is absent
/// or omits the line.
pub(crate) fn system_no_new_privs() -> bool {
    let status = std::fs::read_to_string("/proc/self/status").ok();
    no_new_privs_from(status.as_deref(), prctl_no_new_privs)
}

fn no_new_privs_from(status: Option<&str>, prctl: impl FnOnce() -> bool) -> bool {
    status.and_then(parse_no_new_privs).unwrap_or_else(prctl)
}

fn parse_no_new_privs(status: &str) -> Option<bool> {
    status.lines().find_map(|line| {
        let value = line.strip_prefix("NoNewPrivs:")?.trim();
        match value {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    })
}

fn prctl_no_new_privs() -> bool {
    let zero: libc::c_ulong = 0;
    // SAFETY: `PR_GET_NO_NEW_PRIVS` queries the thread's own no_new_privs bit; takes no pointers.
    unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, zero, zero, zero, zero) == 1 }
}

/// The first of [`SERVICES`] that is a file (or a link to one) in one of [`SERVICE_DIRS`] under
/// `root`.
pub fn find_service(root: &Path) -> Option<&'static str> {
    SERVICES.into_iter().find(|service| {
        SERVICE_DIRS
            .iter()
            .any(|dir| root.join(dir).join(service).is_file())
    })
}

/// The name of the user running the process: `getpwuid_r(getuid())`. `None` when the uid has
/// no passwd entry.
pub fn current_user() -> Option<OsString> {
    /// glibc asks for 1 KiB; a directory service can need more, but not without bound.
    const FIRST: usize = 1024;
    const LAST: usize = 1 << 20;
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let mut buffer = vec![0_u8; FIRST];
    loop {
        let mut entry = MaybeUninit::<libc::passwd>::uninit();
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `entry` and `buffer` are valid for writes of their sizes, and getpwuid_r
        // writes no further; it points `found` at `entry` or leaves it null.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buffer.len() < LAST {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() {
            return None;
        }
        // SAFETY: getpwuid_r succeeded, so `found` points at the initialised `entry`, whose
        // `pw_name` is null or a NUL-terminated string inside `buffer`, which is still alive.
        return unsafe { account_name(&*found) };
    }
}

/// The account name of a passwd record: `None` when it has none (a null or an empty
/// `pw_name`).
///
/// # Safety
///
/// `entry.pw_name` is null or points at a NUL-terminated string that outlives the call.
unsafe fn account_name(entry: &libc::passwd) -> Option<OsString> {
    if entry.pw_name.is_null() {
        return None;
    }
    // SAFETY: not null, so the caller's contract makes it a NUL-terminated string.
    let name = unsafe { CStr::from_ptr(entry.pw_name) }.to_bytes();
    (!name.is_empty()).then(|| OsStr::from_bytes(name).to_owned())
}

/// What PAM answered one check.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    /// `PAM_SUCCESS`, or the code of the call that failed: `pam_start`'s or
    /// `pam_authenticate`'s.
    code: i32,
    /// `PAM_USER` once `pam_authenticate` returned.
    user: Option<OsString>,
}

/// The outcome of a check that reached PAM (the module docs give the order).
fn decide(answer: &Answer, user: &OsStr, record: &Record, cancelled: bool) -> AuthOutcome {
    if cancelled {
        return APP_CANCELLED;
    }
    if answer.code == SUCCESS {
        return if answer.user.as_deref() == Some(user) {
            AuthOutcome::Verified
        } else {
            FAILED
        };
    }
    if record.refused {
        return unavailable(UnavailableReason::NotInteractive);
    }
    match PamCode::from_raw(answer.code) {
        PamCode::ConvErr => unavailable(UnavailableReason::NotInteractive),
        PamCode::Abort => FAILED,
        _ => map_pam(answer.code),
    }
}

/// libpam as a check calls it: the system's in the app, a script in the tests.
trait Library: Send + Sync {
    /// `pam_start` for `service` with `PAM_USER` set to `user` and `dialogue` as the
    /// conversation, then `pam_authenticate`.
    fn authenticate(&self, service: &str, user: &OsStr, dialogue: &Dialogue) -> Answer;
}

/// The system's libpam, through nonstick.
struct LibPam;

impl Library for LibPam {
    fn authenticate(&self, service: &str, user: &OsStr, dialogue: &Dialogue) -> Answer {
        let started = TransactionBuilder::new_with_service(service)
            .username(user)
            .build(Conversation(dialogue));
        let mut transaction = match started {
            Ok(transaction) => transaction,
            Err(error) => {
                return Answer {
                    code: raw_code(error),
                    user: None,
                }
            }
        };
        // Overrides the stack's `nullok`: without it an account with no password is verified
        // whatever was typed (the module docs, and the container case that pins it).
        let code = match transaction.authenticate(AuthnFlags::DISALLOW_NULL_AUTHTOK) {
            Ok(()) => SUCCESS,
            Err(error) => raw_code(error),
        };
        let user = transaction.items().user().ok().flatten();
        Answer { code, user }
    }
}

fn raw_code(error: ErrorCode) -> i32 {
    ReturnCode::from(error).into()
}

/// The [`Dialogue`] as nonstick's conversation.
struct Conversation<'a>(&'a Dialogue);

impl nonstick::Conversation for Conversation<'_> {
    fn communicate(&self, exchanges: &[Exchange]) {
        for exchange in exchanges {
            match exchange {
                Exchange::MaskedPrompt(prompt) => prompt.set_answer(
                    self.0
                        .hidden_prompt()
                        .map(OsString::from)
                        .ok_or(ErrorCode::ConversationError),
                ),
                Exchange::Info(message) => {
                    self.0.message(message.question());
                    message.set_answer(Ok(()));
                }
                Exchange::Error(message) => {
                    self.0.message(message.question());
                    message.set_answer(Ok(()));
                }
                // A prompt that echoes, and Linux-PAM's radio and binary kinds.
                other => {
                    self.0.other_prompt();
                    other.set_error(ErrorCode::ConversationError);
                }
            }
        }
    }
}

/// One check's side of the PAM conversation: the password, and the record of what was asked.
struct Dialogue {
    password: Zeroizing<String>,
    cancel: CancellationToken,
    /// A mutex, not a cell: nothing stops a module from calling the conversation on a thread
    /// of its own.
    record: Mutex<Record>,
}

/// What a [`Dialogue`] was asked.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Record {
    /// The first hidden prompt has had the password.
    password_given: bool,
    /// A prompt was refused (the token tripped before it, or the password was spent).
    refused: bool,
    messages: Vec<String>,
}

impl fmt::Debug for Dialogue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dialogue")
            .field("cancel", &self.cancel)
            .field("record", &*self.record())
            .finish_non_exhaustive()
    }
}

impl Dialogue {
    fn new(password: Zeroizing<String>, cancel: CancellationToken) -> Self {
        Self {
            password,
            cancel,
            record: Mutex::default(),
        }
    }

    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A hidden prompt: the password the first time, unless the token has tripped; `None`
    /// refuses it.
    fn hidden_prompt(&self) -> Option<&str> {
        let mut record = self.record();
        if record.password_given || self.cancel.is_cancelled() {
            record.refused = true;
            return None;
        }
        record.password_given = true;
        Some(self.password.as_str())
    }

    /// Any other prompt, which is refused.
    fn other_prompt(&self) {
        self.record().refused = true;
    }

    /// An info or error message.
    fn message(&self, text: &OsStr) {
        self.record()
            .messages
            .push(text.to_string_lossy().into_owned());
    }

    /// What was asked; the password is wiped here.
    fn into_record(self) -> Record {
        self.record
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use UnavailableReason::{
        NoNewPrivs, NoPamService, NotConfigured, NotInteractive, PamSystemError,
    };

    const RIGHT: &str = "correct horse battery staple";
    const WRONG: &str = "not the password";
    const OWNER: &str = "walk";
    /// Longer than any wait a passing test makes; a failing one panics instead of hanging.
    const PATIENCE: Duration = Duration::from_secs(10);

    const VERIFIED: AuthOutcome = AuthOutcome::Verified;

    /// What the back-off answers while it refuses, for `ms` more.
    const fn refused_for(ms: u64) -> AuthOutcome {
        AuthOutcome::Failed {
            exhausted: true,
            retry_in_ms: Some(ms),
        }
    }

    fn password(text: &str) -> Zeroizing<String> {
        Zeroizing::new(text.to_owned())
    }

    fn owner() -> Option<OsString> {
        Some(OWNER.into())
    }

    // ---- the service probe -----------------------------------------------------------------

    /// A root with these files (paths relative to it).
    fn root_with(files: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for file in files {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "auth required pam_unix.so\n").unwrap();
        }
        root
    }

    #[test]
    fn no_service_file_is_no_service() {
        assert_eq!(find_service(root_with(&[]).path()), None);
        let others = root_with(&["etc/pam.d/other", "etc/pam.d/sudo", "usr/lib/pam.d/su"]);
        assert_eq!(find_service(others.path()), None);
    }

    #[test]
    fn each_name_is_found_in_either_directory() {
        for service in SERVICES {
            for dir in SERVICE_DIRS {
                let root = root_with(&[&format!("{dir}/{service}")]);
                assert_eq!(find_service(root.path()), Some(service), "{dir}/{service}");
            }
        }
    }

    #[test]
    fn the_earlier_name_wins_whichever_directory_holds_it() {
        for (files, service) in [
            (
                ["etc/pam.d/login", "usr/lib/pam.d/common-auth"],
                "common-auth",
            ),
            (
                ["usr/lib/pam.d/login", "etc/pam.d/system-auth"],
                "system-auth",
            ),
            (
                ["usr/lib/pam.d/system-auth", "etc/pam.d/login"],
                "system-auth",
            ),
            (
                ["etc/pam.d/common-auth", "etc/pam.d/system-auth"],
                "common-auth",
            ),
        ] {
            let root = root_with(&files);
            assert_eq!(find_service(root.path()), Some(service), "{files:?}");
        }
    }

    #[test]
    fn only_a_file_or_a_link_to_one_is_a_service() {
        let root = root_with(&["etc/pam.d/real-login"]);
        let dir = root.path().join("etc/pam.d");
        fs::create_dir(dir.join("common-auth")).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), dir.join("system-auth")).unwrap();
        assert_eq!(
            find_service(root.path()),
            None,
            "a directory, a dangling link"
        );
        std::os::unix::fs::symlink(dir.join("real-login"), dir.join("login")).unwrap();
        assert_eq!(find_service(root.path()), Some("login"), "a link to a file");
    }

    // ---- the conversation ------------------------------------------------------------------

    fn dialogue(cancel: &CancellationToken) -> Dialogue {
        Dialogue::new(password(RIGHT), cancel.clone())
    }

    #[test]
    fn the_first_hidden_prompt_gets_the_password_and_a_second_is_refused() {
        let dialogue = dialogue(&CancellationToken::new());
        assert_eq!(dialogue.hidden_prompt(), Some(RIGHT));
        assert_eq!(dialogue.hidden_prompt(), None);
        assert_eq!(dialogue.hidden_prompt(), None);
        assert_eq!(
            dialogue.into_record(),
            Record {
                password_given: true,
                refused: true,
                messages: vec![],
            }
        );
    }

    #[test]
    fn one_hidden_prompt_is_not_a_refusal() {
        let dialogue = dialogue(&CancellationToken::new());
        assert_eq!(dialogue.hidden_prompt(), Some(RIGHT));
        assert!(!dialogue.into_record().refused);
    }

    #[test]
    fn any_other_prompt_is_refused_and_the_password_is_still_given_once() {
        let dialogue = dialogue(&CancellationToken::new());
        dialogue.other_prompt();
        assert_eq!(dialogue.hidden_prompt(), Some(RIGHT));
        let record = dialogue.into_record();
        assert!(record.refused && record.password_given, "{record:?}");
    }

    #[test]
    fn messages_are_kept_in_order_and_refuse_nothing() {
        let dialogue = dialogue(&CancellationToken::new());
        dialogue.message(OsStr::new("Place your finger on the reader"));
        dialogue.message(OsStr::from_bytes(b"not \xff UTF-8"));
        assert_eq!(dialogue.hidden_prompt(), Some(RIGHT));
        dialogue.message(OsStr::new("Last login: never"));
        assert_eq!(
            dialogue.into_record(),
            Record {
                password_given: true,
                refused: false,
                messages: vec![
                    "Place your finger on the reader".to_owned(),
                    "not \u{fffd} UTF-8".to_owned(),
                    "Last login: never".to_owned(),
                ],
            }
        );
    }

    #[test]
    fn after_the_token_trips_no_prompt_gets_the_password() {
        let cancel = CancellationToken::new();
        let dialogue = dialogue(&cancel);
        cancel.cancel();
        assert_eq!(dialogue.hidden_prompt(), None);
        let record = dialogue.into_record();
        assert!(record.refused && !record.password_given, "{record:?}");
    }

    /// The password reaches no `Debug` output: not the dialogue's, not a check's.
    #[test]
    fn debug_output_never_carries_the_password() {
        let cancel = CancellationToken::new();
        let dialogue = dialogue(&cancel);
        dialogue.message(OsStr::new("Password:"));
        assert_eq!(dialogue.hidden_prompt(), Some(RIGHT));
        for text in [format!("{dialogue:?}"), format!("{dialogue:#?}")] {
            assert!(!text.contains(RIGHT), "{text}");
            assert!(text.contains("Password:"), "the record is shown: {text}");
        }
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam();
        let check = pam.verify_password(password(RIGHT), &cancel, 0);
        for text in [format!("{check:?}"), format!("{check:#?}")] {
            assert!(!text.contains(RIGHT), "{text}");
        }
    }

    // ---- a check, against a scripted PAM ---------------------------------------------------

    /// What the scripted PAM sends, in order.
    #[derive(Debug, Clone, Copy)]
    enum Step {
        Hidden,
        Visible,
        Info(&'static str),
    }

    /// The code the scripted PAM returns.
    #[derive(Debug, Clone, Copy)]
    enum Code {
        /// `PAM_SUCCESS` when the first hidden prompt got [`RIGHT`], else `PAM_AUTH_ERR`.
        Right,
        Fixed(i32),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Call {
        service: String,
        user: OsString,
        /// What each hidden prompt got; `None` for a refusal.
        hidden: Vec<Option<String>>,
    }

    type Hook = Box<dyn Fn() + Send + Sync>;

    /// PAM from a script, recording every call.
    struct Fake {
        steps: Vec<Step>,
        code: Code,
        /// `PAM_USER` after the check, when a module changed it.
        user_after: Option<Option<OsString>>,
        /// Runs inside `pam_authenticate`, before the script.
        during: Option<Hook>,
        calls: Mutex<Vec<Call>>,
    }

    impl Fake {
        fn script(steps: &[Step], code: Code) -> Arc<Self> {
            Arc::new(Self {
                steps: steps.to_vec(),
                code,
                user_after: None,
                during: None,
                calls: Mutex::default(),
            })
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        /// A [`Pam`] asking this script, with every service file present and [`OWNER`] as
        /// the account.
        fn pam(self: &Arc<Self>) -> Pam {
            self.pam_in(
                root_with(&["etc/pam.d/common-auth", "etc/pam.d/login"]),
                owner,
            )
        }

        fn pam_in(
            self: &Arc<Self>,
            root: tempfile::TempDir,
            account: fn() -> Option<OsString>,
        ) -> Pam {
            self.pam_with(root, account, || false)
        }

        fn pam_with(
            self: &Arc<Self>,
            root: tempfile::TempDir,
            account: fn() -> Option<OsString>,
            no_new_privs: fn() -> bool,
        ) -> Pam {
            let path = root.path().to_owned();
            let library = Shared {
                fake: Arc::clone(self),
                _root: root,
            };
            Pam::with_no_new_privs(&path, Box::new(library), account, no_new_privs)
        }
    }

    /// The fake, shared between the test and the [`Pam`] that owns its library, which also
    /// keeps the root the probe reads alive.
    struct Shared {
        fake: Arc<Fake>,
        _root: tempfile::TempDir,
    }

    impl Library for Shared {
        fn authenticate(&self, service: &str, user: &OsStr, dialogue: &Dialogue) -> Answer {
            let fake = &self.fake;
            if let Some(hook) = &fake.during {
                hook();
            }
            let mut hidden = Vec::new();
            for step in &fake.steps {
                match step {
                    Step::Hidden => hidden.push(dialogue.hidden_prompt().map(str::to_owned)),
                    Step::Visible => dialogue.other_prompt(),
                    Step::Info(text) => dialogue.message(OsStr::new(text)),
                }
            }
            let code = match fake.code {
                Code::Right if hidden.first() == Some(&Some(RIGHT.to_owned())) => SUCCESS,
                Code::Right => 7,
                Code::Fixed(code) => code,
            };
            fake.calls.lock().unwrap().push(Call {
                service: service.to_owned(),
                user: user.to_owned(),
                hidden,
            });
            Answer {
                code,
                user: fake.user_after.clone().unwrap_or_else(|| Some(user.into())),
            }
        }
    }

    fn check(pam: &Pam, text: &str, now: u64) -> AuthOutcome {
        pam.verify_password(password(text), &CancellationToken::new(), now)
            .outcome
    }

    #[test]
    fn the_right_password_is_verified_for_the_running_user_through_the_first_service() {
        let fake = Fake::script(&[Step::Info("Hello"), Step::Hidden], Code::Right);
        let pam = fake.pam();
        let check = pam.verify_password(password(RIGHT), &CancellationToken::new(), 0);
        assert_eq!(
            check,
            PasswordCheck {
                outcome: VERIFIED,
                messages: vec!["Hello".to_owned()],
            }
        );
        assert_eq!(
            fake.calls(),
            [Call {
                service: "common-auth".to_owned(),
                user: OWNER.into(),
                hidden: vec![Some(RIGHT.to_owned())],
            }]
        );
    }

    #[test]
    fn a_wrong_password_fails() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        assert_eq!(
            check(&fake.pam(), WRONG, 0),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            }
        );
    }

    /// The third failure starts the refusal and says so, and for how long; the refusal asks PAM
    /// nothing, not even with the right password, until it ends, and says how much of it is
    /// left by the monotonic clock.
    #[test]
    fn three_failures_refuse_without_asking_pam_until_the_refusal_ends() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam();
        assert_eq!(
            check(&pam, WRONG, 1_000),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            }
        );
        assert_eq!(
            check(&pam, WRONG, 2_000),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            }
        );
        assert_eq!(check(&pam, WRONG, 3_000), refused_for(30_000));
        assert_eq!(fake.calls().len(), 3);
        assert_eq!(check(&pam, RIGHT, 3_001), refused_for(29_999));
        assert_eq!(check(&pam, RIGHT, 20_000), refused_for(13_000));
        assert_eq!(check(&pam, RIGHT, 32_999), refused_for(1));
        assert_eq!(fake.calls().len(), 3, "a refused check asks PAM nothing");
        assert_eq!(check(&pam, RIGHT, 33_000), VERIFIED);
        assert_eq!(fake.calls().len(), 4);
    }

    #[test]
    fn a_success_starts_the_count_again() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam();
        check(&pam, WRONG, 0);
        check(&pam, WRONG, 0);
        assert_eq!(check(&pam, RIGHT, 0), VERIFIED);
        check(&pam, WRONG, 0);
        assert_eq!(
            check(&pam, WRONG, 0),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            },
            "two since the success"
        );
    }

    /// An OTP stack's second hidden prompt: refused, whatever code the stack makes of that.
    #[test]
    fn a_second_hidden_prompt_is_not_interactive_and_counts_as_a_failure() {
        for code in [7, 19, 26, 4, 9] {
            let fake = Fake::script(&[Step::Hidden, Step::Hidden], Code::Fixed(code));
            let pam = fake.pam();
            for now in 0..3 {
                assert_eq!(
                    check(&pam, RIGHT, now),
                    unavailable(NotInteractive),
                    "code {code}"
                );
            }
            assert_eq!(fake.calls()[0].hidden, [Some(RIGHT.to_owned()), None]);
            assert_eq!(check(&pam, RIGHT, 3), refused_for(29_999), "code {code}");
            assert_eq!(fake.calls().len(), 3, "code {code}");
        }
    }

    #[test]
    fn a_prompt_that_echoes_is_not_interactive() {
        let fake = Fake::script(&[Step::Visible, Step::Hidden], Code::Fixed(7));
        assert_eq!(check(&fake.pam(), RIGHT, 0), unavailable(NotInteractive));
    }

    /// The stack decided: a module it could do without was refused, and it still succeeded.
    #[test]
    fn pam_s_success_is_verified_though_a_prompt_was_refused() {
        let fake = Fake::script(&[Step::Visible, Step::Hidden, Step::Hidden], Code::Right);
        assert_eq!(check(&fake.pam(), RIGHT, 0), VERIFIED);
    }

    #[test]
    fn a_success_for_another_account_is_a_failure() {
        for user_after in [Some("root".into()), Some(OsString::new()), None] {
            let mut fake = Fake::script(&[Step::Hidden], Code::Right);
            Arc::get_mut(&mut fake).unwrap().user_after = Some(user_after.clone());
            assert_eq!(
                check(&fake.pam(), RIGHT, 0),
                AuthOutcome::Failed {
                    exhausted: false,
                    retry_in_ms: None
                },
                "{user_after:?}"
            );
        }
    }

    /// `PAM_CONV_ERR` and `PAM_ABORT` without a cancel: the app closed nothing, so neither is
    /// `Cancelled { by: App }` here; `map_pam` makes backend outcomes
    /// `Unavailable { PamSystemError }` — the verification could not be completed, and the
    /// result does not establish that the password is incorrect — and keeps `PAM_AUTH_ERR` and
    /// the stack's own `PAM_MAXTRIES` as failures.
    #[test]
    fn pam_s_codes_without_a_refusal_or_a_cancel() {
        for (code, outcome) in [
            (19, unavailable(NotInteractive)),
            (
                26,
                AuthOutcome::Failed {
                    exhausted: false,
                    retry_in_ms: None,
                },
            ),
            // PAM_AUTH_ERR: the refusal of the password itself.
            (
                7,
                AuthOutcome::Failed {
                    exhausted: false,
                    retry_in_ms: None,
                },
            ),
            // Backend outcomes: the result does not establish that the password is incorrect
            // (earlier stack modules may have run), so none accuses it.
            (10, unavailable(PamSystemError)),
            (4, unavailable(PamSystemError)),
            (9, unavailable(PamSystemError)),
            // PAM_MAXTRIES: the stack's own limit, whose end the app is not told.
            (
                11,
                AuthOutcome::Failed {
                    exhausted: true,
                    retry_in_ms: None,
                },
            ),
            (-1, unavailable(PamSystemError)),
        ] {
            let fake = Fake::script(&[Step::Hidden], Code::Fixed(code));
            assert_eq!(check(&fake.pam(), RIGHT, 0), outcome, "code {code}");
        }
    }

    /// A backend outcome does not establish a wrong password — the verification could not be
    /// completed, and earlier stack modules may have run — yet it counts toward the back-off
    /// and cannot unlock: after three such answers the refusal holds even for the right
    /// password, and asks PAM nothing until it ends.
    #[test]
    fn a_backend_error_is_unavailable_counts_and_cannot_unlock() {
        // PAM_SYSTEM_ERR: the stack returned an error the app cannot read as a decision.
        let fake = Fake::script(&[Step::Hidden], Code::Fixed(4));
        let pam = fake.pam();
        for now in 0..3 {
            assert_eq!(
                check(&pam, RIGHT, now),
                unavailable(PamSystemError),
                "now {now}: the result does not establish the password is incorrect"
            );
        }
        assert_eq!(fake.calls().len(), 3, "each of them asked PAM");
        assert_eq!(
            check(&pam, RIGHT, 3),
            refused_for(29_999),
            "the failures counted"
        );
        assert_eq!(fake.calls().len(), 3, "the refusal asks PAM nothing");
        assert_eq!(
            check(&pam, RIGHT, 33_000),
            unavailable(PamSystemError),
            "the refusal ends"
        );
        assert_eq!(fake.calls().len(), 4);
    }

    /// A real wrong password through the same account still refuses the password itself, so
    /// the backend mapping did not blur the two apart.
    #[test]
    fn a_backend_error_leaves_the_wrong_password_a_failure() {
        // The same stack, answering PAM_AUTH_ERR instead of the backend error.
        let mut fake = Fake::script(&[Step::Hidden], Code::Fixed(4));
        Arc::get_mut(&mut fake).unwrap().code = Code::Fixed(7);
        assert_eq!(
            check(&fake.pam(), WRONG, 0),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None,
            }
        );
    }

    #[test]
    fn a_token_tripped_before_the_check_asks_nothing_and_counts_nothing() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam();
        let cancel = CancellationToken::new();
        cancel.cancel();
        for _ in 0..5 {
            assert_eq!(
                pam.verify_password(password(WRONG), &cancel, 0),
                PasswordCheck::unasked(APP_CANCELLED)
            );
        }
        assert_eq!(fake.calls(), []);
        assert_eq!(check(&pam, RIGHT, 0), VERIFIED, "no refusal");
    }

    /// The token trips while PAM runs: whatever PAM then answers, the app closed the check.
    #[test]
    fn a_token_tripped_during_the_check_is_cancelled_by_the_app_whatever_pam_answers() {
        for code in [
            Code::Right,
            Code::Fixed(7),
            Code::Fixed(19),
            Code::Fixed(26),
        ] {
            let cancel = CancellationToken::new();
            let mut fake = Fake::script(&[Step::Info("Hello"), Step::Hidden], code);
            let trip = cancel.clone();
            Arc::get_mut(&mut fake).unwrap().during = Some(Box::new(move || trip.cancel()));
            let check = fake.pam().verify_password(password(RIGHT), &cancel, 0);
            assert_eq!(
                check,
                PasswordCheck {
                    outcome: APP_CANCELLED,
                    messages: vec!["Hello".to_owned()],
                },
                "{code:?}"
            );
            assert_eq!(
                fake.calls()[0].hidden,
                [None],
                "{code:?}: no password after the trip"
            );
        }
    }

    #[test]
    fn without_a_service_file_nothing_is_asked() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam_in(root_with(&["etc/pam.d/other"]), owner);
        assert_eq!(pam.available(), Err(NoPamService));
        for now in 0..5 {
            assert_eq!(check(&pam, RIGHT, now), unavailable(NoPamService));
        }
        assert_eq!(fake.calls(), []);
    }

    #[test]
    fn without_an_account_nothing_is_asked() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam_in(root_with(&["etc/pam.d/login"]), || None);
        assert_eq!(pam.available(), Err(NotConfigured));
        assert_eq!(check(&pam, RIGHT, 0), unavailable(NotConfigured));
        assert_eq!(fake.calls(), []);
    }

    /// Debian's, Fedora's and Arch's stacks say `nullok`, which verifies an account without a
    /// password whatever is typed unless PAM is told otherwise: an empty password never reaches
    /// PAM, and costs what a wrong one does.
    #[test]
    fn an_empty_password_fails_without_asking_pam_and_counts_as_a_failure() {
        // A stack that verifies anything, as `nullok` does an account without a password.
        let fake = Fake::script(&[], Code::Fixed(SUCCESS));
        let pam = fake.pam();
        assert_eq!(
            check(&pam, "", 0),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            }
        );
        assert_eq!(
            check(&pam, "", 1),
            AuthOutcome::Failed {
                exhausted: false,
                retry_in_ms: None
            }
        );
        assert_eq!(
            check(&pam, "", 2),
            refused_for(30_000),
            "the third failure starts the refusal"
        );
        assert_eq!(fake.calls(), [], "PAM was never asked");
        assert_eq!(
            check(&pam, RIGHT, 3),
            refused_for(29_999),
            "and the refusal holds"
        );
        assert_eq!(fake.calls(), []);
    }

    #[test]
    fn a_service_and_an_account_are_available() {
        assert_eq!(Fake::script(&[], Code::Right).pam().available(), Ok(()));
    }

    /// Parallel checks would each pass the back-off before any failed.
    #[test]
    fn a_check_while_another_runs_is_busy() {
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let mut fake = Fake::script(&[Step::Hidden], Code::Right);
        Arc::get_mut(&mut fake).unwrap().during = Some(Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(PATIENCE).unwrap();
        }));
        let pam = fake.pam();
        thread::scope(|scope| {
            let first = scope.spawn(|| check(&pam, RIGHT, 0));
            entered.recv_timeout(PATIENCE).unwrap();
            assert_eq!(
                pam.verify_password(password(RIGHT), &CancellationToken::new(), 0),
                PasswordCheck::unasked(AuthOutcome::Busy)
            );
            release.send(()).unwrap();
            assert_eq!(first.join().unwrap(), VERIFIED);
        });
        assert_eq!(fake.calls().len(), 1);
    }

    /// A directory service may hand back a record without a name: no account, not a crash.
    #[test]
    fn a_passwd_record_without_a_name_is_no_account() {
        // SAFETY: all zeroes is a valid passwd: null pointers and zero ids.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        // SAFETY (each call below): `pw_name` is null or one of the literals, which outlive it.
        assert_eq!(unsafe { account_name(&entry) }, None, "a null name");
        entry.pw_name = c"".as_ptr().cast_mut();
        assert_eq!(unsafe { account_name(&entry) }, None, "an empty name");
        entry.pw_name = c"walk".as_ptr().cast_mut();
        assert_eq!(
            unsafe { account_name(&entry) },
            Some(OsString::from("walk"))
        );
    }

    #[test]
    fn the_running_user_is_the_passwd_entry_of_its_uid() {
        let name = current_user().expect("the test's uid has a passwd entry");
        assert!(!name.is_empty());
        let name = std::ffi::CString::new(name.as_bytes()).unwrap();
        // SAFETY: a NUL-terminated name; the entry is read before any other passwd call.
        let uid = unsafe {
            let entry = libc::getpwnam(name.as_ptr());
            assert!(!entry.is_null());
            (*entry).pw_uid
        };
        // SAFETY: getuid cannot fail.
        assert_eq!(uid, unsafe { libc::getuid() });
    }

    #[test]
    fn parse_no_new_privs_variants() {
        assert_eq!(
            parse_no_new_privs("Name:\tapp\nNoNewPrivs:\t1\n"),
            Some(true)
        );
        assert_eq!(
            parse_no_new_privs("Name:\tapp\nNoNewPrivs:   0\n"),
            Some(false)
        );
        assert_eq!(parse_no_new_privs("Name:\tapp\nNoNewPrivs:\t2\n"), None);
        assert_eq!(parse_no_new_privs("Name:\tapp\n"), None);
    }

    #[test]
    fn no_new_privs_falls_back_to_prctl() {
        assert!(no_new_privs_from(Some("NoNewPrivs:\t1\n"), || panic!(
            "not called"
        )));
        assert!(!no_new_privs_from(Some("NoNewPrivs:\t0\n"), || panic!(
            "not called"
        )));
        assert!(no_new_privs_from(Some("Name:\tapp\n"), || true));
        assert!(!no_new_privs_from(None, || false));
    }

    #[test]
    fn system_no_new_privs_agrees_with_proc_and_prctl() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let from_proc = parse_no_new_privs(&status).expect("NoNewPrivs line in /proc/self/status");
        assert_eq!(prctl_no_new_privs(), from_proc);
        assert_eq!(system_no_new_privs(), from_proc);
    }

    #[test]
    fn under_no_new_privs_pam_is_unavailable_and_never_asks_or_counts() {
        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let pam = fake.pam_with(
            root_with(&["etc/pam.d/common-auth", "etc/pam.d/login"]),
            owner,
            || true,
        );
        assert_eq!(pam.available(), Err(NoNewPrivs));
        for now in 0..5 {
            assert_eq!(check(&pam, RIGHT, now), unavailable(NoNewPrivs));
        }
        assert_eq!(
            fake.calls(),
            [],
            "under no_new_privs PAM must never be invoked or count failures"
        );
    }

    struct RealPreflightWithMaps {
        maps_text: Option<String>,
        ld_library_path: Option<OsString>,
    }

    impl AbiPreflight for RealPreflightWithMaps {
        fn check(&self, root: &Path, service: &str) -> Result<(), UnavailableReason> {
            use super::super::pam_abi::{check_pam_abi, AbiVerdict, PreflightInput};
            match check_pam_abi(PreflightInput {
                root,
                service,
                maps_text: self.maps_text.as_deref(),
                ld_library_path: self.ld_library_path.as_deref(),
                pam_module_dirs: &["lib/security"],
            }) {
                AbiVerdict::Compatible => Ok(()),
                AbiVerdict::Incompatible(_) | AbiVerdict::Unknown(_) => {
                    Err(UnavailableReason::PamAbiIncompatible)
                }
            }
        }
    }

    fn write_bytes(root: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn pam_abi_incompatibility_blocks_available_and_verify_before_account_or_pam() {
        use super::super::pam_abi::{
            check_pam_abi, test_fixtures::build_elf64, AbiVerdict, PreflightInput,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        static ACCOUNT_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counted_owner() -> Option<OsString> {
            ACCOUNT_CALLS.fetch_add(1, Ordering::SeqCst);
            Some(OsString::from(OWNER))
        }

        ACCOUNT_CALLS.store(0, Ordering::SeqCst);
        let root = tempfile::TempDir::new().unwrap();
        let root_path = root.path().to_owned();
        let libc_path = write_bytes(
            &root_path,
            "app/lib/libc.so.6",
            &build_elf64(
                Some("libc.so.6"),
                &[],
                &[],
                &[],
                &["GLIBC_2.2.5", "GLIBC_2.42"],
                &[],
            ),
        );
        // Host PAM module transitively depends on libhelper.so.1 needing GLIBC_2.43.
        write_bytes(
            &root_path,
            "lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libhelper.so.1"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_2.42"])],
            ),
        );
        write_bytes(
            &root_path,
            "usr/lib/libhelper.so.1",
            &build_elf64(
                Some("libhelper.so.1"),
                &["libc.so.6"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_2.43"])],
            ),
        );
        write_bytes(
            &root_path,
            "etc/pam.d/common-auth",
            b"auth required pam_unix.so\n",
        );

        let fake = Fake::script(&[Step::Hidden], Code::Right);
        let maps = format!(
            "7f000000-7f100000 r-xp 00000000 00:00 1 {}\n",
            libc_path.display()
        );
        assert!(matches!(
            check_pam_abi(PreflightInput {
                root: &root_path,
                service: "common-auth",
                maps_text: Some(&maps),
                ld_library_path: None,
                pam_module_dirs: &["lib/security"],
            }),
            AbiVerdict::Incompatible(_)
        ));
        let pam = Pam::with_abi_preflight(
            &root_path,
            Box::new(Shared {
                fake: Arc::clone(&fake),
                _root: root,
            }),
            counted_owner,
            || false,
            Box::new(RealPreflightWithMaps {
                maps_text: Some(maps),
                ld_library_path: None,
            }),
        );

        assert_eq!(pam.available(), Err(UnavailableReason::PamAbiIncompatible));
        // Repeated password checks fail preflight cleanly and never trigger backoff or PAM.
        for now in (0..10_000).step_by(500) {
            assert_eq!(
                pam.verify_password(password(RIGHT), &CancellationToken::new(), now),
                PasswordCheck::unasked(unavailable(UnavailableReason::PamAbiIncompatible))
            );
        }
        assert_eq!(
            ACCOUNT_CALLS.load(Ordering::SeqCst),
            0,
            "account lookup (getpwuid_r) must never run when PAM ABI preflight fails"
        );
        assert_eq!(
            fake.calls(),
            [],
            "PAM authenticate must never be invoked when ABI preflight fails"
        );
    }

    #[test]
    fn unverifiable_preflight_diagnostic_fails_closed_before_account_or_pam() {
        use super::super::pam_abi::test_fixtures::build_elf64;
        use std::sync::atomic::{AtomicUsize, Ordering};

        static ACCOUNT_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counted_owner() -> Option<OsString> {
            ACCOUNT_CALLS.fetch_add(1, Ordering::SeqCst);
            Some(OsString::from(OWNER))
        }

        // 1. Missing diagnostic (/proc/self/maps absent).
        ACCOUNT_CALLS.store(0, Ordering::SeqCst);
        let root_none = tempfile::TempDir::new().unwrap();
        let root_none_path = root_none.path().to_owned();
        write_bytes(
            &root_none_path,
            "etc/pam.d/common-auth",
            b"auth required pam_unix.so\n",
        );
        let fake_none = Fake::script(&[Step::Hidden], Code::Right);
        let pam_none = Pam::with_abi_preflight(
            &root_none_path,
            Box::new(Shared {
                fake: Arc::clone(&fake_none),
                _root: root_none,
            }),
            counted_owner,
            || false,
            Box::new(RealPreflightWithMaps {
                maps_text: None,
                ld_library_path: None,
            }),
        );
        assert_eq!(
            pam_none.available(),
            Err(UnavailableReason::PamAbiIncompatible)
        );
        assert_eq!(
            check(&pam_none, RIGHT, 0),
            unavailable(UnavailableReason::PamAbiIncompatible)
        );
        assert_eq!(ACCOUNT_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(fake_none.calls(), []);

        // 2. Real SystemAbiPreflight against an owned root without resident libc mapping.
        let root_sys = tempfile::TempDir::new().unwrap();
        let root_sys_path = root_sys.path().to_owned();
        let pam_mod = write_bytes(
            &root_sys_path,
            "lib/security/pam_future_glibc.so",
            &build_elf64(
                None,
                &["libc.so.6"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_999.0"])],
            ),
        );
        let service_body = format!("auth required {}\n", pam_mod.display());
        write_bytes(&root_sys_path, "etc/pam.d/login", service_body.as_bytes());

        let fake_sys = Fake::script(&[Step::Hidden], Code::Right);
        let pam_sys = Pam::with_abi_preflight(
            &root_sys_path,
            Box::new(Shared {
                fake: Arc::clone(&fake_sys),
                _root: root_sys,
            }),
            counted_owner,
            || false,
            Box::new(SystemAbiPreflight),
        );

        assert_eq!(
            pam_sys.available(),
            Err(UnavailableReason::PamAbiIncompatible)
        );
        assert_eq!(
            check(&pam_sys, RIGHT, 0),
            unavailable(UnavailableReason::PamAbiIncompatible)
        );
        assert_eq!(ACCOUNT_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(fake_sys.calls(), []);
    }

    #[test]
    fn compatible_pam_abi_allows_pam_password_check_and_preserves_backoff() {
        use super::super::pam_abi::test_fixtures::build_elf64;

        let build_world = |code: Code| {
            let root = tempfile::TempDir::new().unwrap();
            let root_path = root.path().to_owned();
            let libc_path = write_bytes(
                &root_path,
                "app/lib/libc.so.6",
                &build_elf64(
                    Some("libc.so.6"),
                    &[],
                    &[],
                    &[],
                    &["GLIBC_2.2.5", "GLIBC_2.42", "GLIBC_2.43"],
                    &[],
                ),
            );
            write_bytes(
                &root_path,
                "lib/security/pam_unix.so",
                &build_elf64(
                    None,
                    &["libhelper.so.1"],
                    &[],
                    &[],
                    &[],
                    &[("libc.so.6", &["GLIBC_2.42"])],
                ),
            );
            write_bytes(
                &root_path,
                "usr/lib/libhelper.so.1",
                &build_elf64(
                    Some("libhelper.so.1"),
                    &["libc.so.6"],
                    &[],
                    &[],
                    &[],
                    &[("libc.so.6", &["GLIBC_2.43"])],
                ),
            );
            write_bytes(
                &root_path,
                "etc/pam.d/common-auth",
                b"auth required pam_unix.so\n",
            );
            let maps = format!(
                "7f000000-7f100000 r-xp 00000000 00:00 1 {}\n",
                libc_path.display()
            );
            let fake = Fake::script(&[Step::Hidden], code);
            let pam = Pam::with_abi_preflight(
                &root_path,
                Box::new(Shared {
                    fake: Arc::clone(&fake),
                    _root: root,
                }),
                owner,
                || false,
                Box::new(RealPreflightWithMaps {
                    maps_text: Some(maps),
                    ld_library_path: None,
                }),
            );
            (pam, fake)
        };

        let (pam, fake) = build_world(Code::Right);
        assert_eq!(pam.available(), Ok(()));
        assert_eq!(check(&pam, RIGHT, 0), VERIFIED);
        assert_eq!(check(&pam, "wrong", 100), FAILED);
        assert_eq!(fake.calls().len(), 2);

        // Post-auth PAM_SYSTEM_ERR still returns PamSystemError and counts toward backoff.
        let (pam_sys_err, fake_sys_err) = build_world(Code::Fixed(4));
        for now in [0, 100, 200] {
            assert_eq!(
                check(&pam_sys_err, RIGHT, now),
                unavailable(UnavailableReason::PamSystemError)
            );
        }
        assert_eq!(fake_sys_err.calls().len(), 3);
        assert_eq!(
            check(&pam_sys_err, RIGHT, 300),
            AuthOutcome::Failed {
                exhausted: true,
                retry_in_ms: Some(Backoff::REFUSAL_MS - 100),
            }
        );
        assert_eq!(
            fake_sys_err.calls().len(),
            3,
            "backoff refusal must block the 4th attempt before asking PAM"
        );
    }
}
