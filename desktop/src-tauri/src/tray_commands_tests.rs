// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-951's owned tray IPC/reply fixtures: the REAL coordinator runtime
//! and executor over a real Shell with fake authentication, an owned
//! settings store, a real installed seam in the shell's delivery handle,
//! and a scripted-effects adapter whose ONLY scripted effects are the
//! settings acknowledgement's result (optionally held until the fixture
//! releases it) and the tray-hint counter. The reply path is exercised
//! exactly as the command runs it — admission before IO, the guard-free
//! completion wait, the truthful refusals — with no desktop app, bus,
//! authentication service, host resource or network. Every wait is
//! bounded (a timeout is an observed failure, never a pass).

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Duration;

use apprafter_core::{Context, PathSource, UiError};
use apprafter_desktop_ipc::errors;
use apprafter_desktop_ipc::{Settings, TrayCapability, TrayInfo, TrayNoticeChoice};
use tauri::Listener;
use tauri::Runtime;

use crate::app::{Shell, ShellExtras, TrayInvalidationNotice};
use crate::auth::FakeAuthenticator;
use crate::env::ToolSearchPath;
use crate::native_close::NativeCloseDeps;
use crate::native_ui::{MainDispatchRefused, MainThreadJob, NativeUiRoot, RootSlot};
use crate::notifier::service::NotifierService;
use crate::ops::test_clock::ManualClock;
use crate::ops::Clock;
use crate::settings::SettingsStore;
use crate::tray::close_core::policy::persist::WriteResult;
use crate::tray::close_core::policy::runtime::{
    AskReceipt, CloseCoordinator, CloseEffects, ProofFuture,
};
use crate::tray::close_core::policy::QuitGrant;
use crate::tray::contract::Presentation;
use crate::tray::delivery::HintSink;
use crate::tray::policy::{Ownership, Permit, Policy, PreflightFact, ProofFact, SpawnPermit};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};
use crate::tray::refresh_presenter::Emblem;
use crate::tray_commands;

const T0: u64 = 1_700_000_000_000;

/// Retains a REAL exclusive notifier service in the rig shell's runtime
/// the way the establish loop does — the acquisition's honest `Ok` lease
/// over an owned root, so the adapter's retained owner exists and the
/// main job's liveness gate holds instead of quitting (the fixture never
/// carries a quit). No runtime thread ever starts.
fn establish_rig_notifier(shell: &Shell, root: &std::path::Path) {
    let app_data = root.join("notifier");
    std::fs::create_dir_all(&app_data).expect("the fixture's notifier root");
    // The writer lock refuses a parent that is not owner-only: the
    // fixture's root must be as confidential as the app's own.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&app_data, std::fs::Permissions::from_mode(0o700))
            .expect("the fixture's notifier root permissions");
    }
    let key_bytes = crate::env::config_store_identifier(root).expect("the root resolves");
    let key = crate::notifier::inbox::StoreKey::from_bytes(&key_bytes).expect("a declared key");
    let service = NotifierService::open(&app_data, key).expect("the fixture service opens");
    shell.notifier.retain_service_for_test(Arc::new(service));
}

/// One bounded real-time wait; a timeout is an observed failure.
fn within(what: &str, ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never happened"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn lock_poisoned<T>(guard: std::sync::LockResult<T>) -> T {
    guard.unwrap_or_else(PoisonError::into_inner)
}

/// A REAL permit, minted only through a real close ticket and a proved
/// fact — the policy module's own gate, never forged.
fn minted_permit() -> Permit {
    let mut policy = Policy::new();
    policy.set_ownership(Ownership::Primary);
    assert_eq!(
        policy.admit_spawn(&PreflightFact::HostReady),
        SpawnPermit::Granted
    );
    let ticket = policy
        .close_check_requested()
        .expect("an eligible close check");
    policy
        .proof(ticket, ProofFact::Proved)
        .permit
        .expect("a fresh close check's proved fact delivers the permit")
}

/// The scripted seam installed in the shell's REAL delivery: the adapter
/// fetches it through the shell's tray handle exactly as production does.
struct InstalledSeam {
    checks: Mutex<Vec<CloseCheck>>,
}

impl InstalledSeam {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            checks: Mutex::new(Vec::new()),
        })
    }

    fn queue_current_proved(&self) {
        self.checks
            .lock()
            .expect("the seam checks")
            .push(CloseCheck {
                fact: ProofFact::Proved,
                permit: Some(minted_permit()),
                origin: CheckOrigin::Current,
            });
    }
}

