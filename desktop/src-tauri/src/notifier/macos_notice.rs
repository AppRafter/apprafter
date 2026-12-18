// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The macOS approval-notice route (WI-990): the macOS sibling of
//! `native_notice` and `windows_notice` — beside them, not merged into
//! them, so their slices stay untouched. The same pinned app-owned
//! notification plugin (2.7.*) and the same generic post-commit dispatch
//! (`runtime_notice`'s hook: the publication's acceptance, the quit, a
//! protected pause, the fresh `osNotify` preference, per-target admission)
//! deliver the SAME carried B100 words as Linux and Windows; only the
//! platform facts differ, and they stay three separate facts:
//!
//! 1. **The development veto.** The pinned plugin, on macOS, names the
//!    launched Terminal's bundle id (`com.apple.Terminal`) for a
//!    development build and delivers under ITS permission — borrowed. The
//!    route mirrors the plugin's own rule ([`tauri::is_dev`]) and refuses
//!    before anything is shown: no bundle id is ever claimed from a
//!    development build, and Terminal's authorization is never borrowed.
//! 2. **The running main bundle's identity — verified, separately.** A
//!    non-development build only means the plugin WILL name the configured
//!    bundle id; it does not mean this process IS that app. The bind
//!    verifies `NSBundle.mainBundle`: its `bundleIdentifier` must equal
//!    the configured identifier (the exact id the route would claim), the
//!    bundle must be an application package (`CFBundlePackageType: APPL`),
//!    and the bundle's own executable must be THIS executable, compared by
//!    canonicalized paths. Any miss — no bundle, a foreign id, a bare
//!    unbundled binary, a copied executable — is [`UNVERIFIED_IDENTITY`]:
//!    said exactly, never treated as a grant and never as a denial.
//! 3. **The authorization status — read fresh, for every send.** ONE
//!    injected reader — the real `UNUserNotificationCenter` settings for
//!    THIS bundle (`getNotificationSettingsWithCompletionHandler`, the
//!    non-prompting read; the OS's own record of what it will do with the
//!    notifications the plugin attributes to this bundle id) — is
//!    consulted on each admitted dispatch, so denial, the first grant and
//!    revocation are honored at send time, not at bind time, without a
//!    restart. [`Authorization::Authorized`] alone grants; [`Authorization::Denied`],
//!    [`Authorization::NotDetermined`], [`Authorization::Quiet`] (the provisional/ephemeral
//!    states, which are not the standing banner grant) and a failed or
//!    unknown read each refuse with their own word, and a refused moment
//!    answers `NoticeOutcome::Unavailable` without ever invoking the raw
//!    queue. No authorization is ever REQUESTED here — the background
//!    cycle must not prompt; the foreground ask is WI-991's — and the
//!    desktop plugin's constant permission answer is never consulted.
//!    Bind reads none of it: an eligible bundle binds regardless of the
//!    initial permission.
//!
//! A missing plugin, the development veto or an unverified bundle prevents
//! binding; the OS's current authorization gates individual sends. **Queued
//! is never displayed**: the plugin dispatches on a background thread, and
//! what a real Mac then SHOWS, and whether a click arrives, is unverified
//! without an owner-side run — no claim is made here. The plugin cannot
//! close a shown macOS notification (`remove_active` does nothing there),
//! so the lock withdraws nothing on this platform: said, never claimed
//! otherwise. Order is the same contract as Linux and Windows: action
//! handling registers BEFORE any show, so every shown notice is tracked and
//! its id stays mappable — the click is trusted only for the id (the ONE
//! shared bounded table, [`crate::notifier::notice_routes::Tracked`],
//! consume-on-use, `tap` only), which rides the SAME activation sink as the
//! other routes ([`crate::notifier::notice_actions`]: reveal first, then the
//! frozen `navigate` only for an unlocked shell). No webview capability is
//! configured: the plugin's JS commands stay ungranted
//! (`capabilities/main.json5`), and this module is Rust-side only. The
//! concrete Apple readers live in the `#[cfg(target_os = "macos")]`
//! `native` module below, compiled nowhere else and exercised by no host
//! OS, no shell tool, no SDK substitute and no network; this small module's
//! decision is a four-word match — not a second hierarchy — and the
//! integration gate (`tests/macos_notice.rs`) drives the production gate
//! with owned fixtures.

