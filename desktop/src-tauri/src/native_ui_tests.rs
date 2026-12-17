// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-949's native-UI bridge fixtures: owned rigs only — a mock-runtime
//! app, a real Shell over fake authentication and a manual clock, real
//! close leaves, real notifier runtimes with a retained fixture service,
//! recording controllers and dispatches. No desktop app, bus, user store,
//! authentication service, host resource or cluster is ever touched; the
//! native-looking results are only the honest callbacks' own records, and
//! no rendering, visibility or focus is claimed anywhere. Every wait is
//! bounded (a timeout is an observed failure, never a pass).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::{Context, PathSource};
use apprafter_desktop_ipc::Settings;

use super::{
    await_owner, install_once, on_exit, owner_terminal_hook, start_recovery, tray_action_sink,
    AcquireOutcome, AcquireStop, BackendController, MainThreadDispatch, MainThreadJob,
    NativeUiRoot, RootSlot, TrayBackendRefusal, WeakSlot, TRAY_ACQUIRE_STEP, TRAY_PRIMARY_WAIT,
};
use crate::app::{self, Shell, ShellExtras};
use crate::auth::FakeAuthenticator;
use crate::env::ToolSearchPath;
use crate::notifier::service::NotifierService;
use crate::ops::test_clock::ManualClock;
use crate::settings::SettingsStore;
use crate::tray::close_core::CloseCore;
use crate::tray::contract::{ActionSink, LossSink, Presentation, TrayAction};
use crate::tray::delivery::{DeliveryHandle, HintSink, InstallError};
use crate::tray::policy_seam::{NativeSeam, UnimplementedSeam};
use crate::tray::refresh_presenter::Emblem;

const T0: u64 = 1_700_000_000_000;

