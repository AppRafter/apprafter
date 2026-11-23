// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-993's foreground-only notification-authorization bridge: the typed
//! read and the one explicit ask the unlocked main window may make of the
//! OS, over the SAME verified identity facts and the SAME honest
//! `UNUserNotificationCenter` authorization as the send route
//! ([`crate::notifier::macos_notice`]) — reused, never re-interpreted.
//!
//! # The two commands, and what each may do
//!
//! [`read_foreground`] answers what the OS records about this app's
//! notification permission: ONE non-prompting settings query (the route's
//! own [`crate::notifier::macos_notice`] reader, converted to the wire
//! type). It NEVER asks — not on any input, in any state, on any platform.
//! [`request_foreground`] is the only path to the OS prompt, and the ask
//! runs only when every guard passes, in this order, each fact asked fresh
//! at the initiation of THIS call:
//!
//! 1. the MAIN window invoked it (the command wrapper checks the webview
//!    label; a foreign webview gets the codeless safe refusal);
//! 2. the app is unlocked — the gate refuses while locked, and the body
//!    re-checks the lock so a transition between the gate and the body
//!    answers the same locked refusal (also once more inside the ask, as
//!    the last check before the OS is involved);
//! 3. the route is eligible — on macOS exactly the send route's facts
//!    ([`crate::notifier::macos_notice`]'s development veto and
//!    main-bundle verification, asked fresh per call; a refusal answers
//!    [`NoticePermission::Unsupported`] without reading anything, the way
//!    the route refuses before anything is read); on any other platform
//!    there is no route and the answer is the same `unsupported`;
//! 4. the MAIN window is visible now, and the CURRENT `osNotify`
//!    preference is on — either missing, and the request answers
//!    `asked: false` with the state it then reads;
//! 5. the ONE ask-at-a-time flag this app owns ([`Foreground`]'s single
//!    flight) is reserved BEFORE the permission read — a competing
//!    explicit request neither reads ahead of the flight's own
//!    read-and-decide nor reaches a second ask; it waits for nothing and
//!    answers the state it then sees;
//! 6. the state is actually `not_determined` (the reserved flight's own
//!    read) — authorized, denied, quiet and an unreadable state are
//!    already answers, and asking over them would prompt for nothing;
//!    the flight is released either way;
//! 7. and the transition facts — the lock, the CURRENT preference, and
//!    the window's visibility NOW — re-asked as the very last check,
//!    after the possibly delayed read, still allow it — only then does
//!    the OS prompt go out.
//!
//! WI-997 adds one persistence-only body beside them:
//! [`take_introduction`], the first-unlock introduction's
//! once-per-installation offer. It touches no OS service — it answers
//! the store's own marker, marking it when it was unset — so the
//! introductory panel is offered once per installation, across
//! restarts, while the honest read and the ask keep their meanings
//! unchanged (the marker is not a permission and never stands in for
//! one).
//!
//! WI-998 gives Windows its own honest answer on the read side, beside
//! the ask pair: [`read_foreground`] on Windows answers from the send
//! route's own wired capability
//! ([`crate::notifier::windows_notice::read_status`]) — the sender's
//! identity-before-setting decision (the plugin's presence, the path
//! veto, the installed identity of THIS exe, then ONE fresh
//! non-prompting `ToastNotifier.Setting()` query), mapped by
//! [`windows_setting_permission`]. There is nothing to ask on Windows
//! and this bridge adds none: the ask and the introduction stay the
//! macOS route's alone ([`route_eligible`] refuses everywhere else), so
//! a Windows unlock, a Windows toggle, an open or a reopen can request
//! nothing and consume no marker. A denied, unknown, unverified or
//! development answer makes no grant claim, and what the OS then
//! displays is not verified anywhere here.
//!
//! # Honesty
//!
//! The ask's answer is the OS's own: granted is `authorized`, refused is
//! `denied`, a failed ask is `unknown` — never converted to a grant, and
//! every refusal of the ask answers the actual state read at that moment
//! (`asked: false`). No lock is held across the OS dialog: the guards
//! read lock-free facts and the single flight is a compare-and-swap on
//! one flag, released the moment the OS answers; the ask itself waits on
//! the OS's own completion callback, on the blocking pool like every
//! command that waits for an OS prompt.
//!
//! The macOS pieces live in the `#[cfg(target_os = "macos")]` wiring
//! below: the ask is the real
//! `UNUserNotificationCenter` authorization request for THIS bundle (the
//! options are the alert authorization the notices deliver under —
//! nothing more is claimed), wrapped in the same ObjC exception guard the
//! route's reads use. No webview capability names a plugin command: the
//! ask is Rust's own call, and the capability authorizes exactly the two
//! app commands (`capabilities/main.json5`). The bridge names no plugin
//! crate and no host permission service, borrows no Terminal, and runs
//! no shell or SDK tool; the stand-in gates live in
//! `tests/macos_notice_permission.rs`, and the Darwin-target compile of
//! the literal ask surface — [`native::ask_once`], imports included,
//! excluding only the `objc2::exception::catch` wrapper (whose helper
//! needs an Apple-target ObjC compiler no SDK-less sandbox has) — is
//! reproduced per review with byte hashes recorded in the work item
//! (GOTCHA-828's technique, now against the committed file's own text).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use apprafter_desktop_ipc::{
    NoticePermission, NoticePermissionIntroduction, NoticePermissionOutcome, UiError,
};
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

