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
//! Inbox or a clock: every gate is the dispatcher's (`runtime_notice.rs`),
//! and the withdrawal is DRIVEN in — the shell's lock hook hands the fact to
//! `notice_withdraw`'s gate, whose once-per-episode forward reaches this
//! adapter's [`NativeNotices::withdrawal`] act (WI-987). At the lock the
//! click routes die synchronously, on the hook's own thread, and — under
//! the SAME guard — the cutoff ledger cuts EVERY id issued since the last
//! lock into its pending intervals (supervisor cutoff cf10b32d): checked
//! monotonic ids make issuance two integers, so a tapped, click-evicted
//! or beyond-32 notice is covered all the same. Ids are reserved BEFORE
//! their show and never reinserted after the return, so a lock inside a
//! show's async window kills the route and covers the id both. The close
//! itself — `remove_active` over bounded batches of the cut ids — is
//! drained by ONE single-flight runner outside every guard; a show issued
//! after a cut mints a fresh id beyond it (a FILES store's cycle stays
//! admitted), and a later lock episode coalesces into the live runner
//! instead of spawning another. Nothing here reads settings, the lock,
//! the Inbox or a clock: every gate is the dispatcher's
//! (`runtime_notice.rs`), and the withdrawal is DRIVEN in.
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
    use super::super::notice_cutoff::{CutoffLedger, BATCH};
    use crate::notifier::runtime::{NoticeOutcome, NoticeTransport};
    use crate::notifier::words::ApprovalNotice;

    /// How many click routes the table holds at most: an old, unclicked
    /// notice's route is stale by definition, and the bound is what keeps
    /// a long session's table honest. One bound, one eviction rule: the
    /// oldest still-held route out first. The bound is the CLICK TABLE's
    /// only — the cutoff ledger covers EVERY issued id, not the last 32.
    const MAX_TRACKED: usize = 32;

    /// The adapter's one guarded table (WI-987): the bounded click routes
    /// and, under the SAME lock, the cutoff ledger. The routes are the
    /// app-issued identity's association — the local id mapped to the one
    /// target the notice was issued for, consumed ON USE at the click,
    /// never derived from the notice's own words. Reserving a route
    /// happens BEFORE its show and a route is never reinserted after the
    /// show returns, so a lock inside the show's async window kills the
    /// route for good; the ledger's intervals make the lock's cut cover
    /// every issued id regardless of the bound above.
    #[derive(Default)]
    pub(crate) struct Tracked {
        order: VecDeque<i32>,
        by_id: HashMap<i32, String>,
        cutoff: CutoffLedger,
    }

    impl Tracked {
        /// Reserve a checked monotonic id BEFORE its show: the click
        /// route stands from this moment (so a lock mid-window cuts it)
        /// and the cutoff ledger hears the issuance (so the lock's cut
        /// covers the id whatever the show's own timing turns out to
        /// be). The check is real: an id at or below the issuance
        /// high-water, or one already held, is refused — the counter is
        /// monotonic, so this answers only on a bug, never papered over.
        /// Answers whether the reservation stood.
        pub(crate) fn reserve(&mut self, id: i32, target: &str) -> bool {
            if id <= self.cutoff.last_issued() || self.by_id.contains_key(&id) {
                return false;
            }
            while self.by_id.len() >= MAX_TRACKED {
                let Some(evicted) = self.pop_oldest() else {
                    break;
                };
                self.by_id.remove(&evicted);
            }
            self.order.push_back(id);
            self.by_id.insert(id, target.to_owned());
            self.cutoff.issued(id);
            true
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

        /// Retire a reserved id whose show was REFUSED: the route dies
        /// (nothing was ever shown, so nothing may navigate from it). The
        /// id stays in the ledger — a retired id is a hole in its
        /// interval, and the plugin no-ops a close for what it never
        /// tracked.
        pub(crate) fn retire(&mut self, id: i32) {
            self.by_id.remove(&id);
            self.order.retain(|&seen| seen != id);
        }

        /// The lock instant, synchronous, ALL of it under this one guard:
        /// every click route dies here — a click for any issued identity,
        /// late, replayed or duplicate, finds nothing from this very
        /// moment, on the lock hook's own thread — and the cutoff ledger
        /// cuts every id issued since the last lock into its pending
        /// work. A show queued BEFORE the lock whose delivery lands after
        /// it is covered (its id was reserved before the show); a show
        /// issued after mints a fresh id beyond the cut. Answers whether
        /// a runner job must start.
        pub(crate) fn cut(&mut self) -> bool {
            self.by_id.clear();
            self.order.clear();
            self.cutoff.cut()
        }

        /// The runner's next bounded batch of issued ids.
        pub(crate) fn take_batch(&mut self, batch: usize) -> Option<Vec<i32>> {
            self.cutoff.take_batch(batch)
        }

        /// The runner's exit check: only a genuinely drained ledger ends a
        /// runner.
        pub(crate) fn runner_idle(&mut self) -> bool {
            self.cutoff.runner_idle()
        }

        /// How many click routes the table holds now.
        #[cfg(test)]
        pub(crate) fn len(&self) -> usize {
            self.by_id.len()
        }
    }

    /// The bound adapter: the app handle, the id counter and the guarded
    /// table (click routes + cutoff ledger). `R` is generic exactly so
    /// the owned-bus proof can bind it on a MockRuntime while the app
    /// binds `Wry` (GOTCHA-643). The adapter keeps NO delivered-id history
    /// of its own beyond this table: the shows are the plugin
    /// tracker's (an `on_action`-before-show show is a tracked show).
    /// WI-987's withdrawal acts on exactly this table — the routes
    /// die at the lock instant, the cut ids close outside every lock via
    /// the one single-flight runner — as the shell's lock fact drives
    /// it; the click table bounded at 32, the cut unbounded, and never a
    /// claim about what the OS still shows.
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
        /// here, fresh per queued show — and it is RESERVED BEFORE the
        /// show, never reinserted after the return: under the one guard
        /// the click route stands and the cutoff ledger hears the
        /// issuance, so a lock inside the show's async window kills the
        /// route and covers the id all the same. A refused show retires
        /// its reservation (the route dies; the id is a hole in the
        /// ledger the plugin no-ops). `show()` only queues; the recorded
        /// arrival on the bus is the delivery proof (WI-888), and the
        /// owned-bus gate proves it.
        pub fn transport(&self) -> NoticeTransport {
            let app = self.app.clone();
            let next_id = Arc::clone(&self.next_id);
            let tracked = Arc::clone(&self.tracked);
            Arc::new(move |notice: &ApprovalNotice| {
                let id = next_id.fetch_add(1, Ordering::SeqCst);
                let reserved = {
                    let mut held = tracked.lock().unwrap_or_else(|e| e.into_inner());
                    held.reserve(id, &notice.target)
                };
                if !reserved {
                    return NoticeOutcome::Refused(
                        "a reserved notice id collided with the issuance high-water; \
                         nothing was shown"
                            .into(),
                    );
                }
                match app
                    .notification()
                    .builder()
                    .id(id)
                    .title(notice.title.clone())
                    .body(notice.body.clone())
                    .show()
                {
                    Ok(()) => NoticeOutcome::Queued { id },
                    Err(error) => {
                        tracked.lock().unwrap_or_else(|e| e.into_inner()).retire(id);
                        NoticeOutcome::Refused(error.to_string())
                    }
                }
            })
        }

        /// The shell's lock-fact sink (WI-987): the withdrawal gate's one
        /// bound act, over the production drive — the ONE single-flight
        /// runner job rides one short named thread that drains every
        /// pending interval in bounded batches and dies; a cut while a
        /// runner is live coalesces into its pending work and spawns
        /// nothing, so no episode threads build up. A spawn failure is
        /// the honest log line: the close is lost, nothing is claimed.
        pub fn withdrawal(&self) -> super::super::notice_withdraw::NoticeWithdrawal {
            self.withdrawal_with(Arc::new(|job| {
                if let Err(error) = std::thread::Builder::new()
                    .name("notice-cutoff".into())
                    .spawn(move || job.run())
                {
                    tracing::warn!(
                        %error,
                        "the approval-notice cutoff runner did not start; nothing was \
                         claimed"
                    );
                }
            }))
        }

        /// The same sink over an INJECTED drive — the owned fixtures'
        /// seam, the shape `notice_actions`' dispatcher injection uses:
        /// production passes the spawner above; the owned-bus gate holds
        /// every runner job (so the close's timing against later shows
        /// and later lock episodes is decided, not raced) and counts the
        /// spawns (so single-flight coalescing is proven, not assumed).
        /// The sink below owns the lock instant; the drive owns the
        /// where-and-when of the whole drain.
        pub fn withdrawal_with(
            &self,
            drive: CutoffDrive,
        ) -> super::super::notice_withdraw::NoticeWithdrawal {
            let app = self.app.clone();
            let tracked = Arc::clone(&self.tracked);
            Arc::new(move || {
                // The lock instant, on the lock hook's own thread, ALL of
                // it under this adapter's one guard — NO plugin I/O here:
                // every click route dies synchronously, now, and the
                // cutoff ledger cuts every id issued since the last lock
                // into its pending work. A show issued after this moment
                // mints a fresh id beyond the cut and can never enter it,
                // whatever the runner's own timing turns out to be.
                let need = {
                    let mut held = tracked.lock().unwrap_or_else(|e| e.into_inner());
                    held.cut()
                };
                if !need {
                    tracing::debug!(
                        "the lock found no issued approval notice to cut, or a runner \
                         already carries the work"
                    );
                    return;
                }
                let (tracked, close) = (Arc::clone(&tracked), close_batch(app.clone()));
                drive(CutoffJob(Box::new(move || {
                    cutoff_drain_loop(tracked, close)
                })));
            })
        }

        /// The in-crate fixtures' read of the guarded table, for the
        /// reserve/consume/cut assertions.
        #[cfg(test)]
        pub(crate) fn tracked_for_test(&self) -> std::sync::MutexGuard<'_, Tracked> {
            self.tracked.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    /// One prepared runner job: the drain loop over the guarded ledger,
    /// taking bounded batches and closing each OUTSIDE every guard, until
    /// the ledger is genuinely drained. One live at a time — a cut that
    /// lands while a job runs (or is held) coalesces into its pending
    /// work.
    pub struct CutoffJob(Box<dyn FnOnce() + Send + 'static>);

    impl CutoffJob {
        /// Run the whole drain. Never on the lock hook's thread in a live
        /// app — the sink is invoked under the lock machine's lock; the
        /// drive owns the thread.
        pub fn run(self) {
            (self.0)()
        }
    }

    /// The outside-locks drive of one runner job (WI-987): production
    /// spawns a short thread, the owned fixtures hold, count or run jobs
    /// in place. It must not run the job on the caller's thread in a live
    /// app — the sink is invoked from the lock hook, under the lock
    /// machine's lock.
    pub type CutoffDrive = Arc<dyn Fn(CutoffJob) + Send + Sync>;

    /// One bounded batch's plugin call: the ids to the plugin's tracked
    /// remove, outside every guard. The queued `Ok` proves nothing
    /// (GOTCHA-646); the proof of actual `CloseNotification`s is the
    /// owned-private-bus gate. The honest bound, said here and in the
    /// module docs: a show queued but not yet REGISTERED by the external
    /// plugin when its batch closes can still miss its close — the plugin
    /// has no entry to close, the notice may still reach the OS
    /// afterwards, and nothing here claims the OS's history erased.
    type CloseBatch = Arc<dyn Fn(Vec<i32>) + Send + Sync>;

    fn close_batch<R: Runtime>(app: AppHandle<R>) -> CloseBatch {
        Arc::new(move |ids| {
            let count = ids.len();
            match app.notification().remove_active(ids) {
                Ok(()) => tracing::info!(
                    count,
                    "the lock's cutoff closed a batch of issued approval-notice ids: \
                     the queued return is no proof, and a show not yet registered by \
                     the plugin when its batch closed was not covered and is not \
                     claimed erased"
                ),
                Err(error) => tracing::warn!(
                    count,
                    %error,
                    "the lock's cutoff of issued approval notices was refused"
                ),
            }
        })
    }

    /// The single-flight drain loop: bounded batches out of the guarded
    /// ledger, each closed outside every guard, until the ledger is
    /// genuinely drained — work that landed since the last take keeps the
    /// runner alive, so a coalesced episode's ids are never lost.
    fn cutoff_drain_loop(tracked: Arc<Mutex<Tracked>>, close: CloseBatch) {
        loop {
            let batch = {
                let mut held = tracked.lock().unwrap_or_else(|e| e.into_inner());
                held.take_batch(BATCH)
            };
            match batch {
                Some(ids) => close(ids),
                None => {
                    let idle = {
                        let mut held = tracked.lock().unwrap_or_else(|e| e.into_inner());
                        held.runner_idle()
                    };
                    if idle {
                        return;
                    }
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::{Arc, Mutex};

        use super::Tracked;

        /// The click table is bounded at 32: past the cap the oldest route
        /// goes, and an evicted identity's click finds nothing. The bound
        /// is the CLICK TABLE's only — the cutoff ledger covers every
        /// issued id.
        #[test]
        fn the_click_table_is_bounded_and_evicts_the_oldest() {
            let mut held = Tracked::default();
            for n in 1..=32 {
                assert!(
                    held.reserve(n, &format!("target-{n}")),
                    "the fresh id reserves"
                );
            }
            assert_eq!(held.len(), 32);
            assert!(!held.reserve(32, "again"), "a held id is refused");
            assert!(held.reserve(33, "target-33"), "the fresh id reserves");
            assert_eq!(held.len(), 32, "one came out for one went in");
            assert!(held.consume(1).is_none(), "the oldest route is gone");
            assert_eq!(held.consume(33).as_deref(), Some("target-33"));
        }

        /// Reserve BEFORE show: the route stands at once and the ledger
        /// hears the issuance; a checked reservation refuses an id at or
        /// below the issuance high-water (a monotonic-counter bug alarm).
        /// Retire on error kills the route; the id stays a ledger hole.
        #[test]
        fn a_reservation_precedes_the_show_and_a_refused_show_retires() {
            let mut held = Tracked::default();
            assert!(held.reserve(1, "prod"));
            assert!(!held.reserve(1, "stage"), "the held id refuses");
            assert!(!held.reserve(0, "x"), "below the high-water refuses");
            assert_eq!(held.consume(1).as_deref(), Some("prod"));
            held.retire(1);
            assert!(held.consume(1).is_none(), "the retired route is dead");
            assert!(held.reserve(2, "prod"), "the fresh id reserves");
            assert!(held.cut(), "the lock cuts ids 1 and 2");
            assert_eq!(held.take_batch(64), Some(vec![1, 2]));
        }

        /// The lock instant, synchronous under one guard: every click
        /// route dies at once and the cut covers every issued id — a
        /// notice issued after the lock mints a fresh id beyond the cut;
        /// while the runner is live a later episode coalesces, and only a
        /// cut after the runner's idle exit starts a new one.
        #[test]
        fn a_cut_kills_every_route_and_spans_every_issued_id() {
            let mut held = Tracked::default();
            held.reserve(1, "prod");
            held.reserve(2, "stage");
            assert!(held.cut());
            assert_eq!(held.len(), 0, "the routes died with the cut");
            assert!(held.consume(1).is_none());
            assert!(held.consume(2).is_none());
            assert_eq!(held.take_batch(64), Some(vec![1, 2]));
            assert!(held.runner_idle());
            assert!(!held.cut(), "nothing issued since: no new work");

            // The runner ended: the next episode's cut starts a new one.
            held.reserve(3, "prod");
            assert!(held.cut(), "the next episode cuts its own id");
            assert_eq!(held.take_batch(64), Some(vec![3]));
            assert!(held.runner_idle());

            // A cut while a runner is LIVE coalesces into its pending work.
            held.reserve(4, "prod");
            assert!(held.cut());
            held.reserve(5, "prod");
            assert!(
                !held.cut(),
                "the live runner coalesces the next episode's id"
            );
            assert_eq!(held.take_batch(64), Some(vec![4]));
            assert_eq!(held.take_batch(64), Some(vec![5]));
            assert!(held.runner_idle());
        }

        /// The drain loop's arithmetic over the real guard: more than 32
        /// issued ids cut into batches that cover them exactly, bounded
        /// asks, one live runner at a time.
        #[test]
        fn batches_drain_more_than_32_issued_ids_exactly() {
            let mut held = Tracked::default();
            for n in 1..=40 {
                assert!(held.reserve(n, "prod"));
            }
            assert!(held.cut());
            let mut seen = Vec::new();
            while let Some(batch) = held.take_batch(64) {
                seen.extend(batch);
            }
            assert_eq!(seen, (1..=40).collect::<Vec<_>>(), ">32 ids, exact");
            assert!(held.runner_idle());
        }

        /// The sink over an injected drive (the owned fixtures' held
        /// shape): the lock instant invalidates the routes SYNCHRONOUSLY —
        /// the drive is called with the runner job still unrun, and a
        /// click already finds nothing — a second lock episode COALESCES
        /// (one drive call, no second spawn), and running the held job
        /// once drains both episodes' ids. An empty ledger starts no
        /// runner at all.
        #[test]
        fn the_sink_invalidates_routes_now_coalesces_episodes_and_drains_on_release() {
            let app = tauri::test::mock_builder()
                .plugin(super::NativeNotices::plugin())
                .build(tauri::generate_context!(test = true))
                .expect("the mock app with the real plugin builds");
            let adapter = super::NativeNotices::bind(app.handle(), Arc::new(|_| {}))
                .expect("the adapter binds on the plugin-owning app");

            // Nothing issued: the lock starts no runner.
            let held_jobs: Arc<Mutex<Vec<super::CutoffJob>>> = Arc::new(Mutex::new(Vec::new()));
            let drives = Arc::new(Mutex::new(0usize));
            let sink = {
                let held_jobs = Arc::clone(&held_jobs);
                let drives = Arc::clone(&drives);
                adapter.withdrawal_with(Arc::new(move |job| {
                    *drives.lock().expect("the drive count") += 1;
                    held_jobs.lock().expect("the held jobs").push(job);
                }))
            };
            sink();
            assert_eq!(
                *drives.lock().unwrap(),
                0,
                "an empty ledger starts no runner"
            );

            // Two pre-lock shows, the first tapped; then TWO lock episodes
            // while the runner job is held: the routes die at the first
            // lock, both episodes' ids coalesce into the ONE held job, and
            // a click answers nothing before any close ran.
            {
                let mut tracked = adapter.tracked_for_test();
                assert!(tracked.reserve(1, "prod"));
                assert!(tracked.reserve(2, "stage"));
                assert_eq!(tracked.consume(1).as_deref(), Some("prod"), "the tap");
            }
            sink();
            assert_eq!(*drives.lock().unwrap(), 1, "one runner job");
            {
                let mut tracked = adapter.tracked_for_test();
                assert!(tracked.consume(2).is_none(), "the route died at the lock");
                tracked.reserve(3, "prod");
            }
            sink();
            assert_eq!(
                *drives.lock().unwrap(),
                1,
                "the second episode coalesced into the live runner"
            );

            // The release: one drain covers both episodes' ids (1 and 2
            // from the first, 3 from the second), outside every guard.
            let job = held_jobs
                .lock()
                .expect("the held jobs")
                .pop()
                .expect("the one held job");
            job.run();
            {
                let mut tracked = adapter.tracked_for_test();
                assert!(tracked.runner_idle(), "the ledger drained");
                assert!(!tracked.cut(), "nothing left to cut");
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{CutoffDrive, CutoffJob, NativeNotices};
