// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-954's activation fixtures: the production binder
//! ([`start_close_flow`](crate::native_ui::start_close_flow) and its
//! inner `bind_close_flow_once`), the REAL close-event entry
//! ([`main_window_close_event`](crate::app::main_window_close_event)),
//! the capacity-one close-Quit reservation and the ready/unready
//! leaf gates — all over a mock-runtime app, a real [`Shell`], the
//! real close leaf the shell shares with the native root, the REAL
//! recovery actor, an installed seam and the REAL coordinator
//! executor. No desktop app, bus, store of the user, authentication
//! service, host resource or network; every wait is bounded (a timeout
//! is an observed failure, never a pass). Mock/native rendered
//! visibility stays unproven here and everywhere below.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::{Context, PathSource};
use apprafter_desktop_ipc::{Settings, TrayCapability};
use tauri::Manager;

use super::{bind_close_flow_once, start_close_flow, CloseFlowRefusal};
use crate::app::{self, Shell, ShellCell, ShellExtras};
use crate::auth::FakeAuthenticator;
use crate::env::ToolSearchPath;
use crate::native_close::NativeCloseDeps;
use crate::native_ui::{start_recovery, NativeUiRoot, RootSlot};
use crate::ops::test_clock::ManualClock;
use crate::settings::SettingsStore;
use crate::tray::close_core::policy::runtime::{AskReceipt, CloseCoordinator, ContinueReceipt};
use crate::tray::close_core::CloseCore;
use crate::tray::delivery::HintSink;
use crate::tray::policy::{Ownership, Permit, Policy, PreflightFact, ProofFact, SpawnPermit};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};
use crate::tray::refresh_presenter::Emblem;
use crate::window::MAIN;

const T0: u64 = 1_700_000_000_000;

/// One bounded real-time wait; a timeout is an observed failure.
fn within(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Retains a REAL exclusive notifier service in the rig shell's runtime
/// the way the establish loop does, so `tray_owner()` answers with an
/// actual Primary lease. No runtime thread ever starts.
fn establish_rig_notifier(shell: &Shell, root: &std::path::Path) {
    let app_data = root.join("notifier");
    std::fs::create_dir_all(&app_data).expect("the fixture's notifier root");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&app_data, std::fs::Permissions::from_mode(0o700))
            .expect("the fixture's notifier root permissions");
    }
    let key_bytes = crate::env::config_store_identifier(root).expect("the root resolves");
    let key = crate::notifier::inbox::StoreKey::from_bytes(&key_bytes).expect("a declared key");
    let service = crate::notifier::service::NotifierService::open(&app_data, key)
        .expect("the fixture service opens");
    shell.notifier.retain_service_for_test(Arc::new(service));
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
    let reply = policy.proof(ticket, ProofFact::Proved);
    reply
        .permit
        .expect("a fresh close check's proved fact delivers the permit")
}

/// The scripted seam installed in the shell's REAL delivery: the
/// production adapter fetches it through the shell's tray handle
/// exactly as it fetches the Linux controller's seam.
struct ActivationSeam {
    checks: Mutex<Vec<CloseCheck>>,
    admits_calls: AtomicUsize,
}

impl ActivationSeam {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            checks: Mutex::new(Vec::new()),
            admits_calls: AtomicUsize::new(0),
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

    fn admits_calls(&self) -> usize {
        self.admits_calls.load(SeqCst)
    }
}

impl NativeSeam for ActivationSeam {
    fn set_presentation(&self, _presentation: crate::tray::contract::Presentation) {}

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
        self.admits_calls.fetch_add(1, SeqCst);
        true
    }

    fn stop_request(&self) {}
}

/// One activation rig: the owned store, the real shell over an
/// explicitly chosen close leaf, the published root sharing that EXACT
/// leaf, the installed seam, and — when asked — the window and the
/// real recovery actor. The coordinator is NOT bound here: the binder
/// fixtures bind it through the production entry.
struct Rig {
    _dir: tempfile::TempDir,
    #[allow(dead_code)]
    clock: Arc<ManualClock>,
    store_root: std::path::PathBuf,
    slot: RootSlot<tauri::test::MockRuntime>,
    cell: ShellCell,
    app: tauri::App<tauri::test::MockRuntime>,
    shell: Arc<Shell>,
    root: Arc<NativeUiRoot<tauri::test::MockRuntime>>,
    seam: Arc<ActivationSeam>,
    #[allow(dead_code)]
    window: Option<tauri::WebviewWindow<tauri::test::MockRuntime>>,
}