use crate::app::Shell;
use crate::errors::DesktopError;

/// The non-prompting read: the OS's own authorization record for this
/// bundle, as one query answered. The ONE Arc per app serves every read;
/// the stand-ins inject a mutable one so deny, first grant and revocation
/// run on one bridge.
pub type PermissionReader = Arc<dyn Fn() -> NoticePermission + Send + Sync>;

/// The explicit ask: the real authorization request, answered once the
/// OS's dialog is answered. It may block for minutes — the person decides
/// — exactly like the OS prompt an unlock waits for.
pub type PermissionRequester = Arc<dyn Fn() -> NoticePermission + Send + Sync>;

/// The facts a request's guards decide on, each asked fresh by the
/// caller at the initiation of the ask — never cached, never derived.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// The platform's foreground route may own the ask (on macOS: the
    /// send route's identity facts pass; elsewhere: never).
    pub eligible: bool,
    /// The MAIN window is visible now.
    pub visible: bool,
    /// The CURRENT `osNotify` preference is on.
    pub os_notify: bool,
}

/// The one bridge this app owns: the platform-wired read and ask, and
/// the single ask-at-a-time flag. Managed app state — one per app, so
/// competing explicit requests meet at this one flag. No lock is held
/// across the OS dialog: the flag is a compare-and-swap, released the
/// moment the ask's answer is known.
pub struct Foreground {
    in_flight: AtomicBool,
    read: PermissionReader,
    ask: PermissionRequester,
}

impl Foreground {
    /// The bridge over the given read and ask. The tests' door: stand-ins
    /// in, production wiring out.
    pub fn new(read: PermissionReader, ask: PermissionRequester) -> Self {
        Self {
            in_flight: AtomicBool::new(false),
            read,
            ask,
        }
    }