/// One bounded real-time wait; a timeout is an observed failure.
fn within(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The owned shell rig: a real Shell over fake authentication, a manual
/// clock, an owned config root, born unlocked (the machine's settings
/// carry the default's lock_enabled with lock_on_start off).
struct Rig {
    _dir: tempfile::TempDir,
    #[allow(dead_code)]
    clock: Arc<ManualClock>,
    shell: Arc<Shell>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().expect("the rig dir");
    let clock = Arc::new(ManualClock::at(T0));
    let store = SettingsStore::load(dir.path(), &*clock);
    store
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .expect("the rig's own settings save");
    let shell = Shell::new_with(
        store,
        Arc::new(FakeAuthenticator::new()),
        clock.clone(),
        Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras::default(),
        |_| {},
    );
    Rig {
        _dir: dir,
        clock,
        shell,
    }
}

/// The mock-runtime app (the same builder the IPC fixtures use): a real
/// AppHandle over `tauri::test::MockRuntime`, never a desktop app.
fn mock_app() -> tauri::App<tauri::test::MockRuntime> {
    let cell = app::ShellCell::default();
    let mut ctx = tauri::generate_context!(test = true);
    if ctx.default_window_icon().is_none() {
        ctx.set_default_window_icon(Some(tauri::image::Image::new_owned(
            vec![0x22; 4 * 4 * 4],
            4,
            4,
        )));
    }
    app::builder(tauri::test::mock_builder(), cell)
        .build(ctx)
        .expect("the mock app builds")
}

type MockSlot = RootSlot<tauri::test::MockRuntime>;
type MockRoot = Arc<NativeUiRoot<tauri::test::MockRuntime>>;

/// The published root over the mock app and a fresh close leaf.
fn root_rig(app: &tauri::App<tauri::test::MockRuntime>) -> (MockSlot, MockRoot) {
    let slot = RootSlot::new();
    let root = NativeUiRoot::new(app.handle().clone(), CloseCore::new());
    slot.publish(Arc::clone(&root))
        .expect("the root publishes once");
    (slot, root)
}

/// Retains a REAL exclusive notifier service in the rig shell's runtime
/// the way the establish loop retains it — the acquisition's honest
/// `Ok` lease, over an owned root. No runtime thread ever starts.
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

/// The recording dispatch: jobs queue IN ORDER (FIFO — the sink's
/// dispatch order is the run order) and run only when the fixture runs
/// them; only ACCEPTED dispatches count as queued. Each queued job keeps
/// its dispatch index and every run records that index, so the fixtures
/// can assert the ACTUAL run order against the dispatch order.
#[derive(Default)]
struct RecordedDispatch {
    jobs: Mutex<Vec<(usize, MainThreadJob)>>,
    next_index: AtomicUsize,
    ran_order: Mutex<Vec<usize>>,
    dispatches: AtomicUsize,
    #[allow(dead_code)]
    queued_total: AtomicUsize,
}

impl RecordedDispatch {
    fn queued(&self) -> usize {
        self.jobs.lock().expect("the job queue").len()
    }

    /// The indices of the jobs actually run, in run order.
    fn ran_order(&self) -> Vec<usize> {
        self.ran_order.lock().expect("the run order").clone()
    }

    /// Runs the OLDEST queued job (FIFO — the action order is the run
    /// order), if any; answers whether one ran.
    fn run_one(&self) -> bool {
        let (index, job) = {
            let mut jobs = self.jobs.lock().expect("the job queue");
            if jobs.is_empty() {
                return false;
            }
            jobs.remove(0)
        };
        self.ran_order.lock().expect("the run order").push(index);
        job();
        true
    }
}

fn dispatch_of(recorded: &Arc<RecordedDispatch>) -> MainThreadDispatch {
    let recorded = Arc::clone(recorded);
    Arc::new(move |job: MainThreadJob| {
        recorded.dispatches.fetch_add(1, SeqCst);
        let index = recorded.next_index.fetch_add(1, SeqCst);
        recorded
            .jobs
            .lock()
            .expect("the job queue")
            .push((index, job));
        Ok(())
    })
}

/// The recording controller: construction and the one-shot start are
/// events; the start records whether the delivery's seam was published
/// at that exact moment (the publication-before-start proof) and can be
/// scripted to refuse.
struct RecordingController {
    events: Mutex<Vec<&'static str>>,
    handle: DeliveryHandle,
    installed_at_start: Arc<AtomicBool>,
    start_refused: bool,
}

impl BackendController for RecordingController {
    fn seam(self: Arc<Self>) -> Arc<dyn NativeSeam> {
        self.events.lock().expect("the events").push("constructed");
        let seam: Arc<dyn NativeSeam> = Arc::new(UnimplementedSeam::new());
        seam
    }

    fn start_oneshot(&self) -> Result<(), &'static str> {
        self.installed_at_start
            .store(self.handle.installed_seam().is_some(), SeqCst);
        self.events.lock().expect("the events").push("started");
        if self.start_refused {
            Err("the tray controller's worker could not start")
        } else {
            Ok(())
        }
    }
}

fn events_of(controller: &Arc<RecordingController>) -> Vec<&'static str> {
    controller.events.lock().expect("the events").clone()
}

/// The exact factory signature install_once takes, spelled out here so a
/// fixture closure cannot drift from the production shape.
#[allow(dead_code)]
type Factory<'a> = &'a dyn Fn(
    Option<Presentation>,
    ActionSink,
    Option<LossSink>,
    Option<LossSink>,
) -> Arc<dyn BackendController>;

const OK_ICON_DATA: [u8; 64] = [0x11; 64];