/// The honest bind refusal: the app does not own the plugin this start.
pub const PLUGIN_ABSENT: &str = "the app does not own the notification plugin this start";

/// The honest registration refusal: action handling could not be
/// registered, so nothing may be shown — an untracked id is never spent.
pub const ACTIONS_REFUSED: &str =
    "the notification plugin refused action handling; nothing will be shown";

/// A development build: the pinned plugin would name `com.apple.Terminal`
/// and deliver under its permission, so the route never claims any bundle
/// id from one and reads nothing else.
pub const DEVELOPMENT_BINARY: &str = "this is a development build; the notification would \
     borrow com.apple.Terminal's permission, so no bundle id is claimed";

/// The running main bundle does not identify this app: no bundle, a
/// foreign bundle id, not an application package, or an executable that is
/// not this one. The configured bundle id stays unclaimed — exactly said,
/// neither a grant nor a denial.
pub const UNVERIFIED_IDENTITY: &str =
    "the running main bundle does not identify this app; the configured bundle id stays \
     unclaimed";

/// The OS's own record denies AppRafter's notifications.
pub const DENIED: &str = "macOS records AppRafter's notifications as denied";

/// The user has not decided yet. The OS said so; nothing is granted, and
/// the background cycle never asks.
pub const UNDETERMINED: &str =
    "the user has not decided AppRafter's notification permission; the route never \
     prompts from a background cycle";

/// The OS records a quiet or temporary authorization (provisional or
/// ephemeral) — not the standing state this route delivers banners under.
pub const QUIET_AUTHORIZATION: &str =
    "the OS records quiet or temporary authorization; banner delivery is not authorized";

/// The OS's authorization could not be read (a failed query, a bound
/// exceeded, a value this build does not know): indeterminate, never
/// granted.
pub const INDETERMINATE: &str =
    "the OS's notification authorization could not be read; the capability is unknown";

use std::sync::Arc;

use crate::notifier::runtime::{NoticeOutcome, NoticeTransport};

/// The fresh per-send read: the real `UNUserNotificationCenter`
/// authorization status for this bundle, as one non-prompting query
/// answered. The ONE Arc per start serves each send gate; the integration
/// gate injects a mutable stand-in so deny, first grant and revocation run
/// on ONE production binding.
pub type AuthorizationReader = Arc<dyn Fn() -> Authorization + Send + Sync>;

/// The OS's own authorization answer for this bundle, as the real
/// `UNUserNotificationCenter` settings read answered — no prompt, no poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorization {
    /// The documented authorized state: the OS's record lets this app
    /// deliver notifications.
    Authorized,
    /// The OS's record denies them.
    Denied,
    /// The user has not decided.
    NotDetermined,
    /// A quiet or temporary authorization (provisional, ephemeral) — not
    /// the standing banner grant.
    Quiet,
    /// The read itself failed (a raised exception, a bound exceeded, or a
    /// status value this build does not know): the OS said nothing usable.
    Failed,
}

impl Authorization {
    /// The fixed refusal word for a read that is not the documented
    /// authorized state; `None` for the authorized one. Every word refuses
    /// exactly its own fact and claims no grant.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Authorization::Authorized => None,
            Authorization::Denied => Some(DENIED),
            Authorization::NotDetermined => Some(UNDETERMINED),
            Authorization::Quiet => Some(QUIET_AUTHORIZATION),
            Authorization::Failed => Some(INDETERMINATE),
        }
    }
}