impl Rig {
    /// `leaf` selects the gate state: [`CloseCore::ready_fixture`] for
    /// the opted-in real transitions, [`CloseCore::new`] for the
    /// closed gates.
    fn new(leaf: Arc<CloseCore>, with_window: bool) -> Self {
        let dir = tempfile::tempdir().expect("the rig dir");
        let store_root = dir.path().join("store");
        std::fs::create_dir_all(&store_root).expect("the fixture store root");
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store
            .set(Settings {
                lock_on_start: false,
                ..Settings::default()
            })
            .expect("the rig's own settings save");
        let cell = ShellCell::default();
        let app = app::builder(tauri::test::mock_builder(), cell.clone())
            .build(tauri::generate_context!(test = true))
            .expect("the mock app builds");
        app.manage(crate::window_visibility::Support::new(false));
        let slot = RootSlot::new();
        let root = NativeUiRoot::new(app.handle().clone(), leaf);
        slot.publish(Arc::clone(&root))
            .expect("the root publishes once");
        let shell = Shell::new_with(
            store,
            Arc::new(FakeAuthenticator::new()),
            clock.clone(),
            Context::for_desktop(store_root.clone(), "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras {
                close_leaf: Some(root.close_leaf()),
                ..ShellExtras::default()
            },
            |_| {},
        );
        root.bind_shell(&shell).expect("the shell binds once");
        assert!(
            Arc::ptr_eq(&root.close_leaf(), &shell.close_leaf()),
            "the rig shares ONE close leaf between the root and the shell"
        );
        app::install(&app, &cell, Arc::clone(&shell)).expect("the shell installs");
        let window = with_window
            .then(|| {
                tauri::WebviewWindowBuilder::new(&app, MAIN, tauri::WebviewUrl::default())
                    .build()
                    .expect("the fixture window builds")
            })
            .into_iter()
            .next();
        establish_rig_notifier(&shell, &store_root);
        start_recovery(&root).expect("the real recovery actor starts");
        let seam = ActivationSeam::new();
        let emblem = Emblem::new(4, 4, vec![0x22; 64]).expect("a valid fixture emblem");
        let hint: HintSink = Arc::new(|| {});
        shell
            .tray_handle()
            .install(&(Arc::clone(&seam) as Arc<dyn NativeSeam>), emblem, &hint)
            .expect("the fixture's own install publishes the seam");
        Self {
            _dir: dir,
            clock,
            store_root,
            slot,
            cell,
            app,
            shell,
            root,
            seam,
            window,
        }
    }

    fn new_ready(with_window: bool) -> Self {
        Self::new(CloseCore::ready_fixture(), with_window)
    }

    fn new_unready(with_window: bool) -> Self {
        Self::new(CloseCore::new(), with_window)
    }

    fn slot(&self) -> &RootSlot<tauri::test::MockRuntime> {
        &self.slot
    }
}

/// Binds through the PRODUCTION entry and waits for the binding to
/// land on the shell.
fn bind_via_production(rig: &Rig) -> Arc<CloseCoordinator> {
    start_close_flow(rig.slot(), &rig.shell).expect("the binder binds on an established owner");
    within("the production binder bound the coordinator", || {
        rig.shell.close_coordinator().is_some()
    });
    let coordinator = rig
        .shell
        .close_coordinator()
        .expect("the binding is published");
    assert!(
        coordinator.shares_core(&rig.root.close_leaf()),
        "the bound coordinator drives the shell's ONE shared leaf"
    );
    coordinator
}

