// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Windows approval-notice route (WI-988): the Windows sibling of
//! `native_notice` — beside it, not merged into it, so WI-987's Linux
//! slice stays untouched. The same pinned app-owned notification plugin
//! (2.7.*) and the same generic post-commit dispatch (`runtime_notice`'s
//! hook: the publication's acceptance, the quit, a protected pause, the
//! fresh `osNotify` preference, per-target admission) deliver the SAME
//! carried B100 words as Linux; only the platform facts differ, and they
//! stay three separate facts:
//!
//! 1. **The path veto.** The plugin names the toast's
//!    `System.AppUserModel.ID` (the identifier here,
//!    `dev.apprafter.desktop`) only for a binary NOT under
//!    `target\debug`/`target\release` (its own desktop.rs guard). The
//!    bind mirrors that rule ([`identity::in_build_dir`]) and refuses
//!    before anything is read: no configured id is ever named from a
//!    development binary.
//! 2. **The installed identity of THIS exe — verified, separately.** A
//!    path outside the build directories only means the plugin WILL name
//!    the configured id; it does not mean this binary is the app that id
//!    is registered for (a copied portable binary passes the same rule),
//!    and creating a notifier for ANY supplied id proves nothing about
//!    identity. So the bind verifies the real registration for an
//!    unpackaged app: it checks AppRafter's own shortcuts in the user and
//!    common Start Menu. The shortcut must name THIS configured id and
//!    target this executable
//!    ([`identity::identity_of`], compared by [`identity::paths_match`]
//!    over canonicalized paths). No such shortcut — or a scan that could
//!    not complete within its read bound, or a COM apartment that would
//!    not serve it — is [`Identity::Unverified`]: the exact word says the
//!    identity could not be verified and the configured id stays
//!    unclaimed. Said exactly, never treated as a grant and never as a
//!    denial.
//! 3. **The supplied id's status — read fresh, for every send.** For a
//!    verified identity, ONE injected reader — the real
//!    `ToastNotificationManager::CreateToastNotifierWithId` +
//!    `ToastNotifier.Setting()` property for the configured id,
//!    non-prompting, no poll — is consulted on each admitted dispatch,
//!    so denial, enablement and revocation are honored at
//!    send time, not at bind time. `Enabled` maps to
//!    [`Capability::Available`]; a typed denial (application, user, group
//!    policy, manifest) to Denied; a failed read to Indeterminate — and
//!    a denied or revoked moment answers `NoticeOutcome::Unavailable`
//!    without ever invoking the raw queue. The plugin's desktop
//!    `permission_state()` (a constant `Granted` on every desktop OS) is
//!    never consulted.
//!
//! A missing plugin or unverified identity prevents binding; the OS's
//! current setting gates individual sends. **Queued is never
//! displayed**: the plugin dispatches the toast on a background task,
//! Windows reports a click only while the toast is on screen (never once
//! it moved to the Action Center), and what a real Windows desktop then
//! SHOWS is unverified without an owner-side run — no claim is made
//! here, and no honest build limitation is lifted on the strength of
//! this code alone.
//!
//! Order is the same contract as Linux: action handling registers BEFORE
//! any show, so every shown notice is tracked and its id stays mappable —
//! the click is trusted only for the id ([`tracked`], consume-on-use,
//! `tap` only), which rides the SAME activation sink as Linux's click
//! (`notice_actions`: reveal first, then the frozen `navigate` only for
//! an unlocked shell). No webview capability is configured: the plugin's
//! JS commands stay ungranted (`capabilities/main.json5`), and this
//! module is Rust-side only. The pure halves — the decision table
//! ([`capability`]), the identity facts ([`identity`]) and the
//! association ([`tracked`]) — compile and are tested on every OS; the
//! concrete Windows readers live in the `#[cfg(windows)]` `native`
//! module below, compiled nowhere else and exercised by no host OS, no
//! shell tool and no network.
//!
//! WI-998 adds one more consumer of the same decision, beside the
//! sender: the foreground permission read (`notice_permission_read`)
//! answers from THIS route's wired capability — [`read_status`]: the
//! plugin's presence, the path veto and the installed identity of THIS
//! exe asked fresh, and only for a verified identity ONE fresh
//! `ToastNotifier.Setting()` query, mapped by the pure
//! `notice_permission::windows_setting_permission`. The read is
//! read-only: no prompt, no toast, no poll. The ask, the first-unlock
//! introduction and the preference stay the macOS route's alone, and
//! what the OS then displays is not verified anywhere here.