    /// The platform's own bridge: the real non-prompting read and the
    /// real ask on macOS, and the honest `unsupported` answer everywhere
    /// else — never a stand-in for a state the platform cannot know.
    pub fn platform() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::new(
                Arc::new(|| {
                    NoticePermission::from(crate::notifier::macos_notice::read_authorization())
                }),
                Arc::new(native::request_authorization),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::new(
                Arc::new(|| NoticePermission::Unsupported),
                Arc::new(|| NoticePermission::Unsupported),
            )
        }
    }

    /// What the OS records now: one non-prompting read. This NEVER asks —
    /// the only path to the ask is [`Self::request`], and no input reaches
    /// it from here.
    pub fn read(&self) -> NoticePermission {
        (self.read)()
    }

    /// The explicit ask under the full guard sequence ([`Facts`], the
    /// single flight reserved BEFORE the permission read, the
    /// undetermined state, and the caller's own last transition check).
    /// Every refusal answers `asked: false` with the actual state read at
    /// that moment; only the one ask that passes everything answers
    /// `asked: true` with the OS's own answer.
    pub fn request(&self, facts: Facts, transition: impl Fn() -> bool) -> NoticePermissionOutcome {
        // The ask exists only for an eligible route, and a route refusal
        // answers `unsupported` without reading anything — the same
        // refuse-before-anything-is-read order the send route binds with.
        if !facts.eligible {
            return not_asked(NoticePermission::Unsupported);
        }
        // A hidden window, or the preference off: nothing is asked; the
        // actual state is the honest answer to carry instead.
        if !facts.visible || !facts.os_notify {
            return not_asked(self.read());
        }
        // The ONE ask at a time across the whole app, reserved BEFORE the
        // permission read: a competing explicit request neither reads
        // ahead of the flight's own read-and-decide nor reaches a second
        // ask — it waits for nothing and answers the state it then sees.
        if self.in_flight.swap(true, Ordering::SeqCst) {
            return not_asked(self.read());
        }
        // The reserved flight's own read: only an undetermined state may
        // be asked. Every other state is already the answer, and an
        // unreadable one is no ground to prompt over; the flight is
        // released either way, so a refusal here locks out no later
        // honest request.
        let current = self.read();
        if current != NoticePermission::NotDetermined {
            self.in_flight.store(false, Ordering::SeqCst);
            return not_asked(current);
        }
        // The last check, as close to the ask as it can be: the
        // transition facts — the lock, the CURRENT preference, and the
        // window's visibility NOW — are asked again after the possibly
        // delayed read, and a change between the guards and here refuses
        // without asking, releasing the flight.
        if transition() {
            self.in_flight.store(false, Ordering::SeqCst);
            return not_asked(self.read());
        }
        let state = (self.ask)();
        self.in_flight.store(false, Ordering::SeqCst);
        NoticePermissionOutcome { asked: true, state }
    }
}

/// A refused request's answer: the ask did not go out, and the state says
/// what the OS records instead.
fn not_asked(state: NoticePermission) -> NoticePermissionOutcome {
    NoticePermissionOutcome {
        asked: false,
        state,
    }
}

/// The MAIN-only refusal: a codeless safe word, the readiness handshake's
/// shape — the foreign page learns nothing beyond the window fact it
/// already knows.
pub(crate) fn main_only() -> UiError {
    UiError {
        code: None,
        message: "the notification authorization belongs to the main window".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// Whether the platform's foreground route may own the ask: on macOS the
/// send route's own identity facts, asked fresh; nowhere else.
#[cfg(target_os = "macos")]
fn route_eligible<R: Runtime>(app: &AppHandle<R>) -> Result<(), &'static str> {
    crate::notifier::macos_notice::route_eligible(app)
}

/// The word for a platform this bridge has no route on: said in the log,
/// answered as the typed `unsupported` state — never as a grant.
#[cfg(not(target_os = "macos"))]
const UNSUPPORTED_PLATFORM: &str = "no macOS notification authorization exists on this platform";

#[cfg(not(target_os = "macos"))]
fn route_eligible<R: Runtime>(_: &AppHandle<R>) -> Result<(), &'static str> {
    Err(UNSUPPORTED_PLATFORM)
}

