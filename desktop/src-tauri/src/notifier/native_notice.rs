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
//! GOTCHA-646) — and the adapter keeps the one association WI-983's click
//! needs: the app-issued local id → the target the notice was issued for,
//! bounded (the oldest association out first), consumed ON USE (a duplicate
//! `ActionInvoked` for one notice cannot navigate twice), gone at withdrawal
//! (WI-987). The click's own words are never trusted: the handler reads the
//! plugin's typed action event only for the id (`tap` only) and looks it up
//! here — an unknown, spent or revoked identity answers with a log line and
//! no activation. A hit is one validated activation: the target alone rides
//! to [`super::notice_actions`] — the reveal-first commit and the frozen
//! `navigate` event, only for an unlocked shell.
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
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Arc, Mutex};

    use tauri::{AppHandle, Manager, Runtime};
    use tauri_plugin_notification::{Notification, NotificationExt as _};

    use super::super::notice_actions::NoticeActivationSink;
    use crate::notifier::runtime::{NoticeOutcome, NoticeTransport};
    use crate::notifier::words::ApprovalNotice;

    /// How many issued identities the association holds at most: an old,
    /// unclicked notice's association is stale by definition, and the
    /// bound is what keeps a long session's table honest. One bound, one
    /// eviction rule: the oldest still-tracked identity out first.
    const MAX_TRACKED: usize = 32;

    /// The app-issued identity's one association: the local ids this
    /// adapter issued at show time, each mapped to the one target the
    /// notice was issued for. Insert-only at show, consumed ON USE at the
    /// click (a duplicate signal for one notice cannot navigate twice),
    /// the oldest out first at the bound. Never derived from the notice's
    /// own words: the target is the dispatcher's carried fact, keyed by
    /// the id the adapter itself minted.
    #[derive(Default)]
    pub(crate) struct Tracked {
        order: VecDeque<i32>,
        by_id: HashMap<i32, String>,
    }

    impl Tracked {
        /// One issued identity in. A duplicate id cannot overwrite an
        /// earlier association (each issued id maps exactly once — the
        /// first mapping stands, a second show with a spent id is a bug
        /// this refuses to paper over). At the bound the oldest
        /// still-tracked identity goes out first.
        pub(crate) fn track(&mut self, id: i32, target: &str) {
            if self.by_id.contains_key(&id) {
                return;
            }
            while self.by_id.len() >= MAX_TRACKED {
                let Some(evicted) = self.pop_oldest() else {
                    break;
                };
                self.by_id.remove(&evicted);
            }
            self.order.push_back(id);
            self.by_id.insert(id, target.to_owned());
        }

        /// The oldest id in line, keeping the line honest: ids already
        /// consumed are skipped and dropped from it.
        fn pop_oldest(&mut self) -> Option<i32> {
            while let Some(id) = self.order.pop_front() {
                if self.by_id.contains_key(&id) {
                    return Some(id);
                }
            }
            None
        }

        /// Consume ON USE: the one target the id was issued for, and from
        /// here on nothing — a duplicate or replayed signal for the same
        /// id finds no association and cannot navigate.
        pub(crate) fn consume(&mut self, id: i32) -> Option<String> {
            let target = self.by_id.remove(&id)?;
            self.order.retain(|&seen| seen != id);
            Some(target)
        }

        /// How many identities the association holds now.
        #[cfg(test)]
        pub(crate) fn len(&self) -> usize {
            self.by_id.len()
        }
    }

    /// The bound adapter: the app handle, the id counter and the
    /// association. `R` is generic exactly so the owned-bus proof can bind
    /// it on a MockRuntime while the app binds `Wry` (GOTCHA-643). The
    /// adapter keeps NO delivered-id history of its own beyond this
    /// association: the shows are the plugin tracker's (an
    /// `on_action`-before-show show is a tracked show), and this module
    /// makes no withdrawal claims — closing is WI-987's slice; nothing
    /// here closes, retires OS notices or remembers what the OS still
    /// shows.
    pub struct NativeNotices<R: Runtime> {
        app: AppHandle<R>,
        next_id: Arc<AtomicI32>,
        tracked: Arc<Mutex<Tracked>>,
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
        /// trackable — and names the one activation sink a validated
        /// click goes to. Without the plugin, or when action handling
        /// cannot be registered, the fixed refusal word answers and
        /// NOTHING is ever shown — the unavailable capability, never a
        /// guess.
        pub fn bind(
            app: &AppHandle<R>,
            activation: NoticeActivationSink,
        ) -> Result<Self, super::BindRefusal> {
            if app.try_state::<Notification<R>>().is_none() {
                return Err(super::BIND_REFUSED);
            }
            let tracked = Arc::new(Mutex::new(Tracked::default()));
            let click_target = Arc::clone(&tracked);
            let click_activation = Arc::clone(&activation);
            app.notification()
                .on_action(move |action| {
                    // Only the notification body's click navigates (the
                    // server reports it as the `default` action, which the
                    // plugin names `tap`); any other action word is a log
                    // line and nothing else. And only the ID is trusted:
                    // it must be one this adapter issued and still holds —
                    // consumed ON USE, so a duplicate or replayed signal
                    // for the same notice, and any identity it never
                    // minted, answers with a log line and no activation.
                    // The OS notice's own words are never read.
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
                .map_err(|_| super::REGISTER_REFUSED)?;
            Ok(Self {
                app: app.clone(),
                next_id: Arc::new(AtomicI32::new(1)),
                tracked,
            })
        }

        /// The runtime's notice transport: one carried notice in, one typed
        /// outcome out. The id is the app's own local identifier — minted
        /// here, fresh per queued show, and the moment it is queued the
        /// association records it for the click (a refused show spends no
        /// id on an association: only a `Queued` outcome tracks).
        /// `show()` only queues; the recorded arrival on the bus is the
        /// delivery proof (WI-888), and the owned-bus gate proves it.
        pub fn transport(&self) -> NoticeTransport {
            let app = self.app.clone();
            let next_id = Arc::clone(&self.next_id);
            let tracked = Arc::clone(&self.tracked);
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
    }

    #[cfg(test)]
    mod tests {
        use super::Tracked;

        /// The association is bounded: past the cap the oldest goes, and
        /// an evicted identity's click finds nothing.
        #[test]
        fn the_association_is_bounded_and_evicts_the_oldest() {
            let mut held = Tracked::default();
            for n in 0..32 {
                held.track(n, &format!("target-{n}"));
            }
            assert_eq!(held.len(), 32);
            held.track(32, "target-32");
            assert_eq!(held.len(), 32, "one came out for one went in");
            assert!(held.consume(0).is_none(), "the oldest identity is gone");
            assert_eq!(held.consume(32).as_deref(), Some("target-32"));
        }

        /// Consume on use: the first click navigates, a duplicate finds
        /// nothing, and the freed slot lets the next identity in.
        #[test]
        fn an_identity_is_consumed_once() {
            let mut held = Tracked::default();
            held.track(7, "prod");
            assert_eq!(held.consume(7).as_deref(), Some("prod"));
            assert_eq!(held.consume(7), None, "the duplicate cannot navigate");
            held.track(8, "stage");
            assert_eq!(held.len(), 1);
            assert_eq!(held.consume(8).as_deref(), Some("stage"));
        }

        /// A duplicate show for a spent id cannot overwrite the first
        /// mapping: the first association stands and consumes once.
        #[test]
        fn a_duplicate_show_cannot_remap_a_spent_id() {
            let mut held = Tracked::default();
            held.track(7, "prod");
            held.track(7, "stage");
            assert_eq!(held.len(), 1, "no second association");
            assert_eq!(held.consume(7).as_deref(), Some("prod"));
            assert_eq!(held.consume(7), None);
        }

        /// The eviction line skips ids already consumed, so a consumed id
        /// never masks an older tracked one.
        #[test]
        fn the_eviction_skips_consumed_ids() {
            let mut held = Tracked::default();
            for n in 0..31 {
                held.track(n, &format!("target-{n}"));
            }
            assert!(held.consume(0).is_some(), "the first is consumed");
            held.track(31, "target-31");
            assert_eq!(held.len(), 31, "no eviction yet: the cap is not reached");
            held.track(32, "target-32");
            assert_eq!(held.len(), 32);
            assert_eq!(
                held.consume(1).as_deref(),
                Some("target-1"),
                "1 was the oldest tracked"
            );
            assert!(held.consume(0).is_none());
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::NativeNotices;