impl NativeSeam for InstalledSeam {
    fn set_presentation(&self, _presentation: Presentation) {}

    fn cached_capability(&self) -> TrayCapability {
        TrayCapability::Unknown { reason: None }
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        let check = self
            .checks
            .lock()
            .expect("the seam checks")
            .pop()
            .expect("the fixture queued a check answer");
        Box::pin(std::future::ready(check))
    }

    fn admits(&self, _permit: &Permit) -> bool {
        true
    }

    fn stop_request(&self) {}
}

/// One scripted settings acknowledgement: its result, and whether it
/// holds until the fixture releases it (so a fixture can cancel,
/// duplicate or stop while the write is provably in flight) — or whether
/// it PANICS, for the executor-death fixtures (a real unwind through the
/// acknowledgement, never a simulated one).
struct ScriptedAck {
    result: WriteResult,
    hold: bool,
    panic: bool,
}

impl ScriptedAck {
    /// A plain scripted result, returning at once.
    fn answering(result: WriteResult) -> Self {
        Self {
            result,
            hold: false,
            panic: false,
        }
    }

    /// A scripted result that holds until the fixture releases the write.
    fn held(result: WriteResult) -> Self {
        Self {
            result,
            hold: true,
            panic: false,
        }
    }

    /// A scripted result that holds, then panics — the executor-death
    /// injection.
    fn held_then_panics() -> Self {
        Self {
            result: WriteResult::Succeeded,
            hold: true,
            panic: true,
        }
    }
}

/// The scripted-effects adapter: forwards every fact and effect to the
/// REAL [`NativeCloseDeps`], scripts ONLY the acknowledgement's result
/// (and its optional hold), and counts the runtime's own tray hints.
struct ScriptedCloseDeps<R: Runtime> {
    inner: NativeCloseDeps<R>,
    script: Mutex<VecDeque<ScriptedAck>>,
    /// The number of acknowledgement calls: `>= 1` proves the write was
    /// admitted and started (admission precedes the IO).
    ack_calls: Arc<AtomicUsize>,
    /// The hold's release flag, with its condvar.
    released: Mutex<bool>,
    release_signal: Condvar,
    /// The runtime's OWN tray hints (Notice lifecycle changes it drove).
    tray_hints: Arc<AtomicUsize>,
}

impl<R: Runtime> ScriptedCloseDeps<R> {
    fn new(
        root: &Arc<NativeUiRoot<R>>,
        ack_calls: Arc<AtomicUsize>,
        tray_hints: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            inner: NativeCloseDeps::new(root),
            script: Mutex::new(VecDeque::new()),
            ack_calls,
            released: Mutex::new(false),
            release_signal: Condvar::new(),
            tray_hints,
        }
    }

    fn script(&self, acks: &[ScriptedAck]) {
        *lock_poisoned(self.script.lock()) = acks.iter().rev().cloned().collect();
    }

    fn release(&self) {
        let mut released = lock_poisoned(self.released.lock());
        *released = true;
        self.release_signal.notify_all();
    }
}

impl<R: Runtime> CloseEffects for ScriptedCloseDeps<R> {
    fn settings(&self) -> crate::settings::TrayCloseSettings {
        self.inner.settings()
    }

    fn owner_live(&self) -> bool {
        self.inner.owner_live()
    }

    fn shell_quitting(&self) -> bool {
        self.inner.shell_quitting()
    }

    fn recovery_pending(&self) -> bool {
        self.inner.recovery_pending()
    }

    fn fresh_close_check(&self, budget: Duration) -> Option<ProofFuture> {
        self.inner.fresh_close_check(budget)
    }

    fn dispatch_main(&self, job: MainThreadJob) -> Result<(), MainDispatchRefused> {
        self.inner.dispatch_main(job)
    }

    fn hide(&self) -> Result<(), String> {
        self.inner.hide()
    }

    fn request_recovery(&self) {
        self.inner.request_recovery()
    }

    fn arm_recovery_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.inner.arm_recovery_wake(wake)
    }

    fn acknowledge_notice(&self) -> WriteResult {
        self.ack_calls.fetch_add(1, SeqCst);
        let scripted = lock_poisoned(self.script.lock())
            .pop_front()
            .expect("the fixture scripted this write");
        if scripted.hold {
            let mut released = lock_poisoned(self.released.lock());
            while !*released {
                released = lock_poisoned(self.release_signal.wait(released));
            }
        }
        if scripted.panic {
            // A real unwind through the acknowledgement — the runtime's
            // own unwind tracking is what must rescue the waiter.
            panic!("the fixture's acknowledgement panicked");
        }
        scripted.result
    }

    fn quit(&self, grant: QuitGrant) {
        self.inner.quit(grant)
    }

    fn tray_changed(&self) {
        self.tray_hints.fetch_add(1, SeqCst);
    }
}