/// The read command's body ([`crate::commands::notice_permission_read`]):
/// the honest state, or the same locked refusal the gate gives. NEVER an
/// ask — see [`Foreground::read`]. On Windows the answer is the send
/// route's own read-only capability
/// ([`crate::notifier::windows_notice::read_status`]), asked fresh for
/// this command; the ask route below stays macOS's alone.
pub fn read_foreground<R: Runtime>(
    app: &AppHandle<R>,
    shell: &Shell,
) -> Result<NoticePermission, DesktopError> {
    if shell.lock.is_locked() {
        return Err(DesktopError::Locked);
    }
    // WI-998: Windows has a real read and no ask. The sender's
    // identity-before-setting decision is consulted fresh for THIS
    // command — plugin, veto, identity, then the one setting query — and
    // an unverified or development copy answers `unsupported` without a
    // setting query. If the setting query itself fails, the answer is `unknown`.
    // The macOS bridge below is untouched, and the ask ([`route_eligible`]
    // refusing everywhere but macOS) never reaches this branch.
    #[cfg(target_os = "windows")]
    {
        if app.try_state::<Foreground>().is_none() {
            return Ok(NoticePermission::Unsupported);
        }
        return Ok(crate::notifier::windows_notice::read_status(app));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let Some(bridge) = app.try_state::<Foreground>() else {
            return Ok(NoticePermission::Unsupported);
        };
        match route_eligible(app) {
            Err(reason) => {
                tracing::debug!(reason, "the notification authorization is unsupported here");
                Ok(NoticePermission::Unsupported)
            }
            Ok(()) => Ok(bridge.read()),
        }
    }
}

/// The Windows read's honest mapping (WI-998): the send route's own
/// capability table ([`crate::notifier::windows_notice::capability`]),
/// turned into the shared permission union. Pure, compiled and tested on
/// every OS — only the Windows readers that feed it are target-only. The
/// OS's own answer decides: `enabled` is `authorized`, every typed
/// denial is `denied`, a failed read is `unknown`. There is NO
/// `not_determined` here — Windows's read has no ask behind it, so no
/// read can arm the macOS request flow — and the identity refusals
/// (plugin absent, development binary, unverified installation) answer
/// `unsupported` before any setting is read.
pub fn windows_setting_permission(
    setting: crate::notifier::windows_notice::capability::Setting,
) -> NoticePermission {
    use crate::notifier::windows_notice::capability::Setting;
    match setting {
        Setting::Enabled => NoticePermission::Authorized,
        Setting::Disabled(_) => NoticePermission::Denied,
        Setting::Failed => NoticePermission::Unknown,
    }
}

/// The request command's body ([`crate::commands::notice_permission_request`]):
/// the guards at initiation, the single flight, and the honest answer.
/// The lock is re-checked here exactly like the gate checks it — a
/// transition between the gate and this body answers the same refusal —
/// and the transition facts (lock, preference, AND the window's
/// visibility) are asked once more inside [`Foreground::request`], after
/// the possibly delayed permission read, as the last check before the OS
/// is involved. No lock is held across the OS dialog.
pub fn request_foreground<R: Runtime>(
    app: &AppHandle<R>,
    window: &WebviewWindow<R>,
    shell: &Shell,
) -> Result<NoticePermissionOutcome, DesktopError> {
    if shell.lock.is_locked() {
        return Err(DesktopError::Locked);
    }
    let Some(bridge) = app.try_state::<Foreground>() else {
        return Ok(not_asked(NoticePermission::Unsupported));
    };
    let eligible = match route_eligible(app) {
        Ok(()) => true,
        Err(reason) => {
            tracing::debug!(reason, "the notification authorization is unsupported here");
            false
        }
    };
    let facts = Facts {
        eligible,
        // A failed visibility ask is no fact of a visible window: the
        // request is refused, the state answers instead.
        visible: window.is_visible().unwrap_or(false),
        os_notify: shell.settings.os_notify_enabled(),
    };
    Ok(bridge.request(facts, || {
        // The facts that may have moved while the permission read ran,
        // asked fresh: the window hidden again, a lock, a settings
        // change — any of them refuses the ask at the last check.
        !window.is_visible().unwrap_or(false)
            || shell.lock.is_locked()
            || !shell.settings.os_notify_enabled()
    }))
}