/// The honest bind refusal: the app does not own the plugin this start.
pub const PLUGIN_ABSENT: &str = "the app does not own the notification plugin this start";

/// The honest registration refusal: action handling could not be
/// registered, so nothing may be shown — an untracked id is never spent.
pub const ACTIONS_REFUSED: &str =
    "the notification plugin refused action handling; nothing will be shown";

/// A development binary (`target\debug`/`target\release`): the plugin
/// would not name the configured toast id from one, so the route never
/// claims it.
pub const DEVELOPMENT_BINARY: &str =
    "this is a development binary; the configured toast id is not claimed";

/// The installed identity could not be verified for this binary: no
/// Start Menu shortcut naming the configured id was found to target it
/// (or the scan could not complete). The id stays unclaimed — exactly
/// said, neither a grant nor a denial.
pub const UNVERIFIED_IDENTITY: &str =
    "the installed identity could not be verified for this binary; the configured \
     toast id stays unclaimed";

/// The OS's own answer turns the supplied id's toasts off (the exact
/// denial kind is logged at bind and at every gated send: application,
/// user, group policy or manifest).
pub const DENIED: &str = "Windows turns AppRafter's notifications off";

/// The OS's toast setting could not be read: indeterminate, never
/// granted.
pub const INDETERMINATE: &str =
    "the OS's notification setting could not be read; the capability is unknown";

/// An available capability whose sender could not be built this start.
pub const ROUTE_UNBUILT: &str = "the native route was not built this start";

pub mod capability;
pub mod identity;
pub mod tracked;

#[cfg(windows)]
mod native {
    //! The concrete Windows sender, identity verification and capability
    //! reader. Compiled ONLY for the Windows target: the plugin, the
    //! toast transport, the Start Menu shortcut scan and the
    //! `ToastNotifier.Setting()` query live here, over the pure contract
    //! the rest of this module proves on every OS.
    //!
    //! Look up AppRafter's shortcut directly in the user and common
    //! Programs folders (at most four candidates). Check its AppUserModel
    //! ID and target before binding. Windows permission is read separately
    //! on each admitted send.

    use std::path::{Component, Path, PathBuf, Prefix};
    use std::sync::{Arc, Mutex};