/// The full close to the first Notice over the bound coordinator (one
/// proved check queued by the caller for Proof1).
fn close_to_notice(rig: &Rig) -> crate::tray::close_core::NoticeToken {
    rig.seam.queue_current_proved();
    let coordinator = Arc::clone(rig.shell.close_coordinator().as_ref().expect("bound"));
    assert_eq!(coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached by the leaf", || {
        coordinator.current_notice().is_some()
    });
    coordinator.current_notice().expect("the notice token")
}

/// The production binder binds after the ACTUAL primary owner exists,
/// shares the ONE leaf, one-shot-starts, and the reservation is spent.
#[test]
fn binder_binds_after_the_primary_owner_and_starts_once() {
    let rig = Rig::new_ready(false);
    let coordinator = bind_via_production(&rig);
    assert!(
        coordinator.shares_core(&rig.root.close_leaf()),
        "the bound coordinator drives the shell's ONE shared leaf"
    );
    // A second production attempt loses the reservation — synchronously.
    assert_eq!(
        start_close_flow(rig.slot(), &rig.shell),
        Err(CloseFlowRefusal::ReservationLost),
        "the one Shell-lifetime reservation is spent by the first attempt"
    );
    // The retained owner is LIVE: the proof's commit gates would quit on
    // a dead owner; the minted Notice proves the lease is real.
    let token = close_to_notice(&rig);
    assert!(
        token.request_id() > 0,
        "a real, never-zero request id was minted"
    );
    assert!(!rig.shell.quitting());
    assert!(coordinator.cancel(token), "the notice cancels cleanly");
}

/// The wrapper retries a Pending owner with bounded observations until
/// the service is retained — and the Shell-lifetime reservation is
/// spent by the FIRST attempt alone, before the owner even exists.
#[test]
fn binder_retries_a_pending_owner_and_reserves_exactly_once() {
    let rig = Rig::new_ready(false);
    // Drop the rig's established lease first: the acquisition must see
    // Pending while the binder thread is inside its budget.
    rig.shell.notifier.release_service_for_test();
    start_close_flow(rig.slot(), &rig.shell).expect("the wrapper spawns its one binder thread");
    assert_eq!(
        start_close_flow(rig.slot(), &rig.shell),
        Err(CloseFlowRefusal::ReservationLost),
        "the reservation is spent while the first binder is still retrying"
    );
    // The owner arrives while the binder is still inside its budget: a
    // fresh open (the old lease was released, so the lock is not busy).
    std::thread::sleep(Duration::from_millis(120));
    establish_rig_notifier(&rig.shell, &rig.store_root);
    within(
        "the retrying binder bound after the owner was retained",
        || rig.shell.close_coordinator().is_some(),
    );
    assert!(!rig.shell.quitting());
}

/// The inner binder refuses typed at an already-expired deadline with
/// only Pending answers, and nothing is bound.
#[test]
fn binder_refuses_an_owner_still_pending_at_the_deadline() {
    let rig = Rig::new_ready(false);
    // Drop the rig's established lease: only Pending answers now.
    rig.shell.notifier.release_service_for_test();
    let refusal = bind_close_flow_once(
        Arc::downgrade(&rig.root),
        Arc::downgrade(&rig.shell),
        Instant::now(),
        Duration::ZERO,
        &mut |_| {},
        &Instant::now,
    )
    .expect_err("only Pending answers an expired deadline");
    assert_eq!(refusal, CloseFlowRefusal::OwnerPending);
    assert!(
        rig.shell.close_coordinator().is_none(),
        "a refused bind never publishes a coordinator"
    );
    assert!(!rig.shell.quitting());
}

/// Typed terminal refusals: an ended owner, and a terminal root.
#[test]
fn binder_refuses_an_ended_owner_and_a_terminal_root() {
    let rig = Rig::new_ready(false);
    rig.shell.notifier.quit();
    let refusal = bind_close_flow_once(
        Arc::downgrade(&rig.root),
        Arc::downgrade(&rig.shell),
        Instant::now() + Duration::from_secs(1),
        Duration::ZERO,
        &mut |_| {},
        &Instant::now,
    )
    .expect_err("an ended owner stops the acquisition immediately");
    assert_eq!(refusal, CloseFlowRefusal::OwnerEnded);
    assert!(rig.shell.close_coordinator().is_none());

    let rig = Rig::new_ready(false);
    rig.root.mark_terminal();
    let refusal = bind_close_flow_once(
        Arc::downgrade(&rig.root),
        Arc::downgrade(&rig.shell),
        Instant::now() + Duration::from_secs(1),
        Duration::ZERO,
        &mut |_| {},
        &Instant::now,
    )
    .expect_err("a terminal root refuses before any acquisition");
    assert_eq!(refusal, CloseFlowRefusal::RootTerminal);
    assert!(rig.shell.close_coordinator().is_none());
}