/// Clone the scripted acknowledgement so `script(&[..])` can take copies.
impl Clone for ScriptedAck {
    fn clone(&self) -> Self {
        Self {
            result: self.result,
            hold: self.hold,
            panic: self.panic,
        }
    }
}

/// One fixture rig: the owned store, the real shell, the published root,
/// the installed seam and the bound, STARTED coordinator over the
/// scripted adapter. `with_coordinator: false` builds the honest
/// cold-start world: nothing bound, nothing started.
struct Rig {
    _dir: tempfile::TempDir,
    _slot: RootSlot<tauri::test::MockRuntime>,
    app: tauri::App<tauri::test::MockRuntime>,
    shell: Arc<Shell>,
    _root: Arc<NativeUiRoot<tauri::test::MockRuntime>>,
    seam: Arc<InstalledSeam>,
    coordinator: Option<Arc<CloseCoordinator>>,
    deps: Option<Arc<ScriptedCloseDeps<tauri::test::MockRuntime>>>,
    /// The payloadless `tray-changed` events the page actually hears
    /// (the reply's own emits on the real app handle).
    tray_events: Arc<AtomicUsize>,
    ack_calls: Arc<AtomicUsize>,
    tray_hints: Arc<AtomicUsize>,
    /// The settings store's directory, for the owned save-failure seam.
    #[cfg(unix)]
    store_dir: std::path::PathBuf,
}

impl Rig {
    fn new(with_coordinator: bool) -> Self {
        Self::build(
            Settings {
                lock_on_start: false,
                ..Settings::default()
            },
            with_coordinator,
            ShellExtras::default(),
        )
    }

    /// A shell BORN locked (lock-on-start): the tray reply path answers
    /// exactly as unlocked, with the lock state and every invariant
    /// intact. The coordinator and reply path are the same machinery; the
    /// wire gate is the ipc layer's, tested there.
    fn new_locked(with_coordinator: bool) -> Self {
        Self::build(
            Settings {
                lock_on_start: true,
                ..Settings::default()
            },
            with_coordinator,
            ShellExtras::default(),
        )
    }

    /// A rig with the fixture's own [`ShellExtras`] — the settings-
    /// invalidation fixtures wire their recording callback here.
    fn new_with_extras(settings: Settings, with_coordinator: bool, extras: ShellExtras) -> Self {
        Self::build(settings, with_coordinator, extras)
    }

    fn build(settings: Settings, with_coordinator: bool, extras: ShellExtras) -> Self {
        let dir = tempfile::tempdir().expect("the rig dir");
        #[cfg(unix)]
        let store_dir_path = dir.path().to_path_buf();
        let store_root = dir.path().join("store");
        std::fs::create_dir_all(&store_root).expect("the fixture store root");
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store.set(settings).expect("the rig's own settings save");
        // WI-953: the paired fixture's ONE close leaf — built first, injected into the
        // shell, owned by the root, driven by the coordinator — with explicit
        // pointer-identity proofs at the binding seam. No silent second leaf.
        let close_leaf = crate::tray::close_core::CloseCore::ready_fixture();
        let shell = Shell::new_with(
            store,
            Arc::new(FakeAuthenticator::new()) as Arc<dyn crate::auth::Authenticator>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Context::for_desktop(store_root, "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras {
                close_leaf: Some(Arc::clone(&close_leaf)),
                ..extras
            },
            |_| {},
        );
        let app = tauri::test::mock_builder()
            .build(tauri::generate_context!(test = true))
            .expect("the mock app builds");
        let slot = RootSlot::new();
        let root = NativeUiRoot::new(app.handle().clone(), close_leaf);
        slot.publish(Arc::clone(&root))
            .expect("the root publishes once");
        root.bind_shell(&shell).expect("the shell binds once");
        assert!(
            Arc::ptr_eq(&root.close_leaf(), &shell.close_leaf()),
            "the paired fixture shares ONE close leaf (WI-953)"
        );
        // WI-953: the fixture consumer opts in through the real registration
        // transitions, so the coordinator's asks and the reply fixtures drive a
        // genuinely ready consumer on THIS leaf.
        let (registration, _) = root
            .close_leaf()
            .prepare_registration()
            .expect("the fixture leaf prepares");
        assert!(root.close_leaf().ready_registration(registration));
        establish_rig_notifier(&shell, dir.path());
        let seam = InstalledSeam::new();
        let emblem = Emblem::new(4, 4, vec![0x22; 64]).expect("a valid fixture emblem");
        let hint: HintSink = Arc::new(|| {});
        shell
            .tray_handle()
            .install(&(Arc::clone(&seam) as Arc<dyn NativeSeam>), emblem, &hint)
            .expect("the fixture's own install publishes the seam");
        let tray_events = Arc::new(AtomicUsize::new(0));
        {
            let tray_events = Arc::clone(&tray_events);
            app.listen_any("tray-changed", move |_event| {
                tray_events.fetch_add(1, SeqCst);
            });
        }
        let ack_calls = Arc::new(AtomicUsize::new(0));
        let tray_hints = Arc::new(AtomicUsize::new(0));
        let (coordinator, deps) = if with_coordinator {
            let deps = Arc::new(ScriptedCloseDeps::new(
                &root,
                Arc::clone(&ack_calls),
                Arc::clone(&tray_hints),
            ));
            let coordinator = CloseCoordinator::new(
                root.close_leaf(),
                Arc::clone(&deps) as Arc<dyn CloseEffects>,
                Arc::new(std::time::Instant::now),
            );
            shell.bind_close_coordinator(Some(Arc::clone(&coordinator)));
            coordinator.start().expect("the executor starts once");
            (Some(coordinator), Some(deps))
        } else {
            (None, None)
        };
        Self {
            _dir: dir,
            _slot: slot,
            app,
            shell,
            _root: root,
            seam,
            coordinator,
            deps,
            tray_events,
            ack_calls,
            tray_hints,
            #[cfg(unix)]
            store_dir: store_dir_path,
        }
    }