    use tauri::{AppHandle, Manager, Runtime};
    use tauri_plugin_notification::{Notification, NotificationExt as _};
    use windows::core::{IUnknown, Interface, GUID, PCWSTR};
    use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PropVariantToStringAlloc, PROPVARIANT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreFromParsingName, GPS_DEFAULT,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_CommonPrograms, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath,
        KNOWN_FOLDER_FLAG,
    };
    use windows::UI::Notifications::{NotificationSetting, ToastNotificationManager};

    use super::capability::{self, Denial, Setting, SettingReader};
    use super::tracked::Tracked;
    use super::{ACTIONS_REFUSED, DEVELOPMENT_BINARY, PLUGIN_ABSENT, UNVERIFIED_IDENTITY};
    use crate::notifier::notice_actions::NoticeActivationSink;
    use crate::notifier::runtime::{NoticeHook, NoticeOutcome, NoticePreference, NoticeTransport};
    use crate::notifier::words::ApprovalNotice;

    /// The ShellLink COM class (00021401-0000-0000-C000-000000000046),
    /// the documented CLSID of a `.lnk` shortcut; the windows crate
    /// carries the interfaces, this constant carries the class.
    const SHELLLINK_CLSID: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

    /// The app-owned plugin itself (`tests/plugin_guard.rs`'s shape): the
    /// Windows builder `lib.rs` registers, beside Linux's own. No webview
    /// capability is configured — the plugin's JS commands stay ungranted
    /// (`capabilities/main.json5`); this module is Rust-side only.
    pub fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
        tauri_plugin_notification::init()
    }

    /// The route's ONE identity resolution, shared by the sender's bind
    /// and WI-998's permission read: the plugin's presence this start,
    /// the path veto, and the installed identity of THIS exe — a Start
    /// Menu shortcut naming the configured id that targets this binary —
    /// decided in exactly that order, before any supplied-id status is
    /// consulted. `Ok(())` is [`super::identity::Identity::Installed`]
    /// and nothing else; `Err` carries the route's own refusal word
    /// ([`PLUGIN_ABSENT`], [`DEVELOPMENT_BINARY`], [`UNVERIFIED_IDENTITY`]).
    fn resolved_identity<R: Runtime>(app: &AppHandle<R>) -> Result<(), &'static str> {
        if app.try_state::<Notification<R>>().is_none() {
            return Err(PLUGIN_ABSENT);
        }
        // Fact 1, the path veto: a development binary names no configured
        // id, so nothing else is read for it. No path at all is the
        // strictest veto: the same refusal word, for the same reason —
        // the id cannot be claimed from an unknown binary.
        let exe = std::env::current_exe().map_err(|_| DEVELOPMENT_BINARY)?;
        if super::identity::in_build_dir(&exe) {
            return Err(DEVELOPMENT_BINARY);
        }
        // Fact 2, the installed identity of THIS exe, verified separately
        // from the path veto and from the supplied id's status. No
        // shortcut naming the configured id was found to target this
        // binary (or the scan could not complete): unverified.
        let shortcut_target = shortcut_target_for(app.config().identifier.as_str(), &exe);
        let canonical_target = shortcut_target
            .as_ref()
            .and_then(|t| dunce::canonicalize(t).ok());
        let canonical_exe = dunce::canonicalize(&exe);
        match (canonical_target, canonical_exe) {
            (Some(target), Ok(exe)) => {
                match super::identity::identity_of(false, Some(&target), &exe) {
                    super::identity::Identity::Installed => Ok(()),
                    _ => Err(UNVERIFIED_IDENTITY),
                }
            }
            _ => Err(UNVERIFIED_IDENTITY),
        }
    }

    /// Binds the Windows route: the canonical identity resolution shared
    /// with the permission read, action handling registered BEFORE any
    /// show (the module docs' order is the contract), and the honest hook
    /// built around the ONE injected reader that checks permission on
    /// each send. A later change in Windows Settings does not require
    /// rebinding the app.
    pub fn bind<R: Runtime>(
        app: &AppHandle<R>,
        activation: NoticeActivationSink,
        os_notify: NoticePreference,
    ) -> NoticeHook {
        if let Err(reason) = resolved_identity(app) {
            tracing::warn!(
                reason,
                id = app.config().identifier.as_str(),
                "the Windows notice route is unavailable"
            );
            return NoticeHook::unavailable(reason);
        }
        // Action handling BEFORE any show: every later show is tracked and
        // its id stays mappable to its target. A refusal shows nothing,
        // ever.
        let tracked = Arc::new(Mutex::new(Tracked::default()));
        let click_target = Arc::clone(&tracked);
        let click_activation = Arc::clone(&activation);
        if app
            .notification()
            .on_action(move |action| {
                // Only the toast's own click navigates (Windows reports it
                // as the `default` response, which the plugin names `tap`),
                // and ONLY while the toast is on screen — the Action Center
                // reports nothing. Only the ID is trusted: it must be one
                // this route issued and still holds — consumed ON USE, so a
                // duplicate or replayed signal for one notice, and any
                // identity this route never minted, answers with a log line
                // and no activation. The OS toast's own words are never
                // read.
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
                "the Windows notice route is unavailable"
            );
            return NoticeHook::unavailable(ACTIONS_REFUSED);
        }
        // A disabled setting can become enabled while the app is running.
        // Bind by the verified identity, then read Windows' answer on
        // each admitted send.
        let reader = setting_reader(app.config().identifier.clone());
        capability::hook_of(
            super::identity::Identity::Installed,
            Some(raw_transport(app, tracked)),
            reader,
            os_notify,
        )
    }

    /// The foreground permission read's Windows answer (WI-998): the
    /// sender's ONE canonical identity resolution
    /// ([`resolved_identity`]), asked fresh for THIS read — its refusals
    /// (plugin absent, development binary, unverified installation) are
    /// the typed `unsupported` before the id's status is touched, so an
    /// unclaimed exe makes no grant claim and no denial claim. Only a
    /// verified identity reaches the ONE non-prompting
    /// `ToastNotifier.Setting()` query for the configured id — no
    /// prompt, no toast, no poll, no registry; the plugin's constant
    /// permission APIs are never consulted. The mapping is the pure
    /// [`crate::notice_permission::windows_setting_permission`],
    /// compiled and tested on every OS; this target-only half feeds it,
    /// and this function creates no notification of any kind.
    pub fn read_status<R: Runtime>(app: &AppHandle<R>) -> apprafter_desktop_ipc::NoticePermission {
        use apprafter_desktop_ipc::NoticePermission;
        // The sender's own decision, asked fresh: every refusal is the
        // typed unsupported, decided before Windows is asked anything
        // about the id.
        if let Err(reason) = resolved_identity(app) {
            tracing::debug!(
                reason,
                id = app.config().identifier.as_str(),
                "the Windows notification setting is unavailable here"
            );
            return NoticePermission::Unsupported;
        }
        // And only here: the supplied id's status, ONE fresh
        // non-prompting query, mapped by the pure table.
        crate::notice_permission::windows_setting_permission(read_setting(
            app.config().identifier.as_str(),
        ))
    }

    /// The single injected reader: the fresh, non-prompting
    /// `ToastNotifier.Setting()` for the configured id — one query per
    /// call, no prompt, no poll.
    fn setting_reader(identifier: String) -> SettingReader {
        Arc::new(move || read_setting(&identifier))
    }

    /// The runtime's RAW notice transport: one carried notice in, one
    /// typed outcome out — the queue itself, exactly the shape Linux's
    /// transport has. The id is the app's own local identifier, minted
    /// here, fresh per queued show; the moment it is queued the
    /// association records it for the click (a refused show spends no id
    /// on an association: only a `Queued` outcome tracks). `show()` only
    /// QUEUES: the plugin dispatches the toast on a background task, and
    /// what Windows then displays is the OS's act, unverified here —
    /// never claimed as delivered. The FRESH gate around this queue is
    /// [`capability::gated_transport`].
    fn raw_transport<R: Runtime>(
        app: &AppHandle<R>,
        tracked: Arc<Mutex<Tracked>>,
    ) -> NoticeTransport {
        let app = app.clone();
        let next_id = Arc::new(std::sync::atomic::AtomicI32::new(1));
        Arc::new(move |notice: &ApprovalNotice| {
            let id = next_id.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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

    /// The real `ToastNotifier.Setting()` for the configured id: the
    /// notifier Windows keeps for THIS application id, and its live
    /// per-app toast answer. One non-prompting query, no poll. A failed
    /// factory call or property read — and an answer this build does not
    /// know — is [`Setting::Failed`]: indeterminate, never granted. This
    /// query is the SUPPLIED id's status; it is never identity proof.
    fn read_setting(identifier: &str) -> Setting {
        let query = || -> Result<Setting, windows::core::Error> {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(
                &windows::core::HSTRING::from(identifier),
            )?;
            let setting = notifier.Setting()?;
            Ok(match setting {
                NotificationSetting::Enabled => Setting::Enabled,
                NotificationSetting::DisabledForApplication => {
                    Setting::Disabled(Denial::ForApplication)
                }
                NotificationSetting::DisabledForUser => Setting::Disabled(Denial::ForUser),
                NotificationSetting::DisabledByGroupPolicy => {
                    Setting::Disabled(Denial::ByGroupPolicy)
                }
                NotificationSetting::DisabledByManifest => Setting::Disabled(Denial::ByManifest),
                // A kind this build does not know: the OS answered
                // something, and none of it is a grant.
                _ => Setting::Failed,
            })
        };
        query().unwrap_or(Setting::Failed)
    }

    /// Look only at AppRafter's shortcuts. Renamed shortcuts or redirected
    /// network locations leave identity unverified; never scan other apps.
    fn shortcut_target_for(identifier: &str, exe: &Path) -> Option<PathBuf> {
        let _apartment = ensure_shell_apartment()?;
        let expected = exe.canonicalize().ok()?;
        for folder in [FOLDERID_Programs, FOLDERID_CommonPrograms] {
            let Some(dir) = known_folder(&folder).filter(|p| local_disk(p)) else {
                continue;
            };
            for relative in ["AppRafter.lnk", "AppRafter/AppRafter.lnk"] {
                let link = dir.join(relative);
                if !link.is_file() {
                    continue;
                }
                if let Ok(Some(target)) = shortcut_target_if_named(&link, identifier) {
                    if local_disk(&target) && target.canonicalize().ok().as_ref() == Some(&expected)
                    {
                        return Some(target);
                    }
                }
            }
        }
        None
    }

    fn local_disk(path: &Path) -> bool {
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }

    /// The shell COM apartment, once per start: a fresh `STA` init
    /// answers `S_OK`, the app's own window usually having brought the
    /// apartment up answers `S_FALSE`, and a changed mode fails the scan
    /// honestly. Balance our own successful call on this thread for both
    /// S_OK and S_FALSE, leaving any earlier initialization in effect.
    struct ShellApartment;
    impl Drop for ShellApartment {
        fn drop(&mut self) {
            // SAFETY: only constructed by ensure_shell_apartment and kept on its caller's stack.
            unsafe { CoUninitialize() };
        }
    }

    fn ensure_shell_apartment() -> Option<ShellApartment> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE || hr.is_err() {
            tracing::warn!("the shell apartment would not serve the identity scan");
            return None;
        }
        Some(ShellApartment)
    }

    /// One Start Menu folder from the OS's own known-folder list; a
    /// folder Windows does not hand over is skipped.
    fn known_folder(folder: &GUID) -> Option<PathBuf> {
        let path = unsafe { SHGetKnownFolderPath(folder, KNOWN_FOLDER_FLAG(0), None) }.ok()?;
        let text = unsafe { path.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(path.as_ptr().cast())) };
        text.map(PathBuf::from)
    }

    /// Whether the shortcut at `path` names the configured id in its own
    /// property store; if so, its shortcut target. A shortcut that cannot
    /// be read (or carries a different id, or no id) answers
    /// `Ok(None)`; only real failures bubble as `Err`.
    fn shortcut_target_if_named(path: &Path, identifier: &str) -> Result<Option<PathBuf>, ()> {
        let wide = to_wide(&path.to_string_lossy());
        let store: IPropertyStore = unsafe {
            SHGetPropertyStoreFromParsingName(
                PCWSTR::from_raw(wide.as_ptr()),
                None::<&IBindCtx>,
                GPS_DEFAULT,
            )
        }
        .map_err(|_| ())?;
        let Ok(mut value) =
            (unsafe { store.GetValue(&PKEY_AppUserModel_ID as *const PROPERTYKEY) })
        else {
            return Ok(None);
        };
        let named = named_id(&value);
        unsafe { PropVariantClear(&mut value) }.map_err(|_| ())?;
        let Some(named) = named else {
            return Ok(None);
        };
        if !named.eq_ignore_ascii_case(identifier) {
            return Ok(None);
        }
        shortcut_target(&wide)
    }

    /// The shortcut's own `System.AppUserModel.ID`, as a string; a value
    /// that is not a string (or that cannot be read) is no match —
    /// exactly.
    fn named_id(value: &PROPVARIANT) -> Option<String> {
        let text = unsafe { PropVariantToStringAlloc(value) }.ok()?;
        let named = unsafe { text.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(text.as_ptr().cast())) };
        named
    }

    /// The shortcut's target path, through the ShellLink object the
    /// `.lnk` file loads as.
    fn shortcut_target(wide_path: &[u16]) -> Result<Option<PathBuf>, ()> {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&SHELLLINK_CLSID, None::<&IUnknown>, CLSCTX_INPROC_SERVER) }
                .map_err(|_| ())?;
        let file: IPersistFile = link.cast().map_err(|_| ())?;
        unsafe { file.Load(PCWSTR::from_raw(wide_path.as_ptr()), STGM_READ) }.map_err(|_| ())?;
        let mut buffer = [0u16; 1024];
        unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), 0) }.map_err(|_| ())?;
        let len = buffer.iter().position(|unit| *unit == 0).ok_or(())?;
        let target = String::from_utf16_lossy(&buffer[..len]);
        if target.is_empty() {
            return Ok(None);
        }
        Ok(Some(PathBuf::from(target)))
    }

    /// A NUL-terminated UTF-16 copy of `text`.
    fn to_wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(windows)]
pub use native::{bind, plugin, read_status};