/// The binder fails closed without the real recovery handle, even with
/// the owner established — the production order (recovery before the
/// binder) is enforced, never half-wired around.
#[test]
fn binder_refuses_without_the_real_recovery_handle() {
    let dir = tempfile::tempdir().expect("the rig dir");
    let store_root = dir.path().join("store");
    std::fs::create_dir_all(&store_root).expect("the fixture store root");
    let clock = Arc::new(ManualClock::at(T0));
    let store = SettingsStore::load(dir.path(), &*clock);
    store
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .expect("the rig's own settings save");
    let cell = ShellCell::default();
    let app = app::builder(tauri::test::mock_builder(), cell.clone())
        .build(tauri::generate_context!(test = true))
        .expect("the mock app builds");
    app.manage(crate::window_visibility::Support::new(false));
    let slot = RootSlot::new();
    let root = NativeUiRoot::new(app.handle().clone(), CloseCore::ready_fixture());
    slot.publish(Arc::clone(&root)).expect("the root publishes");
    let shell = Shell::new_with(
        store,
        Arc::new(FakeAuthenticator::new()),
        clock,
        Context::for_desktop(store_root.clone(), "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras {
            close_leaf: Some(root.close_leaf()),
            ..ShellExtras::default()
        },
        |_| {},
    );
    root.bind_shell(&shell).expect("the shell binds once");
    app::install(&app, &cell, Arc::clone(&shell)).expect("the shell installs");
    establish_rig_notifier(&shell, &store_root);
    // NO start_recovery here: the recovery handle is missing.
    let refusal = bind_close_flow_once(
        Arc::downgrade(&root),
        Arc::downgrade(&shell),
        Instant::now() + Duration::from_secs(1),
        Duration::ZERO,
        &mut |_| {},
        &Instant::now,
    )
    .expect_err("a missing recovery handle fails the bind closed");
    assert_eq!(refusal, CloseFlowRefusal::RecoveryMissing);
    assert!(shell.close_coordinator().is_none());
}

/// The wrapper refuses a quitting shell before anything is reserved.
#[test]
fn binder_refuses_once_the_quit_has_begun() {
    let rig = Rig::new_ready(false);
    app::quit(rig.app.handle(), &rig.shell);
    assert!(rig.shell.quitting());
    assert_eq!(
        start_close_flow(rig.slot(), &rig.shell),
        Err(CloseFlowRefusal::Quitting),
    );
    assert!(rig.shell.close_coordinator().is_none());
}

/// An owner lost AFTER the bind fails closed: the retained lease's
/// liveness read drives the proof commit into the existing causal quit,
/// while the readiness registration stays intact until the quit's own
/// retirement.
#[test]
fn an_owner_lost_after_bind_fails_closed_to_the_quit() {
    let rig = Rig::new_ready(false);
    let coordinator = bind_via_production(&rig);
    // Close one: the notice mints (the owner lease is live).
    let token = close_to_notice(&rig);
    assert!(coordinator.cancel(token), "the first notice cancels");
    // The owner dies; the READY consumer registration survives it.
    rig.shell.notifier.quit();
    assert!(
        rig.root.close_leaf().consumer_ready(),
        "an owner loss alone does not retire the leaf"
    );
    // Close two: Proof1 commits against the dead lease → the causal
    // quit through the REAL adapter's quit route.
    rig.seam.queue_current_proved();
    assert_eq!(coordinator.ask(), AskReceipt::Submitted);
    within("the owner-loss proof quit the shell", || {
        rig.shell.quitting()
    });
    // The quit route retired the leaf synchronously at the reservation.
    assert!(!rig.root.close_leaf().consumer_ready());
    assert!(
        coordinator.current_notice().is_none(),
        "no notice could be minted for the dead-owner pipeline"
    );
    // The main admission never ran: Proof1's commit is the only permit
    // validation across both closes (close one's commit) plus close
    // two's commit — never a main-job sample.
    assert_eq!(
        rig.seam.admits_calls(),
        2,
        "proof commits only; the main admission never ran"
    );
}