/// The bound sender: the ONE injected reader wrapped around the raw queue,
/// so every send gates on a FRESH read — denied, first granted and revoked
/// are honored at send time, not at bind time, on the one production
/// binding and without a restart. A refused moment answers
/// `NoticeOutcome::Unavailable` with the exact word and the raw queue is
/// never invoked; only an authorized read lets the raw queue run. No
/// polling: one read per send attempt.
pub fn gated_transport(reader: AuthorizationReader, raw: NoticeTransport) -> NoticeTransport {
    Arc::new(move |notice| match reader().refusal() {
        None => raw(notice),
        Some(reason) => NoticeOutcome::Unavailable(reason),
    })
}

#[cfg(target_os = "macos")]
mod native {
    //! The concrete macOS sender, bundle verification and authorization
    //! reader. Compiled ONLY for the macOS target: the plugin, the
    //! `NSBundle` identity scan and the `UNUserNotificationCenter` settings
    //! read live here, over the small contract the rest of this module
    //! proves on every OS.

    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::exception::catch;
    use objc2_foundation::{NSBundle, NSString};
    use objc2_user_notifications::{
        UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter,
    };
    use tauri::{AppHandle, Manager, Runtime};
    use tauri_plugin_notification::{Notification, NotificationExt as _};

    use super::super::notice_actions::NoticeActivationSink;
    use super::super::runtime::{NoticeHook, NoticeOutcome, NoticePreference, NoticeTransport};
    use super::super::words::ApprovalNotice;
    use super::{
        gated_transport, Authorization, AuthorizationReader, ACTIONS_REFUSED, DEVELOPMENT_BINARY,
        PLUGIN_ABSENT, UNVERIFIED_IDENTITY,
    };
    use crate::notifier::notice_routes::Tracked;

    /// The read bound: the ONE query per send must not hang the scheduler
    /// thread if the OS never answers; a bound exceeded is `Failed` —
    /// indeterminate, never granted, and the next send reads again.
    const READ_BOUND: Duration = Duration::from_secs(2);

