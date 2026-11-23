// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The app-owned native approval-notice adapter (WI-980): the one file
//! beside the app's own (`src/app.rs`, `src/lib.rs`, `src/single_instance.rs`,
//! `src/secret_clip.rs` — `tests/plugin_guard.rs`'s APP list) that may name
//! the real notification plugin, because it is the app's only builder of it.
//! The pinned `tauri-plugin-notification` `~2.7` path proven in WI-888..891:
//! on Linux the plugin delivers over `notify-rust`/`zbus` on the session bus
//! of the OS's choosing, and its public Rust API is runtime-generic (GOTCHA-643:
//! the Linux path never touches GTK/tao and works on MockRuntime), so the
//! owned-private-bus proof (`tests/notifier_native_bus.rs`) drives THIS
//! adapter, the REAL runtime and the REAL service in an env-cleared child.
//!
//! Order is the contract: [`NativeNotices::bind`] registers action handling
//! BEFORE any show, so the plugin shows every notice tracked — the delivered
//! ids land in the plugin's own tracker (never the API's unconditional `Ok`,
//! GOTCHA-646) and stay removable and reportable for the later click slice.
//! One carried notice is one `show()` of exactly the carried words — generic
//! target/count-only B100 text, no plan name, namespace, classification or
//! diagnostic ever reaches the OS. Nothing here reads settings, the lock, the
//! Inbox or a clock: every gate is the dispatcher's (`runtime_notice.rs`).
//!
//! No webview capability is configured: the plugin's JS commands stay
//! ungranted (`capabilities/main.json5`), and this module is Rust-side only.
//! Other platforms wire no transport — the hook's explicit unavailable
//! capability answers for them; no claim is made for an OS this slice did
//! not exercise.

/// The honest bind refusal: the app does not own the plugin this start.
pub const BIND_REFUSED: &str = "the app does not own the notification plugin this start";

/// The honest registration refusal: action handling could not be
/// registered, so nothing may be shown — an untracked id is never spent.
pub const REGISTER_REFUSED: &str =
    "the notification plugin refused action handling; nothing will be shown";

/// Why [`NativeNotices::bind`] refused, as one fixed word.
pub type BindRefusal = &'static str;

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Arc;

    use tauri::{AppHandle, Manager, Runtime};
    use tauri_plugin_notification::{Notification, NotificationExt as _};

    use crate::notifier::runtime::{NoticeOutcome, NoticeTransport};
    use crate::notifier::words::ApprovalNotice;

    /// The bound adapter: the app handle and the id counter. `R` is
    /// generic exactly so the owned-bus proof can bind it on a MockRuntime
    /// while the app binds `Wry` (GOTCHA-643). The adapter keeps NO
    /// delivered-id history of its own: the ids are the plugin tracker's
    /// (an `on_action`-before-show show is a tracked show), and this
    /// module makes no withdrawal claims — nothing here closes, retires
    /// or remembers notices.
    pub struct NativeNotices<R: Runtime> {
        app: AppHandle<R>,
        next_id: Arc<AtomicI32>,
    }

    impl<R: Runtime> NativeNotices<R> {
        /// The app-owned plugin itself (`tests/plugin_guard.rs`'s shape):
        /// the ONLY constructor of it outside the app's own files, named by
        /// `lib.rs`'s builder on Linux. No webview capability is configured
        /// — the plugin's JS commands stay ungranted
        /// (`capabilities/main.json5`); this module is Rust-side only.
        pub fn plugin() -> tauri::plugin::TauriPlugin<R> {
            tauri_plugin_notification::init()
        }

        /// Binds the adapter to an app that owns the plugin: registers
        /// action handling BEFORE any show (the module docs' order is the
        /// contract), so every later show is tracked and its id stays
        /// trackable. Without the plugin, or when action handling cannot
        /// be registered, the fixed refusal word answers and NOTHING is
        /// ever shown — the unavailable capability, never a guess.
        pub fn bind(app: &AppHandle<R>) -> Result<Self, super::BindRefusal> {
            if app.try_state::<Notification<R>>().is_none() {
                return Err(super::BIND_REFUSED);
            }
            app.notification()
                .on_action(|action| {
                    // The later click slice owns navigation; this slice only
                    // proves the handler stands (the wire shows the tracked
                    // show) and logs what arrives.
                    tracing::info!(
                        action = action.action_id(),
                        "an approval notice's native action arrived"
                    );
                })
                .map_err(|_| super::REGISTER_REFUSED)?;
            Ok(Self {
                app: app.clone(),
                next_id: Arc::new(AtomicI32::new(1)),
            })
        }

        /// The runtime's notice transport: one carried notice in, one typed
        /// outcome out. The id is the plugin's local identifier — fresh per
        /// queued show. `show()` only queues; the recorded arrival on the
        /// bus is the delivery proof (WI-888), and the owned-bus gate
        /// proves it.
        pub fn transport(&self) -> NoticeTransport {
            let app = self.app.clone();
            let next_id = Arc::clone(&self.next_id);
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
                    Ok(()) => NoticeOutcome::Queued { id },
                    Err(error) => NoticeOutcome::Refused(error.to_string()),
                }
            })
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::NativeNotices;