/// A quit landing between the bind and the start: the production
/// construction sequence with the REAL quit injected in between — the
/// start refuses TerminalStopped, no actor spawns, no hook arms, and
/// the leaf is already terminally retired by the quit itself.
#[test]
fn a_quit_between_bind_and_start_terminally_refuses_the_start() {
    let rig = Rig::new_ready(false);
    // The binder's exact construction order, with the quit in between.
    let owner = rig
        .shell
        .notifier
        .tray_owner()
        .expect("the owner lease is established");
    let deps = NativeCloseDeps::with_owner(&rig.root, owner);
    let coordinator = CloseCoordinator::new(
        rig.root.close_leaf(),
        Arc::new(deps),
        Arc::new(Instant::now) as Arc<dyn Fn() -> Instant + Send + Sync>,
    );
    rig.shell
        .bind_close_coordinator(Some(Arc::clone(&coordinator)));
    // The REAL quit path: begin_quit retires the shared leaf terminally
    // (app.rs) and begins the drain.
    app::quit(rig.app.handle(), &rig.shell);
    assert!(rig.shell.quitting());
    // The start observes the terminal fact under the publication guard.
    assert!(
        matches!(
            coordinator.start(),
            Err(crate::tray::close_core::policy::runtime::CoordinatorStartRefusal::TerminalStopped)
        ),
        "the start refuses on the terminal leaf"
    );
    assert_eq!(coordinator.ask(), AskReceipt::NotRunning);
    assert!(coordinator.current_notice().is_none());
    assert_eq!(
        rig.seam.admits_calls(),
        0,
        "no proof ever ran: no actor was revived over the dead leaf"
    );
}

/// Many close events schedule EXACTLY ONE quit task; the shared leaf
/// retires synchronously at the reservation, BEFORE the held task runs;
/// and the task's actual run is the existing drained quit, once.
#[test]
fn many_closes_schedule_exactly_one_quit_task_and_retire_the_leaf_first() {
    let rig = Rig::new_ready(false);
    rig.shell.hold_close_quit_tasks(true);
    // No coordinator bound: every close event takes the unbound fallback.
    for _ in 0..5 {
        app::main_close_requested(rig.app.handle(), &rig.shell);
    }
    assert!(
        !rig.shell.quitting(),
        "the held task has not run: the reservation only scheduled it"
    );
    assert!(
        !rig.root.close_leaf().consumer_ready(),
        "the leaf retired SYNCHRONOUSLY at the reservation, before the task"
    );
    let task = rig
        .shell
        .take_held_close_quit_task()
        .expect("exactly one quit task was scheduled");
    // A later close event cannot schedule another task.
    app::main_close_requested(rig.app.handle(), &rig.shell);
    assert!(
        rig.shell.take_held_close_quit_task().is_none(),
        "the capacity-one reservation admits no second task"
    );
    // Running the one task is the existing quit with its normal drain.
    task();
    within("the drained quit ran once", || rig.shell.drained());
    assert!(rig.shell.quitting());
}

/// A controlled spawn refusal runs the NORMAL quit exactly once,
/// inline, with the task closure consumed by the failed spawn — the
/// independent fallback's handles.
#[test]
fn a_refused_close_quit_spawn_runs_the_normal_quit_once() {
    let rig = Rig::new_ready(false);
    rig.shell.refuse_close_quit_spawn(true);
    app::main_close_requested(rig.app.handle(), &rig.shell);
    assert!(
        rig.shell.quitting(),
        "the degraded fallback ran the existing quit inline"
    );
    assert!(
        rig.shell.take_held_close_quit_task().is_none(),
        "the refused spawn left nothing held"
    );
    assert!(!rig.root.close_leaf().consumer_ready());
    // A second close event is a reservation no-op: the quit ran once.
    app::main_close_requested(rig.app.handle(), &rig.shell);
    within("the drain completed exactly once", || rig.shell.drained());
}