    /// The settings store's directory, for the owned save-failure seam.
    #[cfg(unix)]
    fn store_dir(&self) -> &std::path::Path {
        &self.store_dir
    }

    /// Drives a genuine close ask through the installed seam into the
    /// Notice stage, and answers the pending request id the wire carries.
    fn reach_notice(&self) -> u32 {
        let coordinator = self
            .coordinator
            .as_ref()
            .expect("the fixture bound a coordinator");
        self.seam.queue_current_proved();
        assert_eq!(coordinator.ask(), AskReceipt::Submitted);
        within("the notice is pending", || {
            coordinator.pending_request().is_some()
        });
        coordinator
            .pending_request()
            .expect("the pending request id")
    }

    /// Runs the reply exactly as the command does — on another thread,
    /// because the admitted-write wait parks its pool thread.
    fn reply(
        &self,
        request_id: u32,
        choice: TrayNoticeChoice,
    ) -> mpsc::Receiver<Result<(), UiError>> {
        let (tx, rx) = mpsc::channel();
        let app = self.app.handle().clone();
        let shell = Arc::clone(&self.shell);
        std::thread::spawn(move || {
            let _ = tx.send(tray_commands::reply(&app, &shell, request_id, choice));
        });
        rx
    }

    /// The tray's cached answer, as the command body builds it.
    fn tray_info(&self) -> TrayInfo {
        tray_commands::tray_info(&self.shell)
    }

    fn release_write(&self) {
        self.deps
            .as_ref()
            .expect("the fixture scripted effects")
            .release();
    }

    fn script(&self, acks: &[ScriptedAck]) {
        self.deps
            .as_ref()
            .expect("the fixture scripted effects")
            .script(acks);
    }
}

const HELD: Duration = Duration::from_secs(5);