/// The bounded owner acquisition: `Pending` retries until the deadline
/// with bounded observations; the typed terminal facts answer
/// immediately and exactly once.
#[test]
fn await_owner_retries_pending_until_the_deadline_and_answers_terminal_facts_at_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let acquire_calls = Arc::clone(&calls);
    let outcome = await_owner(
        move || {
            acquire_calls.fetch_add(1, SeqCst);
            Err(AcquireStop::Pending)
        },
        Instant::now() + Duration::from_millis(20),
        Duration::from_millis(1),
        |_| {},
        Instant::now,
    );
    assert!(
        matches!(outcome, Err(AcquireOutcome::Deadline)),
        "only Pending answers"
    );
    assert!(
        calls.load(SeqCst) >= 2,
        "the wait observed more than once: {}",
        calls.load(SeqCst)
    );

    for stop in [AcquireStop::SecondInstance, AcquireStop::Ended] {
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_calls = Arc::clone(&seen);
        let outcome = await_owner(
            move || {
                seen_calls.fetch_add(1, SeqCst);
                Err(stop)
            },
            Instant::now() + TRAY_PRIMARY_WAIT,
            TRAY_ACQUIRE_STEP,
            |_| {},
            Instant::now,
        );
        assert!(
            matches!(outcome, Err(AcquireOutcome::Stopped(s)) if s == stop),
            "the terminal fact answers immediately"
        );
        assert_eq!(seen.load(SeqCst), 1, "a terminal fact answers exactly once");
    }
}

/// The acquisition's Ok is an OWNED retained lease over a real runtime:
/// the fixture retains a real exclusive service the way the establish
/// loop does, and the runtime's own `tray_owner` pairs it with the ONE
/// signal — never a fabricated ownership.
#[test]
fn an_acquired_owner_is_the_runtime_s_real_lease() {
    let rig = rig();
    establish_rig_notifier(&rig.shell, rig._dir.path());
    let owner = rig
        .shell
        .notifier
        .tray_owner()
        .expect("the retained service pairs a lease");
    assert!(owner.live(), "a fresh lease is live");
    let notifier = Arc::clone(&rig.shell.notifier);
    let acquired = await_owner(
        move || notifier.tray_owner().map_err(|_| AcquireStop::Pending),
        Instant::now() + TRAY_PRIMARY_WAIT,
        TRAY_ACQUIRE_STEP,
        |_| {},
        Instant::now,
    )
    .expect("the real lease acquires at once");
    assert!(acquired.live(), "the acquired lease is live");
    // The pairing's honesty: a terminal after acquisition turns live
    // false without ever revoking the retained lock.
    rig.shell.notifier.quit();
    assert!(
        !acquired.live(),
        "the owner's terminal shows through the lease"
    );
    assert!(!owner.live(), "the pairing shares the one signal");
}

/// The one Shell-lifetime reservation: entry gates order honestly, the
/// reservation is spent by ANY outcome, and losers never spawn — no
/// second native attempt, ever.
#[test]
fn the_reservation_is_spent_once_and_entry_gates_never_reach_a_factory() {
    let spend_rig = rig();
    let app = mock_app();
    // An UNPUBLISHED slot refuses and STILL spends the reservation: no
    // outcome grants a second attempt.
    let unpublished: MockSlot = RootSlot::new();
    assert_eq!(
        super::install_native_backend(&unpublished, &spend_rig.shell),
        Err(TrayBackendRefusal::RootUnavailable),
        "an attempt with an unpublished slot refuses"
    );
    assert_eq!(
        super::install_native_backend(&unpublished, &spend_rig.shell),
        Err(TrayBackendRefusal::ReservationLost),
        "the failed attempt spent the one reservation"
    );

    // The quit gates BEFORE the reservation: the refusal is honest and
    // the shell never reaches a factory.
    let quit_rig = rig();
    quit_rig.shell.begin_quit();
    let (quit_slot, _) = root_rig(&app);
    assert_eq!(
        super::install_native_backend(&quit_slot, &quit_rig.shell),
        Err(TrayBackendRefusal::Quitting),
        "no native attempt after a quit"
    );

    // A live attempt over a real root: the entry returns once the ONE
    // installer thread is spawned (its own outcome is that thread's), and
    // the reservation is spent with it. A fresh shell: the spent one
    // above is this shell's, never another's.
    let live_rig = rig();
    let (icon_slot, icon_root) = root_rig(&app);
    assert_eq!(
        super::install_native_backend(&icon_slot, &live_rig.shell),
        Ok(()),
        "the live attempt spawns its one installer thread"
    );
    assert_eq!(
        super::install_native_backend(&icon_slot, &live_rig.shell),
        Err(TrayBackendRefusal::ReservationLost),
        "the live attempt spent the one reservation"
    );
    let _ = icon_root;
}