    /// The app-owned plugin itself (`tests/plugin_guard.rs`'s shape): the
    /// macOS builder `lib.rs` registers, beside Linux's and Windows' own.
    /// No webview capability is configured — the plugin's JS commands stay
    /// ungranted (`capabilities/main.json5`); this module is Rust-side
    /// only.
    pub fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
        tauri_plugin_notification::init()
    }

    /// Binds the macOS route: the development veto, the main bundle's
    /// identity verification, action handling registered BEFORE any show
    /// (the module docs' order is the contract), and the honest hook built
    /// around the ONE injected reader that checks the authorization on
    /// each send. Bind itself reads no permission: an eligible bundle
    /// binds regardless of the initial answer, and a later change in
    /// System Settings applies at the next send without a restart.
    pub fn bind<R: Runtime>(
        app: &AppHandle<R>,
        activation: NoticeActivationSink,
        os_notify: NoticePreference,
    ) -> NoticeHook {
        if app.try_state::<Notification<R>>().is_none() {
            tracing::warn!(
                reason = PLUGIN_ABSENT,
                "the macOS notice route is unavailable"
            );
            return NoticeHook::unavailable(PLUGIN_ABSENT);
        }
        // Fact 1, the development veto: the plugin itself would borrow the
        // Terminal's permission for this build, so no bundle id is claimed
        // and nothing else is read.
        if tauri::is_dev() {
            tracing::warn!(
                reason = DEVELOPMENT_BINARY,
                "the macOS notice route is unavailable"
            );
            return NoticeHook::unavailable(DEVELOPMENT_BINARY);
        }
        // Fact 2, the running main bundle's identity, verified separately
        // from the veto and from the authorization (which bind never
        // reads).
        let configured = app.config().identifier.clone();
        if !bundle_is_app(&configured) {
            tracing::warn!(
                reason = UNVERIFIED_IDENTITY,
                id = configured.as_str(),
                "the macOS notice route is unavailable"
            );
            return NoticeHook::unavailable(UNVERIFIED_IDENTITY);
        }
        // Action handling BEFORE any show: every later show is tracked in
        // the ONE shared bounded table and its id stays mappable to its
        // target. A refusal shows nothing, ever.
        let tracked = Arc::new(Mutex::new(Tracked::default()));
        let click_target = Arc::clone(&tracked);
        let click_activation = Arc::clone(&activation);
        if app
            .notification()
            .on_action(move |action| {
                // Only the notice body's click navigates (the plugin names
                // the OS's default response `tap` on macOS), and ONLY the
                // ID is trusted: it must be one this route issued and
                // still holds — consumed ON USE from the shared table, so
                // a duplicate or replayed signal for one notice, and any
                // identity this route never minted, answers with a log
                // line and no activation. The OS notice's own words are
                // never read.
                if action.action_id() != "tap" {
                    tracing::debug!(
                        action = action.action_id(),
                        "an approval notice's non-click action arrived"
                    );
                    return;
                }
                let Some(id) = action.notification().map(|notice| notice.id()) else {
                    tracing::debug!("an approval notice's action arrived unreadable");
                    return;
                };
                let target = {
                    let mut held = click_target.lock().unwrap_or_else(|e| e.into_inner());
                    held.consume(id)
                };
                match target {
                    Some(target) => click_activation(&target),
                    None => tracing::info!(
                        id,
                        "an approval notice's click carried an unknown, spent or \
                         withdrawn identity; no activation"
                    ),
                }
            })
            .is_err()
        {
            tracing::warn!(
                reason = ACTIONS_REFUSED,
                "the macOS notice route is unavailable"
            );
            return NoticeHook::unavailable(ACTIONS_REFUSED);
        }
        // The authorization is not a bind decision: the reader is
        // consulted fresh on each admitted send, so denied, granted and
        // revoked move without a restart.
        let reader: AuthorizationReader = Arc::new(read_authorization);
        NoticeHook::live(
            gated_transport(reader, raw_transport(app, tracked)),
            os_notify,
        )
    }

    /// The runtime's RAW notice transport: one carried notice in, one
    /// typed outcome out — the queue itself, exactly the shape the other
    /// routes' transports have. The id is the app's own local identifier,
    /// minted here, fresh per queued show; the moment it is queued the
    /// shared association records it for the click (a refused show spends
    /// no id on an association: only a `Queued` outcome tracks). `show()`
    /// only QUEUES: the plugin dispatches on a background thread, and
    /// what the Mac then displays is the OS's act, unverified here —
    /// never claimed as delivered. The FRESH gate around this queue is
    /// [`gated_transport`].
    fn raw_transport<R: Runtime>(
        app: &AppHandle<R>,
        tracked: Arc<Mutex<Tracked>>,
    ) -> NoticeTransport {
        let app = app.clone();
        let next_id = Arc::new(AtomicI32::new(1));
        Arc::new(move |notice: &ApprovalNotice| {
            let id = next_id.fetch_add(1, Ordering::SeqCst);
            match app
                .notification()
                .builder()
                .id(id)
                .title(notice.title.clone())
                .body(notice.body.clone())
                .show()
            {
                Ok(()) => {
                    tracked
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .track(id, &notice.target);
                    NoticeOutcome::Queued { id }
                }
                Err(error) => NoticeOutcome::Refused(error.to_string()),
            }
        })
    }

    /// The real `UNUserNotificationCenter` authorization for THIS bundle:
    /// one non-prompting settings query per call (the read never asks —
    /// the foreground prompt is WI-991's), delivered to the OS's own
    /// queue and awaited once within the read bound. A raised exception
    /// (Apple documents `currentNotificationCenter` to raise for a process
    /// outside an app bundle), a bound exceeded, and a status value this
    /// build does not know all answer `Authorization::Failed` — the OS
    /// said nothing usable, and none of it is a grant. WI-993's
    /// foreground bridge reads through this same function, converted to
    /// the wire type over there — one reader, never a parallel one.
    pub(crate) fn read_authorization() -> Authorization {
        let read = || -> Option<Authorization> {
            let (sender, receiver) = channel();
            let block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                // SAFETY: the OS hands this completion a valid, non-null
                // settings object, valid for the block's duration.
                let status = unsafe { settings.as_ref() }.authorizationStatus();
                let _ = sender.send(decode_status(status));
            });
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.getNotificationSettingsWithCompletionHandler(&block);
            Some(match receiver.recv_timeout(READ_BOUND) {
                Ok(auth) => auth,
                Err(_) => Authorization::Failed,
            })
        };
        catch(std::panic::AssertUnwindSafe(read))
            .unwrap_or(None)
            .unwrap_or(Authorization::Failed)
    }

    /// The status values this build knows, kept exact; the provisional and
    /// ephemeral states are the documented quiet/temporary grants — not
    /// the standing authorized state this route delivers banners under.
    fn decode_status(status: UNAuthorizationStatus) -> Authorization {
        if status == UNAuthorizationStatus::Authorized {
            Authorization::Authorized
        } else if status == UNAuthorizationStatus::Denied {
            Authorization::Denied
        } else if status == UNAuthorizationStatus::NotDetermined {
            Authorization::NotDetermined
        } else if status == UNAuthorizationStatus::Provisional
            || status == UNAuthorizationStatus::Ephemeral
        {
            Authorization::Quiet
        } else {
            Authorization::Failed
        }
    }

    /// Whether the running MAIN BUNDLE identifies this app: the bundle id
    /// equals the configured identifier (the exact id the route claims),
    /// the bundle is an application package (`CFBundlePackageType: APPL`),
    /// and the bundle's own executable is THIS executable, compared by
    /// canonicalized paths (a symlinked launch resolves to the same file).
    /// A raised exception, a missing answer, or a comparison that cannot
    /// complete answers `false` — the id stays unclaimed, never a guessed
    /// match.
    fn bundle_is_app(identifier: &str) -> bool {
        let read = || -> Option<bool> {
            let bundle = NSBundle::mainBundle();
            let named = bundle.bundleIdentifier()?;
            if named.to_string() != identifier {
                return Some(false);
            }
            let package = bundle
                .objectForInfoDictionaryKey(&NSString::from_str("CFBundlePackageType"))?
                .downcast::<NSString>()
                .ok()?;
            if package.to_string() != "APPL" {
                return Some(false);
            }
            let bundle_exe = bundle.executablePath()?;
            let exe = std::env::current_exe().ok()?;
            Some(same_file(&bundle_exe, &exe))
        };
        catch(std::panic::AssertUnwindSafe(read))
            .unwrap_or(None)
            .unwrap_or(false)
    }

    /// Whether two paths name the same file, compared after
    /// canonicalization (symlinks resolved). A comparison that cannot
    /// complete is not a match — unverified, never guessed.
    fn same_file(bundle_exe: &NSString, exe: &Path) -> bool {
        let bundle_exe = PathBuf::from(bundle_exe.to_string());
        match (
            std::fs::canonicalize(&bundle_exe),
            std::fs::canonicalize(exe),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    /// WI-993's foreground authorization bridge reuses THIS route's
    /// identity facts, asked fresh per invocation — never a parallel
    /// interpretation: the same development veto first (the pinned plugin
    /// would borrow the Terminal's permission for a development build,
    /// and an ask must never ride it), then the same running-main-bundle
    /// verification ([`bundle_is_app`]). The plugin's presence stays the
    /// sender's bind fact, not the ask's: the ask names no plugin — the
    /// OS center it reads and prompts through is this bundle's own. The
    /// refusal carries the route's own word for the log only; the bridge
    /// answers the typed `unsupported` state, never a grant.
    pub(crate) fn route_eligible<R: Runtime>(app: &AppHandle<R>) -> Result<(), &'static str> {
        // Fact 1, the development veto, exactly as bind refuses it.
        if tauri::is_dev() {
            return Err(DEVELOPMENT_BINARY);
        }
        // Fact 2, the running main bundle's identity, exactly as bind
        // verifies it.
        let configured = app.config().identifier.clone();
        if !bundle_is_app(&configured) {
            return Err(UNVERIFIED_IDENTITY);
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub use native::{bind, plugin};
/// WI-993's foreground bridge reads and re-uses these two, crate-wide.
#[cfg(target_os = "macos")]
pub(crate) use native::{read_authorization, route_eligible};