/// The full answer path: the reply admits the write (reserving BEFORE any
/// IO), waits out the REAL scripted failure, answers the retryable
/// `settings_io` error, and the notice stays pending with the SAME id —
/// then the retry with a scripted success answers plainly. The page hears
/// the payloadless hint on every lifecycle change, and no real store
/// write happened behind the scripted adapter.
#[test]
fn the_reply_reports_the_write_real_outcome_and_a_failure_stays_retryable() {
    let rig = Rig::new(true);
    let request_id = rig.reach_notice();

    // The notice is pending: the cached read carries exactly its id.
    let info = rig.tray_info();
    assert_eq!(
        info.close_notice.map(|notice| notice.request_id),
        Some(request_id)
    );
    assert!(matches!(
        info.capability,
        TrayCapability::Unknown { reason: None }
    ));

    // The first reply: admission, then the REAL wait on the held write.
    rig.script(&[ScriptedAck::held(WriteResult::Failed)]);
    let first = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });
    // While the write is in flight the notice is no longer pending: the
    // cached read hides Persisting, truthfully.
    assert_eq!(rig.tray_info().close_notice, None);
    rig.release_write();
    let answered = first
        .recv_timeout(HELD)
        .expect("the first reply answered once the write settled");
    let error = answered.expect_err("the scripted failure is the reply's error");
    assert_eq!(
        error.code.as_deref(),
        Some(errors::SETTINGS_IO),
        "{error:?}"
    );
    assert!(error.message.contains("try again"), "{error:?}");

    // The failed write returned the SAME-token notice: retryable, and the
    // cached read shows the very same pending id again.
    assert_eq!(
        rig.tray_info().close_notice.map(|notice| notice.request_id),
        Some(request_id)
    );

    // The retry with a scripted success answers plainly.
    rig.seam.queue_current_proved();
    rig.script(&[ScriptedAck::answering(WriteResult::Succeeded)]);
    let second = rig.reply(request_id, TrayNoticeChoice::Continue);
    let answered = second
        .recv_timeout(HELD)
        .expect("the retry answered once its write settled");
    assert_eq!(answered, Ok(()));
    // Success consumed the notice: nothing pending any more.
    assert_eq!(rig.tray_info().close_notice, None);

    // The page heard the reply's payloadless hints on both settlements,
    // and the runtime's own Notice lifecycle changes (the ask's notice,
    // the failure's retry notice, the success's consumption) fired the
    // adapter's hint three times. The scripted adapter never wrote the
    // real store: the acknowledgement's truth is the script's alone.
    assert_eq!(rig.tray_events.load(SeqCst), 2, "the page's hints");
    // `complete_write` wakes the reply before `run_proof` emits the third hint.
    within("the runtime's third hint", || {
        rig.tray_hints.load(SeqCst) >= 3
    });
    assert_eq!(rig.tray_hints.load(SeqCst), 3, "the runtime's hints");
    assert!(!rig.shell.settings.close_to_tray_notice_seen());
    // The single physical write per admission: exactly two IO calls.
    assert_eq!(rig.ack_calls.load(SeqCst), 2);
}

/// Cancel stays reachable the whole time a reply waits — including inside
/// the Persisting window, where the cached read no longer shows the
/// notice — and a cancelled-but-already-admitted write settles the first
/// reply as the honest Superseded: no rollback is claimed, no success
/// either, and the duplicate-and-stale answers change nothing.
#[test]
fn cancel_stays_reachable_during_the_write_and_the_superseded_reply_claims_nothing() {
    let rig = Rig::new(true);
    let request_id = rig.reach_notice();

    rig.script(&[ScriptedAck::held(WriteResult::Succeeded)]);
    let first = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });
    // The cached read no longer answers the request; Cancel's conversion
    // does not depend on that stage-gated read and still matches.
    assert_eq!(rig.tray_info().close_notice, None);

    // Cancel DURING the write: the logical request is dismissed at once.
    let cancelled = rig.reply(request_id, TrayNoticeChoice::Cancel);
    let answered = cancelled
        .recv_timeout(HELD)
        .expect("cancel answers at once, without waiting for the write");
    assert_eq!(answered, Ok(()));

    // The write still settles (one physical write happens; nothing
    // rolls it back): the first reply learns its request is no longer
    // current and claims neither rollback nor success.
    rig.release_write();
    let answered = first
        .recv_timeout(HELD)
        .expect("the first reply settled with the write");
    let error = answered.expect_err("a superseded reply is a safe refusal");
    assert_eq!(error.code, None, "{error:?}");

    // The dismissal told the page.
    assert!(rig.tray_events.load(SeqCst) >= 2);
}

/// A stale or foreign request id converts to nothing: every reply for one
/// is refused safely, the real request is untouched, and after a cancel
/// the same id is no longer good for anything either.
#[test]
fn stale_and_foreign_request_ids_convert_to_nothing_and_affect_nothing() {
    let rig = Rig::new(true);
    for request_id in [0u32, 42, u32::MAX] {
        for choice in [TrayNoticeChoice::Continue, TrayNoticeChoice::Cancel] {
            let answered = rig
                .reply(request_id, choice)
                .recv_timeout(HELD)
                .expect("a stale reply answers at once");
            let error = answered.expect_err("nothing pending refuses");
            assert_eq!(error.code, None, "{request_id}: {error:?}");
        }
    }

    // A real notice comes and goes unaffected by all of the above.
    let request_id = rig.reach_notice();
    // Cancel it; the id is spent now.
    let cancelled = rig.reply(request_id, TrayNoticeChoice::Cancel);
    assert_eq!(
        cancelled.recv_timeout(HELD).expect("cancel answers"),
        Ok(())
    );
    for choice in [TrayNoticeChoice::Continue, TrayNoticeChoice::Cancel] {
        let answered = rig
            .reply(request_id, choice)
            .recv_timeout(HELD)
            .expect("the spent id answers at once");
        assert!(answered.is_err(), "the spent id admits nothing: {choice:?}");
    }
}