/// An install before the close: the REAL event entry prevents, sees
/// the installed shell, and runs the normal admission — the pending
/// fact stays unset.
#[test]
fn an_install_before_the_close_handles_the_close_normally() {
    let rig = Rig::new_ready(true);
    let coordinator = bind_via_production(&rig);
    rig.seam.queue_current_proved();
    let prevented = Arc::new(AtomicBool::new(false));
    let prevented_for_closure = Arc::clone(&prevented);
    app::main_window_close_event(rig.app.handle(), &rig.cell, move || {
        prevented_for_closure.store(true, SeqCst)
    });
    assert!(prevented.load(SeqCst), "the event prevented synchronously");
    assert!(
        !rig.cell.pending_close_quit_is_set(),
        "an installed shell leaves no pending startup-close fact"
    );
    within("the close was admitted to the coordinator", || {
        coordinator.current_notice().is_some()
    });
    assert!(!rig.shell.quitting());
    assert!(
        rig.app.get_webview_window(MAIN).is_some(),
        "the window was not destroyed by its own close"
    );
}

/// A close on an unready leaf quits through the leaf's own grant and
/// TERMINALLY retires it: no notice, no hide, and the drain exactly
/// once across repeated events.
#[test]
fn a_close_on_an_unready_leaf_quits_and_terminally_retires_the_leaf() {
    let rig = Rig::new_unready(false);
    let coordinator = bind_via_production(&rig);
    assert!(
        !rig.root.close_leaf().consumer_ready(),
        "the fresh rig's gates are closed"
    );
    app::main_close_requested(rig.app.handle(), &rig.shell);
    within("the unready close quit through the leaf grant", || {
        rig.shell.quitting()
    });
    assert!(coordinator.current_notice().is_none());
    assert!(
        !rig.root.close_leaf().consumer_ready(),
        "the quit retired the leaf terminally"
    );
    // A repeated event: the reservation and begin_quit both absorb it.
    app::main_close_requested(rig.app.handle(), &rig.shell);
    within("the drain completed", || rig.shell.drained());
}

/// A reload retires the readiness generation; a FRESH registration
/// through the REAL readiness IPC re-opens admission; the fresh close
/// then runs the whole close-to-tray path without any quit.
#[test]
fn a_fresh_registration_after_a_reload_admits_a_fresh_close_without_quit() {
    let rig = Rig::new_ready(true);
    let coordinator = bind_via_production(&rig);
    // The MAIN page reloads: the readiness generation retires
    // synchronously — the ready consumer of the old generation is gone
    // (the retirement answers pipeline_killed=false here: no close was
    // ever admitted in this rig; the readiness flip is the fact).
    assert!(rig.root.close_leaf().consumer_ready());
    let _ = app::page_load_started(&rig.shell, MAIN);
    assert!(!rig.root.close_leaf().consumer_ready());
    // The fresh page registers through the REAL readiness commands.
    let registration = crate::tray_commands::prepare(rig.app.handle(), &rig.shell)
        .expect("the fresh registration prepares");
    crate::tray_commands::ready(&rig.shell, registration.0)
        .expect("the fresh registration readies");
    assert!(rig.root.close_leaf().consumer_ready());
    // The fresh close: proof → unseen Notice → the REAL settings write
    // → Proof2 → the main job → the guarded hide. No quit anywhere.
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(coordinator.ask(), AskReceipt::Submitted);
    within("the fresh notice was minted", || {
        coordinator.current_notice().is_some()
    });
    let token = coordinator.current_notice().expect("the fresh token");
    assert_eq!(
        coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the REAL settings write landed", || {
        rig.shell.settings.close_to_tray_notice_seen()
    });
    within("the dispatched main job admitted", || {
        rig.seam.admits_calls() >= 3
    });
    assert!(!rig.shell.quitting());
    assert!(rig.app.get_webview_window(MAIN).is_some());
}