/// The introduction-take command's decision core (WI-997), the same
/// shape [`Foreground::request`] gives the ask: the tests' door — stand-
/// in bridge and closures in, the REAL decision out. Every fact is
/// decided here, natively, and every refusal is the typed `false` with
/// nothing written:
///
/// 1. the route must be eligible, the MAIN window visible NOW, and the
///    CURRENT `osNotify` preference on — each refused at initiation
///    before anything is read or claimed;
/// 2. the bridge's own read — the possibly delayed OS query — must
///    answer exactly [`NoticePermission::NotDetermined`]: an answered,
///    quiet or unreadable record is already the answer, and asking or
///    claiming over it would introduce for nothing;
/// 3. the mutable facts are re-asked after that delayed read (the
///    caller's `transition`): a window that hid or a lock refuses the
///    claim;
/// 4. and only then does the claim run — the store's writer lock re-reads
///    the osNotify preference INSIDE, so a save that landed while the
///    read ran refuses without writing.
///
/// `showIntroduction: true` means THIS call durably claimed the offer;
/// every other path is `false`. An erroring claim is the error it is —
/// the caller stays silent either way.
pub fn take_decision(
    bridge: &Foreground,
    facts: Facts,
    claim: impl FnOnce() -> Result<bool, DesktopError>,
    transition: impl Fn() -> bool,
) -> Result<NoticePermissionIntroduction, DesktopError> {
    let refused = NoticePermissionIntroduction {
        show_introduction: false,
    };
    if !facts.eligible || !facts.visible || !facts.os_notify {
        return Ok(refused);
    }
    if bridge.read() != NoticePermission::NotDetermined {
        return Ok(refused);
    }
    if transition() {
        return Ok(refused);
    }
    let claimed = claim()?;
    Ok(NoticePermissionIntroduction {
        show_introduction: claimed,
    })
}

/// The introduction-take command's body
/// ([`crate::commands::notice_permission_introduction_take`], WI-997):
/// the WHOLE decision is native. It rejects without writing unless every
/// fact holds — the route and bundle eligible, the MAIN window visible,
/// unlocked, the current `osNotify` preference on (re-read inside the
/// store's writer lock at the claim), and the bridge's own read answering
/// exactly `NotDetermined` — re-asking the mutable facts (visible, lock)
/// after the possibly delayed read. `showIntroduction` is true only when
/// THIS call durably claimed the once-per-installation offer; every
/// refusal — ineligible, already claimed — is the typed `false`, an
/// erroring claim stays the error it is, and either way the webview
/// shows nothing on it. The honest authorization never changes: the read
/// command's answer alone says what the OS allows, and the ask stays the
/// one explicit path. The lock is re-checked here exactly like the
/// pair's bodies check it.
pub fn take_introduction<R: Runtime>(
    app: &AppHandle<R>,
    window: &WebviewWindow<R>,
    shell: &Shell,
) -> Result<NoticePermissionIntroduction, DesktopError> {
    if shell.lock.is_locked() {
        return Err(DesktopError::Locked);
    }
    let Some(bridge) = app.try_state::<Foreground>() else {
        return Ok(NoticePermissionIntroduction {
            show_introduction: false,
        });
    };
    let eligible = match route_eligible(app) {
        Ok(()) => true,
        Err(reason) => {
            tracing::debug!(reason, "the notification authorization is unsupported here");
            false
        }
    };
    let facts = Facts {
        eligible,
        // A failed visibility ask is no fact of a visible window: the
        // take refuses, and nothing is claimed or shown.
        visible: window.is_visible().unwrap_or(false),
        os_notify: shell.settings.os_notify_enabled(),
    };
    take_decision(
        &bridge,
        facts,
        // The claim: the store's writer lock re-reads osNotify inside.
        || shell.settings.offer_notice_permission_introduction(),
        // The mutable facts that may have moved while the permission
        // read ran, asked fresh; the osNotify fact is the claim's own
        // in-lock check.
        || !window.is_visible().unwrap_or(false) || shell.lock.is_locked(),
    )
}