/// A duplicate Continue arrives while the FIRST reply's write is
/// provably still settling (the fixture holds the write and calls the
/// coordinator's Continue admission directly, deterministically, before
/// any release): it observes the SAME outstanding slot — one IO, one
/// outcome, no second submission.
#[test]
fn a_duplicate_continue_observes_the_same_outcome_and_submits_nothing() {
    use crate::tray::close_core::policy::runtime::{ReplyAdmission, WriteOutcome};
    let rig = Rig::new(true);
    let request_id = rig.reach_notice();
    rig.script(&[ScriptedAck::held(WriteResult::Failed)]);
    let first = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });

    // The duplicate, called on THIS thread while the first write is
    // provably held: the admission recognizes the already-accepted
    // record and hands back the SAME outstanding slot.
    let admission = rig
        .coordinator
        .as_ref()
        .expect("the bound coordinator")
        .continue_reply(request_id);
    let duplicate_slot = match admission {
        ReplyAdmission::Duplicate(slot) => slot,
        // No Debug on the admission on purpose: the honest diagnostic is
        // the variant name, formatted statically — no new public Debug
        // authority over the admission type.
        ReplyAdmission::Admitted(_) => {
            panic!("the duplicate was admitted afresh instead of observing the same write")
        }
        ReplyAdmission::Refused(_) => {
            panic!("the duplicate was refused instead of observing the same write")
        }
    };
    assert!(Arc::ptr_eq(
        &duplicate_slot,
        &rig.coordinator
            .as_ref()
            .expect("the bound coordinator")
            .reply_slot(request_id)
            .expect("the outstanding slot"),
    ));

    // The write settles once: both observers learn the same truthful
    // outcome, and the duplicate submitted nothing.
    rig.release_write();
    let first_answer = first.recv_timeout(HELD).expect("the first reply settled");
    let error = first_answer.expect_err("the scripted failure is the reply's error");
    assert_eq!(
        error.code.as_deref(),
        Some(errors::SETTINGS_IO),
        "{error:?}"
    );
    assert_eq!(duplicate_slot.wait(), WriteOutcome::Failed);
    assert_eq!(rig.ack_calls.load(SeqCst), 1, "one write, once");
}

/// The one-shot stop detaches a waiting reply honestly: the answer is the
/// safe no-longer-pending refusal, the waiter never hangs, and the
/// stopped coordinator admits nothing more.
#[test]
fn terminal_stop_detaches_a_waiting_reply_without_a_hang() {
    let rig = Rig::new(true);
    let request_id = rig.reach_notice();
    rig.script(&[ScriptedAck::held(WriteResult::Succeeded)]);
    let waiting = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });
    rig.coordinator
        .as_ref()
        .expect("the bound coordinator")
        .terminal_stop();
    let answered = waiting
        .recv_timeout(HELD)
        .expect("the stop detached the waiter");
    let error = answered.expect_err("a detached reply is a safe refusal");
    assert_eq!(error.code, None, "{error:?}");
}

/// The cold world answers truthfully: with no coordinator ever bound, the
/// cached read answers no notice and every reply is the not-active
/// refusal — nothing starts, nothing waits.
#[test]
fn an_unbound_coordinator_answers_truthfully_and_starts_nothing() {
    let rig = Rig::new(false);
    let info = rig.tray_info();
    assert_eq!(info.close_notice, None);
    assert!(matches!(
        info.capability,
        TrayCapability::Unknown { reason: None }
    ));
    for choice in [TrayNoticeChoice::Continue, TrayNoticeChoice::Cancel] {
        let answered = rig
            .reply(7, choice)
            .recv_timeout(HELD)
            .expect("the cold reply answers at once");
        let error = answered.expect_err("no flow: the reply is refused");
        assert_eq!(error.code, None, "{error:?}");
    }
    // Nothing started: the tray events counter never moved.
    assert_eq!(rig.tray_events.load(SeqCst), 0);
}