/// The fixed §2 order over a real lease, real delivery and recording
/// controller: acquisition → construction → publication BEFORE the start.
#[test]
fn publication_happens_before_the_one_shot_start() {
    let rig = rig();
    establish_rig_notifier(&rig.shell, rig._dir.path());
    let app = mock_app();
    let (_slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts before any controller");
    let recovery = root.recovery().expect("the recovery handle is published");
    assert!(
        rig.shell.tray_handle().installed_seam().is_none(),
        "the delivery slot is free before the attempt"
    );

    let installed_at_start = Arc::new(AtomicBool::new(false));
    let controller = {
        let installed_flag = Arc::clone(&installed_at_start);
        let handle = rig.shell.tray_handle();
        Arc::new(RecordingController {
            events: Mutex::new(vec![]),
            handle,
            installed_at_start: installed_flag,
            start_refused: false,
        })
    };
    let controller_for_factory = Arc::clone(&controller);
    let factory = move |_presentation: Option<Presentation>,
                        _sink: ActionSink,
                        _reveal: Option<LossSink>,
                        _external: Option<LossSink>|
          -> Arc<dyn BackendController> {
        let controller: Arc<dyn BackendController> = controller_for_factory.clone();
        controller
    };
    let icon = super::TrayIcon {
        width: 4,
        height: 4,
        rgba: OK_ICON_DATA.to_vec(),
    };
    let outcome = install_once(
        Arc::downgrade(&root),
        Arc::downgrade(&rig.shell),
        Instant::now() + TRAY_PRIMARY_WAIT,
        TRAY_ACQUIRE_STEP,
        &mut |_| {},
        &Instant::now,
        icon,
        &factory,
    );
    assert_eq!(outcome, Ok(()), "the attempt succeeds over a real lease");
    assert_eq!(
        events_of(&controller),
        ["constructed", "started"],
        "constructed once, started once"
    );
    assert!(
        installed_at_start.load(SeqCst),
        "the seam was already published at the moment the start ran"
    );
    assert!(
        rig.shell.tray_handle().installed_seam().is_some(),
        "the delivery holds the published seam"
    );
    recovery.terminal();
}

/// Install failures stay honest: an occupied delivery slot refuses with
/// the delivery's own error and the controller NEVER starts; an invalid
/// emblem refuses before any factory; a refused start is the typed start
/// refusal with the one shot spent — and nothing respawns.
#[test]
fn failed_and_refused_starts_stay_honest_and_never_respawn() {
    let rig = rig();
    establish_rig_notifier(&rig.shell, rig._dir.path());
    let app = mock_app();
    let (_slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts first");
    let recovery = root.recovery().expect("the recovery handle is published");

    // The invalid emblem refuses before any factory: no controller, no
    // slot consumption.
    let bad_icon = super::TrayIcon {
        width: 4,
        height: 4,
        rgba: vec![0x11; 63],
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let counting = {
        let calls = Arc::clone(&calls);
        move |_presentation: Option<Presentation>,
              _sink: ActionSink,
              _reveal: Option<LossSink>,
              _external: Option<LossSink>|
              -> Arc<dyn BackendController> {
            calls.fetch_add(1, SeqCst);
            unreachable!("no controller is ever constructed for a bad emblem")
        }
    };
    assert_eq!(
        install_once(
            Arc::downgrade(&root),
            Arc::downgrade(&rig.shell),
            Instant::now() + TRAY_PRIMARY_WAIT,
            TRAY_ACQUIRE_STEP,
            &mut |_| {},
            &Instant::now,
            bad_icon,
            &counting
        ),
        Err(TrayBackendRefusal::EmblemUnavailable)
    );
    assert_eq!(
        calls.load(SeqCst),
        0,
        "no factory ran for an invalid emblem"
    );

    // An occupied delivery slot: the delivery's own typed refusal, and
    // the constructed controller never starts.
    let seam: Arc<dyn NativeSeam> = Arc::new(UnimplementedSeam::new());
    let emblem = Emblem::new(4, 4, vec![0x22; 64]).expect("a valid fixture emblem");
    let hint: HintSink = Arc::new(|| {});
    rig.shell
        .tray_handle()
        .install(&seam, emblem, &hint)
        .expect("the fixture's own install occupies the slot");
    let refused = Arc::new(RecordingController {
        events: Mutex::new(vec![]),
        handle: rig.shell.tray_handle(),
        installed_at_start: Arc::new(AtomicBool::new(false)),
        start_refused: false,
    });
    let refused_for_factory = Arc::clone(&refused);
    let refusing_factory = move |_presentation: Option<Presentation>,
                                 _sink: ActionSink,
                                 _reveal: Option<LossSink>,
                                 _external: Option<LossSink>|
          -> Arc<dyn BackendController> {
        let refused: Arc<dyn BackendController> = refused_for_factory.clone();
        refused
    };
    assert_eq!(
        install_once(
            Arc::downgrade(&root),
            Arc::downgrade(&rig.shell),
            Instant::now() + TRAY_PRIMARY_WAIT,
            TRAY_ACQUIRE_STEP,
            &mut |_| {},
            &Instant::now,
            super::TrayIcon {
                width: 4,
                height: 4,
                rgba: OK_ICON_DATA.to_vec(),
            },
            &refusing_factory
        ),
        Err(TrayBackendRefusal::Install(InstallError::AlreadyInstalled)),
        "the occupied slot refuses with the delivery's own error"
    );
    assert_eq!(
        events_of(&refused),
        ["constructed"],
        "constructed once, never started"
    );
    recovery.terminal();
}

/// A scripted start refusal on a fresh rig: the typed start refusal with
/// the one shot spent — exactly once, never a respawn.
#[test]
fn a_refused_start_is_typed_once_and_never_respawns() {
    let rig = rig();
    establish_rig_notifier(&rig.shell, rig._dir.path());
    let app = mock_app();
    let (_slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts first");
    let recovery = root.recovery().expect("the recovery handle is published");

    let failing = Arc::new(RecordingController {
        events: Mutex::new(vec![]),
        handle: rig.shell.tray_handle(),
        installed_at_start: Arc::new(AtomicBool::new(false)),
        start_refused: true,
    });
    let failing_for_factory = Arc::clone(&failing);
    let failing_factory = move |_presentation: Option<Presentation>,
                                _sink: ActionSink,
                                _reveal: Option<LossSink>,
                                _external: Option<LossSink>|
          -> Arc<dyn BackendController> {
        let failing: Arc<dyn BackendController> = failing_for_factory.clone();
        failing
    };
    let outcome = install_once(
        Arc::downgrade(&root),
        Arc::downgrade(&rig.shell),
        Instant::now() + TRAY_PRIMARY_WAIT,
        TRAY_ACQUIRE_STEP,
        &mut |_| {},
        &Instant::now,
        super::TrayIcon {
            width: 4,
            height: 4,
            rgba: OK_ICON_DATA.to_vec(),
        },
        &failing_factory,
    );
    assert!(
        matches!(outcome, Err(TrayBackendRefusal::Start(_))),
        "the refused start is the typed start refusal, got {outcome:?}"
    );
    assert_eq!(
        events_of(&failing),
        ["constructed", "started"],
        "the one shot ran once and never again"
    );
    recovery.terminal();
}

/// Owner loss BEFORE activation: the terminal fact prevents the factory
/// entirely, and the recovery actor's NEW dispatches refuse at the seam
/// while the root's terminal fact stands — the actor then goes truthfully
/// terminal on the consecutive refusals, and a later demand does not arm.
#[test]
fn owner_loss_before_activation_prevents_the_factory() {
    let rig = rig();
    let app = mock_app();
    let (slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts first");
    let recovery = root.recovery().expect("the recovery handle is published");
    assert!(recovery.request(), "a demand arms before the loss");
    root.mark_terminal();
    assert_eq!(
        super::install_native_backend(&slot, &rig.shell),
        Err(TrayBackendRefusal::RootTerminal),
        "no native attempt after the owner-terminal fact"
    );
    // The queued demand's dispatch refuses at the root-terminal seam;
    // three consecutive refusals take the actor truthfully terminal.
    within("the actor's refusal terminal", || !recovery.request());
    assert!(
        rig.shell.tray_wake().admission_open(),
        "the tray stop was not yet requested by the entry gate alone"
    );
    assert!(!rig.shell.quitting(), "this terminal never quits");
}

/// The app wiring's start-once guarantee: one recovery actor per root —
/// the second start refuses with the typed AlreadyBound.
#[test]
fn recovery_starts_once_per_root() {
    let app = mock_app();
    let (_slot, root) = root_rig(&app);
    start_recovery(&root).expect("the first start");
    assert_eq!(
        start_recovery(&root),
        Err(super::RecoveryStartRefusal::AlreadyBound),
        "the second start refuses"
    );
    root.recovery().expect("the handle").terminal();
}

/// The terminal hook over the REAL producer (the runtime's quit
/// delivery): the owner-loss teardown runs — root terminal, terminal
/// close entry, independent TrayStop, recovery terminal — and the app's
/// own quit flow NEVER starts: OwnerGone is not QuitRequested.
#[test]
fn the_terminal_hook_stops_native_work_and_never_quits_the_app() {
    let rig = rig();
    let app = mock_app();
    let (slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts first");
    establish_rig_notifier(&rig.shell, rig._dir.path());
    let hook = owner_terminal_hook(Arc::downgrade(&root));
    rig.shell
        .notifier
        .bind_terminal(hook)
        .expect("the hook binds once");
    assert!(
        rig.shell.tray_wake().admission_open(),
        "the tray leaf is open before the loss"
    );
    let recovery = root.recovery().expect("recovery was started");
    assert!(recovery.request(), "a demand arms before the loss");
    // The REAL terminal producer: the runtime's quit delivery.
    rig.shell.notifier.quit();
    within("the terminal delivery", || root.is_terminal());
    assert!(
        !rig.shell.tray_wake().admission_open(),
        "the independent TrayStop was requested by the hook"
    );
    assert!(
        !recovery.request(),
        "the recovery actor went terminal with the owner"
    );
    let close = root.close_leaf();
    assert!(
        !close.invalidate_external(),
        "the close leaf went terminally closed: even the external route no-ops"
    );
    // THE distinction: the owner's terminal delivery is not the app's quit.
    assert!(
        !rig.shell.quitting(),
        "owner loss never begins the app's quit"
    );
    assert!(
        slot.strong().is_some(),
        "the slot still holds the root: only an exit detaches"
    );
    recovery.terminal();
}

/// A dropped root leaves every retained callback harmless: the hook, the
/// action sink and the exit detach all upgrade-fail and no-op — no
/// panic, no Arc-count claims, just the honest nothing.
#[test]
fn a_dropped_root_leaves_retained_callbacks_harmless() {
    let app = mock_app();
    let (slot, root) = root_rig(&app);
    let hook = owner_terminal_hook(Arc::downgrade(&root));
    let weak_root = Arc::downgrade(&root);
    let weak_slot: WeakSlot<tauri::test::MockRuntime> = slot.weaken();
    let sink = tray_action_sink(
        weak_root.clone(),
        dispatch_of(&Arc::new(RecordedDispatch::default())),
    );
    drop(root);
    drop(slot);
    assert!(weak_root.upgrade().is_none(), "the weak root is gone");
    hook();
    sink(TrayAction::Open);
    on_exit(&weak_slot);
}

/// The guarded actions re-read the CURRENT facts at their main-thread
/// commit: Lock samples the machine now and uses the existing lock_now
/// (an already-locked sample refuses honestly and touches nothing);
/// Quit rides the existing quit flow; a terminal root no-ops at
/// dispatch. Open runs the existing reveal path — over a windowless
/// mock app it is an honest no-op, and nothing claims visibility.
#[test]
fn guarded_actions_reflect_the_current_facts_at_the_commit() {
    let rig = rig();
    let app = mock_app();
    let (slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    let recorded = Arc::new(RecordedDispatch::default());
    let sink = tray_action_sink(Arc::downgrade(&root), dispatch_of(&recorded));
    let _ = &slot;

    assert_eq!(
        rig.shell.manual_lock_availability(),
        crate::lock::LockAvailability::Eligible,
        "the rig's born-unlocked machine with fake auth is eligible"
    );
    sink(TrayAction::Open);
    sink(TrayAction::Lock);
    assert_eq!(recorded.queued(), 2, "Open and Lock are queued before Quit");
    assert!(!rig.shell.quitting(), "nothing quit before the jobs run");

    // Run Open and Lock first. Quit is not queued until the second
    // Lock has genuinely reached its AlreadyLocked refusal.
    assert!(recorded.run_one(), "the Open job runs FIRST");
    assert!(
        !rig.shell.quitting(),
        "the first run was the Open job: no quit has begun"
    );
    assert_eq!(
        rig.shell.manual_lock_availability(),
        crate::lock::LockAvailability::Eligible,
        "Open did not execute the queued Lock"
    );
    assert!(recorded.run_one(), "the Lock job runs SECOND");
    assert_eq!(
        rig.shell.manual_lock_availability(),
        crate::lock::LockAvailability::AlreadyLocked,
        "the tray Lock locked the machine"
    );
    assert_eq!(
        recorded.ran_order(),
        [0, 1],
        "the run order is the dispatch order"
    );
    // A second Lock while locked: the CURRENT fact refuses (the honest
    // AlreadyLocked word), the machine stays exactly as it is.
    sink(TrayAction::Lock);
    assert!(
        recorded.run_one(),
        "the refused Lock job still runs to its guard"
    );
    assert_eq!(
        rig.shell.manual_lock_availability(),
        crate::lock::LockAvailability::AlreadyLocked,
        "the lock state is untouched by the refused lock"
    );
    assert_eq!(recorded.ran_order(), [0, 1, 2], "still the dispatch order");
    assert!(!rig.shell.quitting(), "the refused Lock did not run Quit");
    assert!(!rig.shell.drained(), "no quit drain has started");

    // Quit: the existing quit flow — begin_quit's once-guard absorbs
    // repeats; the drain observes honestly and never waits unboundedly.
    sink(TrayAction::Quit);
    assert!(recorded.run_one(), "the Quit job runs LAST");
    assert_eq!(
        recorded.ran_order(),
        [0, 1, 2, 3],
        "the whole sequence ran in the dispatched order"
    );
    within("the quit flow", || rig.shell.quitting());
    within("the drain", || rig.shell.drained());

    // Direct hook invocation checks dispatch admission here. The separate
    // stale-Quit fixture below drives the notifier's terminal delivery.
    owner_terminal_hook(Arc::downgrade(&root))();
    sink(TrayAction::Open);
    assert_eq!(recorded.queued(), 0, "the terminal root no-ops at dispatch");
}

/// The exit detach: the weak slot handle upgrades while the frame is
/// alive, detaches the root, marks the terminal fact, closes the close
/// admission terminally, requests the independent TrayStop and stops
/// recovery — before the shell's own disposal (which the caller runs).
#[test]
fn the_exit_detach_stops_native_work_before_disposal() {
    let rig = rig();
    let app = mock_app();
    let (slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    start_recovery(&root).expect("recovery starts first");
    let weak_slot: WeakSlot<tauri::test::MockRuntime> = slot.weaken();
    let recovery = root.recovery().expect("recovery was started");
    assert!(recovery.request(), "a demand arms before the exit");
    assert!(
        rig.shell.tray_wake().admission_open(),
        "the tray leaf is open before the exit"
    );
    on_exit(&weak_slot);
    assert!(root.is_terminal(), "the exit marks the terminal fact");
    assert!(
        !rig.shell.tray_wake().admission_open(),
        "the independent TrayStop was requested"
    );
    assert!(!recovery.request(), "the recovery actor went terminal");
    assert!(
        !root.close_leaf().invalidate_external(),
        "the close leaf is terminally closed"
    );
    assert!(slot.strong().is_none(), "the root was detached");
    // A second exit is an honest nothing.
    on_exit(&weak_slot);
    recovery.terminal();
}

/// One bounded exit observation on a never-started delivery is the
/// honest `NoThread::NeverStarted` completion; the observation never
/// joins and never claims native or TLS completion.
#[test]
fn an_exit_observation_of_a_never_started_delivery_is_honest() {
    let rig = rig();
    let observation = rig.shell.tray_observe_exit(Duration::from_millis(300));
    match observation {
        app::TrayExitObservation::Observed(crate::tray::runner::Completion::NoThread(
            crate::tray::runner::NoThread::NeverStarted,
        )) => {}
        other => panic!("the honest never-started observation, got {other:?}"),
    }
}

/// A QUEUED Quit that only reaches the main thread after the
/// owner-terminal fact observes that fact and no-ops: begin_quit's
/// once-guard controls a REPEAT quit, never a native action's admission —
/// OwnerGone must not become QuitRequested through a stale tray callback
/// (correction ac2e9a96). The queued job runs, its guard fires, and the
/// app's own quit flow never begins.
#[test]
fn a_stale_queued_quit_never_becomes_a_quit_after_the_owner_terminal() {
    let rig = rig();
    let app = mock_app();
    let (_slot, root) = root_rig(&app);
    root.bind_shell(&rig.shell).expect("the shell binds once");
    establish_rig_notifier(&rig.shell, rig._dir.path());
    rig.shell
        .notifier
        .bind_terminal(owner_terminal_hook(Arc::downgrade(&root)))
        .expect("the owner-terminal hook binds once");
    let recorded = Arc::new(RecordedDispatch::default());
    let sink = tray_action_sink(Arc::downgrade(&root), dispatch_of(&recorded));
    sink(TrayAction::Quit);
    assert_eq!(
        recorded.queued(),
        1,
        "the Quit dispatches while the root lives"
    );
    // End the actual owned notifier while the already-admitted Quit is
    // still queued; its registered terminal hook closes native admission.
    rig.shell.notifier.quit();
    within("the queued Quit's owner-terminal delivery", || {
        root.is_terminal() && !rig.shell.tray_wake().admission_open()
    });
    assert!(
        !rig.shell.tray_wake().admission_open(),
        "the hook requested the independent TrayStop"
    );
    assert!(recorded.run_one(), "the queued Quit job runs to its guard");
    assert!(
        !rig.shell.quitting(),
        "the stale queued Quit never began the app's quit"
    );
    assert!(!rig.shell.drained(), "the quit drain never ran");
    sink(TrayAction::Quit);
    assert_eq!(
        recorded.queued(),
        0,
        "no fresh Quit dispatches after the terminal fact either"
    );
}