#[cfg(target_os = "macos")]
impl From<crate::notifier::macos_notice::Authorization> for NoticePermission {
    fn from(authorization: crate::notifier::macos_notice::Authorization) -> Self {
        match authorization {
            crate::notifier::macos_notice::Authorization::Authorized => Self::Authorized,
            crate::notifier::macos_notice::Authorization::Denied => Self::Denied,
            crate::notifier::macos_notice::Authorization::NotDetermined => Self::NotDetermined,
            crate::notifier::macos_notice::Authorization::Quiet => Self::Quiet,
            crate::notifier::macos_notice::Authorization::Failed => Self::Unknown,
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    //! The concrete macOS ask: the real `UNUserNotificationCenter`
    //! authorization request for THIS bundle, answered on the OS's own
    //! completion callback. The read lives with the send route (reused,
    //! never copied); only the ask is new here.
    //!
    //! Two facts about this module's compilation, kept exact:
    //! - `Bool` lives at `objc2::runtime::Bool` — the pinned objc2 0.6.x
    //!   has NO root re-export (`use objc2::Bool;` does not compile on the
    //!   macOS target; every Linux check compiles clean either way, which
    //!   is why the literal module is target-type-checked for real, below).
    //! - The ask surface itself — [`ask_once`], imports included — is
    //!   compiled verbatim for `aarch64-apple-darwin` in the review's
    //!   scratch rlib (byte-hashes recorded in the work item); the ONE
    //!   excluded piece is the `objc2::exception::catch` wrapper in
    //!   [`request_authorization`], whose helper needs an Apple-target
    //!   ObjC compiler no SDK-less sandbox has.

    use std::sync::mpsc::channel;

    use block2::RcBlock;
    use objc2::exception::catch;
    use objc2::runtime::Bool;
    use objc2_foundation::NSError;
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

    use super::NoticePermission;

    /// The real ask: the alert authorization the notices deliver under,
    /// requested once and answered on the OS's own completion callback —
    /// the ask may stay open for minutes, like the OS prompt an unlock
    /// waits for. A raised exception (Apple documents the center to raise
    /// for a process outside an app bundle) and a completion with an
    /// error answer `unknown` — never a grant, never a denial of
    /// something the OS did not say.
    pub(super) fn request_authorization() -> NoticePermission {
        // The ObjC-exception guard around Apple's documented throwing
        // entry point. The ONLY piece excluded from the Darwin target
        // type check: `objc2/exception` pulls objc2-exception-helper,
        // whose build needs an Apple-target ObjC compiler (no macOS SDK
        // here). [`ask_once`] — the surface itself, imports included —
        // is compiled verbatim for the target instead.
        catch(std::panic::AssertUnwindSafe(ask_once))
            .unwrap_or(None)
            .unwrap_or(NoticePermission::Unknown)
    }

    /// The ask surface, verbatim: the completion block
    /// (`Fn(Bool, *mut NSError)`), `currentNotificationCenter`, and the
    /// authorization request with the alert option — answered on the
    /// OS's own callback and awaited on this thread. This function's
    /// text is what the review's Darwin scratch rlib compiles
    /// byte-identically (its imports included).
    fn ask_once() -> Option<NoticePermission> {
        let (sender, receiver) = channel();
        let handler = RcBlock::new(move |granted: Bool, error: *mut NSError| {
            let answer = if !error.is_null() {
                NoticePermission::Unknown
            } else if granted.as_bool() {
                NoticePermission::Authorized
            } else {
                NoticePermission::Denied
            };
            let _ = sender.send(answer);
        });
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &handler,
        );
        receiver.recv().ok()
    }
}