/// A shell BORN locked answers Continue and Cancel exactly as unlocked —
/// including Cancel during a held write — and the lock state, the
/// settings and the one-write-per-admission invariants never move. No
/// unlock or authentication work happens anywhere in this fixture.
#[test]
fn locked_shell_continue_and_cancel_answer_with_the_lock_intact() {
    let rig = Rig::new_locked(true);
    assert!(
        rig.shell.lock.is_locked(),
        "the fixture shell is born locked"
    );

    // Cancel DURING a held write, on the locked shell: the logical
    // request is dismissed at once, the admitted write still settles, and
    // the first reply claims nothing (no rollback, no success).
    let request_id = rig.reach_notice();
    rig.script(&[ScriptedAck::held(WriteResult::Failed)]);
    let first = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });
    let cancelled = rig.reply(request_id, TrayNoticeChoice::Cancel);
    assert_eq!(
        cancelled
            .recv_timeout(HELD)
            .expect("cancel answers at once"),
        Ok(())
    );
    rig.release_write();
    let answered = first.recv_timeout(HELD).expect("the first reply settled");
    let error = answered.expect_err("the superseded reply is a safe refusal");
    assert_eq!(error.code, None, "{error:?}");
    assert_eq!(rig.ack_calls.load(SeqCst), 1, "one write, once");

    // Continue on the fresh pipeline, still locked: the write's real
    // success settles the reply plainly, and the lock never moved.
    rig.seam.queue_current_proved();
    let request_id = rig.reach_notice();
    rig.seam.queue_current_proved();
    rig.script(&[ScriptedAck::answering(WriteResult::Succeeded)]);
    let second = rig.reply(request_id, TrayNoticeChoice::Continue);
    assert_eq!(
        second
            .recv_timeout(HELD)
            .expect("the reply settled with the write"),
        Ok(())
    );
    // Every invariant intact: still locked, nothing quit, the scripted
    // adapter never wrote the real store, exactly two physical writes.
    assert!(rig.shell.lock.is_locked(), "the lock never moved");
    assert!(!rig.shell.quitting());
    assert!(!rig.shell.settings.close_to_tray_notice_seen());
    assert_eq!(rig.ack_calls.load(SeqCst), 2);
}

/// An acknowledgement that PANICS settles the waiting reply honestly —
/// `Detached`, the codeless no-longer-pending refusal, no fabricated
/// outcome, no extra write — and the executor stays dead: a later ask and
/// a later reply both report not running, and the actor never respawns.
#[test]
fn an_ack_panic_settles_the_reply_detached_and_the_executor_never_respawns() {
    let rig = Rig::new(true);
    let request_id = rig.reach_notice();
    rig.script(&[ScriptedAck::held_then_panics()]);
    let waiting = rig.reply(request_id, TrayNoticeChoice::Continue);
    within("the write was admitted and started", || {
        rig.ack_calls.load(SeqCst) >= 1
    });
    rig.release_write();

    // The unwind-tracked settle scope rescues the waiter from the panic:
    // it wakes with the honest Detached, not a fabricated result.
    let answered = waiting
        .recv_timeout(HELD)
        .expect("the panic settled the waiter instead of hanging it");
    let error = answered.expect_err("a detached reply is a safe refusal");
    assert_eq!(error.code, None, "{error:?}");

    // No outcome was fabricated into state: the single admitted write
    // ran once, the scripted adapter wrote no store, nothing quit, and
    // the cached read hides the dead pipeline's Persisting stage.
    assert_eq!(rig.ack_calls.load(SeqCst), 1, "one write, once");
    assert!(!rig.shell.settings.close_to_tray_notice_seen());
    assert!(!rig.shell.quitting());
    assert_eq!(rig.tray_info().close_notice, None);

    // The executor is dead and never respawns: the ask reports NotRunning
    // and a later reply is the not-active refusal, not a hang. The waiter
    // settles just before the executor unwind completes, so wait briefly
    // for the coordinator handle to observe the dead executor.
    within("the executor stops after the acknowledgement panic", || {
        rig.coordinator
            .as_ref()
            .expect("the bound coordinator")
            .ask()
            == AskReceipt::NotRunning
    });
    assert_eq!(
        rig.coordinator
            .as_ref()
            .expect("the bound coordinator")
            .ask(),
        AskReceipt::NotRunning
    );
    let later = rig.reply(request_id, TrayNoticeChoice::Continue);
    let error = later
        .recv_timeout(HELD)
        .expect("the dead executor answers at once");
    assert_eq!(error.expect_err("not running refuses").code, None);
    // The page still heard the settlement.
    assert!(rig.tray_events.load(SeqCst) >= 1);
}

/// The settings-invalidation callback: fires exactly once per committed
/// save that really killed a live pipeline, and the callback reenters the
/// cached read and finds the token ALREADY gone. A failed save fires
/// nothing and invalidates nothing; neither does a save with no live
/// pipeline.
#[test]
fn the_settings_invalidation_callback_observes_the_token_gone_and_fires_only_on_a_real_invalidation(
) {
    // The recording callback holds the shell only WEAKLY (the shell
    // retains the callback; a strong capture would be a cycle) and
    // reenters the cached read inside itself.
    let fired = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let shell_slot: Arc<Mutex<Weak<Shell>>> = Arc::new(Mutex::new(Weak::new()));
    let hook: TrayInvalidationNotice = {
        let fired = Arc::clone(&fired);
        let observed = Arc::clone(&observed);
        let shell_slot = Arc::clone(&shell_slot);
        Box::new(move || {
            fired.fetch_add(1, SeqCst);
            if let Some(shell) = lock_poisoned(shell_slot.lock()).upgrade() {
                lock_poisoned(observed.lock()).push(
                    tray_commands::tray_info(&shell)
                        .close_notice
                        .map(|notice| notice.request_id),
                );
            }
        })
    };
    let rig = Rig::new_with_extras(
        Settings {
            lock_on_start: false,
            ..Settings::default()
        },
        true,
        ShellExtras {
            on_tray_invalidation: hook,
            ..ShellExtras::default()
        },
    );
    *lock_poisoned(shell_slot.lock()) = Arc::downgrade(&rig.shell);
    assert_eq!(fired.load(SeqCst), 0, "nothing fired before anything ran");

    // A committed save with a live pipeline: fired once, and the
    // callback's own cached read saw the pending token already gone.
    let _request_id = rig.reach_notice();
    rig.shell
        .set_settings(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .expect("the save commits");
    assert_eq!(fired.load(SeqCst), 1, "one real invalidation, one callback");
    assert_eq!(
        *lock_poisoned(observed.lock()),
        vec![None],
        "the callback reentered the cached read and found the token gone"
    );
    assert_eq!(rig.tray_info().close_notice, None);

    // A committed save with NO live pipeline: no callback, honestly.
    rig.shell
        .set_settings(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .expect("the save commits");
    assert_eq!(fired.load(SeqCst), 1, "no pipeline, no callback");

    // A FAILED save fires nothing and invalidates nothing: the owned
    // failure seam is the store's own read-only directory, so the atomic
    // replacement cannot land. The pending notice survives untouched.
    #[cfg(unix)]
    {
        let request_id = rig.reach_notice();
        let store_dir = rig.store_dir().to_path_buf();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o500))
            .expect("the failure seam arms");
        let failed = rig.shell.set_settings(Settings {
            lock_on_start: false,
            ..Settings::default()
        });
        std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o700))
            .expect("the failure seam disarms");
        assert!(failed.is_err(), "the read-only store refused the save");
        assert_eq!(fired.load(SeqCst), 1, "a failed save fires nothing");
        assert_eq!(
            rig.tray_info().close_notice.map(|notice| notice.request_id),
            Some(request_id),
            "a failed save invalidates nothing"
        );
    }
}

/// WI-953 (findings v3, correction 5): the binding seam REFUSES a
/// coordinator over a close leaf other than the shell's ONE shared leaf —
/// before the binding changes — so a second core can never be bound
/// silently. The valid cold path (bind, start, ask) is unchanged.
#[test]
fn the_binding_refuses_a_coordinator_over_a_foreign_close_leaf_and_binds_the_shared_one() {
    let rig = Rig::new(true);
    assert!(
        rig.shell
            .close_coordinator()
            .is_some_and(|coordinator| coordinator.shares_core(&rig.shell.close_leaf())),
        "the rig's own coordinator is bound over the shared leaf"
    );
    // A foreign core: refused, and the untouched binding stays the shared one.
    let foreign_core = crate::tray::close_core::CloseCore::new();
    let foreign = crate::tray::close_core::policy::runtime::CloseCoordinator::new(
        foreign_core,
        Arc::clone(&rig.deps.expect("the rig holds its deps")) as Arc<dyn CloseEffects>,
        Arc::new(std::time::Instant::now),
    );
    let shell = Arc::clone(&rig.shell);
    let foreign = Arc::clone(&foreign);
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        shell.bind_close_coordinator(Some(foreign));
    }));
    assert!(refused.is_err(), "the mismatched core is refused");
    assert!(
        rig.shell
            .close_coordinator()
            .is_some_and(|coordinator| coordinator.shares_core(&rig.shell.close_leaf())),
        "the binding still holds the shared-leaf coordinator"
    );
}
