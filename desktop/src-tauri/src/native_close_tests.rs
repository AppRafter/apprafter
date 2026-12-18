// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-950's production-adapter fixtures: the REAL
//! [`NativeCloseDeps`] over a mock-runtime root, a real Shell with fake
//! authentication, a real owned [`SettingsStore`], a real installed
//! seam in the shell's delivery handle, the REAL recovery actor and the
//! REAL coordinator executor. The dispatched main job runs inline on
//! the mock runtime, so the whole path — proof, real settings write off
//! main, real recovery-pending samples, guarded hide — is exercised
//! with actual effects and no desktop app, bus, authentication service,
//! host resource or network. Every wait is bounded (a timeout is an
//! observed failure, never a pass).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::settings::TrayCloseSettings;
use apprafter_desktop_ipc::{Settings, TrayCapability, WINDOW_VISIBILITY};
use tauri::{Listener, Runtime};
use zeroize::Zeroizing;

use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
use apprafter_core::{Context, PathSource};

use super::NativeCloseDeps;
use crate::app::{self, Shell, ShellCell, ShellExtras};
use crate::auth::{FakeAuthenticator, NoAuthenticator};
use crate::env::ToolSearchPath;
use crate::native_ui::{start_recovery, NativeUiRoot, RootSlot};
use crate::native_ui::{MainDispatchRefused, MainThreadJob};
use crate::notifier::service::NotifierService;
use crate::ops::test_clock::ManualClock;
use crate::ops::Clock;
use crate::settings::SettingsStore;
use crate::tray::close_core::policy::persist::WriteResult;
use crate::tray::close_core::policy::runtime::{
    AskReceipt, CloseCoordinator, CloseEffects, ContinueReceipt, ProofFuture,
};
use crate::tray::close_core::policy::QuitGrant;
use crate::tray::contract::Presentation;
use crate::tray::delivery::HintSink;
use crate::tray::policy::{Ownership, Permit, Policy, PreflightFact, ProofFact, SpawnPermit};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};
use crate::tray::recovery::{DispatchRefused, Job as RecoveryJob, RecoveryActor, RecoveryHandle};
use crate::tray::refresh_presenter::Emblem;
use crate::window::MAIN;

const T0: u64 = 1_700_000_000_000;

/// Retains a REAL exclusive notifier service in the rig shell's runtime
/// the way the establish loop does — the acquisition's honest `Ok`
/// lease over an owned root, so the adapter's retained owner exists and
/// `tray_owner()` succeeds. No runtime thread ever starts.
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

struct ControlledClock {
    instant: Mutex<Instant>,
    /// The ACTUAL wait condvar: handed to the recovery actor's park, so
    /// an advance notifies the very condvar the actor waits on (v5).
    wake: Arc<Condvar>,
}

impl ControlledClock {
    fn new() -> Arc<Self> {
        let wake = Arc::new(Condvar::new());
        Arc::new(Self {
            instant: Mutex::new(Instant::now()),
            wake,
        })
    }

    fn now(&self) -> Instant {
        *self.instant.lock().expect("the controlled clock")
    }

    fn advance(&self, by: Duration) {
        let mut instant = self.instant.lock().expect("the controlled clock");
        *instant += by;
        self.wake.notify_all();
    }
}

/// The completion observation wrapper (correction v3): FORWARDS every
/// fact and effect to the REAL [`NativeCloseDeps`] and signals only
/// AFTER the real adapter's hide call RETURNS — invocation and
/// completion are distinguished, and neither is claimed as rendered
/// mock/native visibility.
struct ObservedCloseDeps<R: Runtime> {
    inner: NativeCloseDeps<R>,
    hide_started: Arc<AtomicUsize>,
    hide_completed: Arc<AtomicUsize>,
    hide_ok: Arc<AtomicUsize>,
}

impl<R: Runtime> CloseEffects for ObservedCloseDeps<R> {
    fn settings(&self) -> TrayCloseSettings {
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
        self.hide_started.fetch_add(1, SeqCst);
        let result = self.inner.hide();
        // Signalled only AFTER the real adapter's hide call completed.
        self.hide_completed.fetch_add(1, SeqCst);
        // A SUCCESSFUL hide is counted separately: a completed Err is a
        // completed call, never a completed hide.
        if result.is_ok() {
            self.hide_ok.fetch_add(1, SeqCst);
        }
        result
    }

    fn request_recovery(&self) {
        self.inner.request_recovery()
    }

    fn arm_recovery_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.inner.arm_recovery_wake(wake)
    }

    fn acknowledge_notice(&self) -> WriteResult {
        self.inner.acknowledge_notice()
    }

    fn quit(&self, grant: QuitGrant) {
        self.inner.quit(grant)
    }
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
/// production adapter fetches it through
/// [`Shell::tray_handle`](crate::app::Shell::tray_handle) exactly as it
/// will fetch the Linux controller's seam.
struct InstalledSeam {
    checks: Mutex<Vec<CloseCheck>>,
    admits_result: AtomicBool,
    admits_calls: AtomicUsize,
}

impl InstalledSeam {
    fn new(admits: bool) -> Arc<Self> {
        Arc::new(Self {
            checks: Mutex::new(Vec::new()),
            admits_result: std::sync::atomic::AtomicBool::new(admits),
            admits_calls: std::sync::atomic::AtomicUsize::new(0),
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
        self.admits_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.admits_result.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn stop_request(&self) {}
}

/// One controllable monotonic instant with its own condvar: a fixture
/// actor (the REAL recovery actor) fires attempts only when THIS clock
/// advances, and the advance notifies the same condvar the actor's
/// park waits on — no real-time scheduling races.
/// One fixture rig: the owned store, the real shell, the published
/// root, the installed seam, the started recovery actor and the bound,
/// STARTED coordinator over the production adapter.
struct Rig {
    _dir: tempfile::TempDir,
    clock: Arc<ManualClock>,
    _slot: RootSlot<tauri::test::MockRuntime>,
    app: tauri::App<tauri::test::MockRuntime>,
    shell: Arc<Shell>,
    root: Arc<NativeUiRoot<tauri::test::MockRuntime>>,
    seam: Arc<InstalledSeam>,
    coordinator: Arc<CloseCoordinator>,
    window: Option<tauri::WebviewWindow<tauri::test::MockRuntime>>,
    #[allow(dead_code)]
    hide_completed: Arc<AtomicUsize>,
    hide_ok: Arc<AtomicUsize>,
    /// The REAL store-change notice counter, wired as the shell's
    /// `on_store_change` extra: the poll's publication is observable
    /// (the production `run` wires the emit; the rig wires the count).
    store_changes: Arc<AtomicUsize>,
}

/// Which recovery actor the rig binds into the root before the
/// production adapter captures `root.recovery()`.
enum RecoverySetup {
    /// No recovery actor: `pending()` fails closed.
    None,
    /// The production `start_recovery` wiring.
    Production,
    /// An ALREADY-STARTED real actor's handle (owned fixtures).
    Scripted(RecoveryHandle),
}

impl Rig {
    /// The observed REAL adapter hide completions (not mock visibility).
    #[allow(dead_code)]
    fn hide_completed(&self) -> usize {
        self.hide_completed.load(SeqCst)
    }

    /// The observed REAL adapter hide SUCCESSES (Ok results only).
    fn hide_ok(&self) -> usize {
        self.hide_ok.load(SeqCst)
    }
}

impl Rig {
    fn new(store_seen: bool, with_recovery: bool) -> Self {
        Self::build(
            store_seen,
            with_recovery,
            true,
            |_| None,
            Arc::new(FakeAuthenticator::new()) as Arc<dyn crate::auth::Authenticator>,
        )
        .0
    }

    /// A rig whose mock app has NO main window: the real recovery
    /// actor's attempts fail deterministically, so a demand stays
    /// retained (no successful completion can consume it mid-assert).
    fn new_without_window(store_seen: bool, with_recovery: bool) -> Self {
        Self::build(
            store_seen,
            with_recovery,
            false,
            |_| None,
            Arc::new(FakeAuthenticator::new()) as Arc<dyn crate::auth::Authenticator>,
        )
        .0
    }

    /// A rig over a REAL protected store: the app starts locked (the
    /// authenticator is unavailable on a protected store) and a real
    /// password unlock holds the REAL key. The returned store answers
    /// presence/identity checks only — recovery material is never
    /// printed.
    fn new_protected(with_recovery: bool, with_window: bool) -> (Self, LockedTestStore) {
        let (rig, made) = Self::build(
            false,
            with_recovery,
            with_window,
            |root| Some(locked_store(root, &[])),
            Arc::new(NoAuthenticator),
        );
        let store = made.expect("the protected rig made its store");
        (rig, store)
    }

    fn build(
        store_seen: bool,
        with_recovery: bool,
        with_window: bool,
        prepare: impl FnOnce(&std::path::Path) -> Option<LockedTestStore>,
        auth: Arc<dyn crate::auth::Authenticator>,
    ) -> (Self, Option<LockedTestStore>) {
        Self::build_with(
            store_seen,
            if with_recovery {
                RecoverySetup::Production
            } else {
                RecoverySetup::None
            },
            with_window,
            prepare,
            auth,
            None,
        )
    }

    /// The full builder with an INJECTED coordinator clock: `recovery`
    /// decides which recovery actor binds into the root BEFORE the
    /// production adapter captures `root.recovery()`, so EXACTLY ONE
    /// coordinator exists for the leaf and its adapter reads the REAL
    /// handle.
    #[allow(clippy::too_many_arguments)]
    fn build_with(
        store_seen: bool,
        recovery: RecoverySetup,
        with_window: bool,
        prepare: impl FnOnce(&std::path::Path) -> Option<LockedTestStore>,
        auth: Arc<dyn crate::auth::Authenticator>,
        now: Option<Arc<dyn Fn() -> std::time::Instant + Send + Sync>>,
    ) -> (Self, Option<LockedTestStore>) {
        let dir = tempfile::tempdir().expect("the rig dir");
        let root = dir.path().join("store");
        std::fs::create_dir_all(&root).expect("the fixture store root");
        let made = prepare(&root);
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store
            .set(Settings {
                lock_on_start: false,
                ..Settings::default()
            })
            .expect("the rig's own settings save");
        if store_seen {
            store
                .acknowledge_close_to_tray_notice()
                .expect("the rig's own pre-acknowledgement");
        }
        // WI-953: the paired fixture's ONE close leaf — built first, injected into the
        // shell, owned by the root and driven by the coordinator — with an explicit
        // pointer-identity proof at the binding seam. No silent second leaf.
        let close_leaf = crate::tray::close_core::CloseCore::ready_fixture();
        let store_changes = Arc::new(AtomicUsize::new(0));
        let rig_store_changes = Arc::clone(&store_changes);
        let shell = Shell::new_with(
            store,
            auth,
            clock.clone(),
            Context::for_desktop(root, "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras {
                close_leaf: Some(Arc::clone(&close_leaf)),
                on_store_change: Box::new(move |_| {
                    rig_store_changes.fetch_add(1, SeqCst);
                }),
                ..ShellExtras::default()
            },
            |_| {},
        );
        let cell = ShellCell::default();
        let app = app::builder(tauri::test::mock_builder(), cell.clone())
            .build(tauri::generate_context!(test = true))
            .expect("the mock app builds");
        // The window-visibility producer's minimized support, managed
        // the way the production start manages it (the module's own
        // docs sanction a test's builder installing it): the REAL
        // recovery attempts ask it through MainWindowOps.
        use tauri::Manager;
        app.manage(crate::window_visibility::Support::new(false));
        let slot = RootSlot::new();
        let root = NativeUiRoot::new(app.handle().clone(), close_leaf);
        slot.publish(Arc::clone(&root))
            .expect("the root publishes once");
        root.bind_shell(&shell).expect("the shell binds once");
        assert!(
            Arc::ptr_eq(&root.close_leaf(), &shell.close_leaf()),
            "the paired fixture shares ONE close leaf (WI-953)"
        );
        assert!(
            root.close_leaf().consumer_ready(),
            "the fixture's consumer opted in through the real transitions"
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
        establish_rig_notifier(&shell, dir.path());
        match recovery {
            RecoverySetup::None => {}
            RecoverySetup::Production => {
                start_recovery(&root).expect("the real recovery actor starts");
            }
            RecoverySetup::Scripted(handle) => {
                root.set_recovery_for_test(handle)
                    .expect("the scripted real handle binds");
            }
        }
        let seam = InstalledSeam::new(true);
        let emblem = Emblem::new(4, 4, vec![0x22; 64]).expect("a valid fixture emblem");
        let hint: HintSink = Arc::new(|| {});
        shell
            .tray_handle()
            .install(&(Arc::clone(&seam) as Arc<dyn NativeSeam>), emblem, &hint)
            .expect("the fixture's own install publishes the seam");
        let inner_deps = NativeCloseDeps::new(&root);
        let hide_started = Arc::new(AtomicUsize::new(0));
        let hide_completed = Arc::new(AtomicUsize::new(0));
        let hide_ok = Arc::new(AtomicUsize::new(0));
        let deps = ObservedCloseDeps {
            inner: inner_deps,
            hide_started: Arc::clone(&hide_started),
            hide_completed: Arc::clone(&hide_completed),
            hide_ok: Arc::clone(&hide_ok),
        };
        let now: Arc<dyn Fn() -> std::time::Instant + Send + Sync> =
            now.unwrap_or_else(|| Arc::new(std::time::Instant::now));
        let coordinator = CloseCoordinator::new(root.close_leaf(), Arc::new(deps), now);
        shell.bind_close_coordinator(Some(Arc::clone(&coordinator)));
        coordinator.start().expect("the executor starts once");
        (
            Self {
                _dir: dir,
                clock,
                _slot: slot,
                app,
                shell,
                root,
                seam,
                coordinator,
                window,
                hide_completed,
                hide_ok,
                store_changes,
            },
            made,
        )
    }

    /// Builds the fixture's main window AFTER the rig exists: the real
    /// recovery actor's attempts succeed from then on (requirement 4).
    fn build_window(&self) -> tauri::WebviewWindow<tauri::test::MockRuntime> {
        tauri::WebviewWindowBuilder::new(&self.app, MAIN, tauri::WebviewUrl::default())
            .build()
            .expect("the late fixture window builds")
    }
}

/// The full close over the production adapter: proof through the
/// installed seam, the REAL settings write off main, the REAL
/// recovery-pending sample, and the guarded hide — one dispatch, no
/// quit, the lock machine untouched.
#[test]
fn production_adapter_drives_the_full_close_with_real_effects() {
    let rig = Rig::new(false, true);
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    // The hide must preserve the machine's lock state: capture the
    // availability the shell answers BEFORE anything close-related ran.
    let lock_before = rig.shell.manual_lock_availability();
    within("the notice is cached by the leaf", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    let store_seen = || rig.shell.settings.close_to_tray_notice_seen();
    within("the REAL settings write landed", store_seen);
    // The dispatched main job ran ON the mock runtime: its admission
    // sample is the THIRD permit validation on the installed seam —
    // Proof1's commit, Proof2's commit, then the job's own. (The mock
    // runtime drops window messages while no run loop processes them,
    // so mock VISIBILITY itself cannot prove the hide; the hide's
    // honest outcome is the adapter's own `Ok` — exercised directly
    // below — and never a claimed rendered state.)
    within("the dispatched main job ran its admission sample", || {
        rig.seam
            .admits_calls
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 3
    });
    // The adapter's hide is the bounded real call the job makes: it
    // answers honestly for THIS window.
    let window = rig.window.as_ref().expect("the fixture window");
    let deps = NativeCloseDeps::new(&rig.root);
    assert!(deps.hide().is_ok());
    // No quit was fabricated, and the proof's permit was re-validated
    // on the installed seam exactly three times: Proof1's commit,
    // Proof2's commit, and the main job's admission.
    assert!(!rig.shell.quitting());
    assert_eq!(
        rig.seam
            .admits_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
    // The hide preserved the machine's lock state: the availability the
    // shell answered before the close is the availability it answers
    // after it — the hide touched nothing but the window's visibility,
    // and the publication rode the same honest path.
    assert_eq!(rig.shell.manual_lock_availability(), lock_before);
    let _ = window;
    let _ = &rig.app;
}

/// The recovery-pending fact reads the REAL handle: fail closed
/// without one, open when idle, true while a demand is retained even
/// after the terminal signal.
#[test]
fn adapter_recovery_pending_reads_the_real_actor_and_fails_closed() {
    // Without a started recovery actor the fact is unknowable: closed.
    let rig = Rig::new_without_window(false, false);
    let deps = NativeCloseDeps::new(&rig.root);
    assert!(deps.recovery_pending());

    // With the real actor and no window, a demand's attempts fail
    // deterministically, so the retention facts can be asserted without
    // racing a successful completion: idle is open, an armed demand is
    // pending, and the terminal signal RETAINS it.
    let rig = Rig::new_without_window(false, true);
    let deps = NativeCloseDeps::new(&rig.root);
    assert!(!deps.recovery_pending());
    let recovery = rig.root.recovery().expect("the real handle");
    assert!(recovery.request());
    within("the armed demand reads pending", || deps.recovery_pending());
    recovery.terminal();
    assert!(deps.recovery_pending());
}

/// The app.rs routes: a committed settings save externally invalidates
/// the current pipeline (the cached token reads absent at once), and
/// the quit's terminal stop closes admission and spends the executor.
#[test]
fn settings_and_quit_hooks_route_through_the_bound_coordinator() {
    let rig = Rig::new(false, true);
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached by the leaf", || {
        rig.coordinator.current_notice().is_some()
    });
    // A committed settings save is the external invalidation (the value
    // itself is irrelevant to the invalidation, so close-to-tray stays
    // on for the fresh ask below).
    rig.shell
        .set_settings(Settings {
            lock_on_start: false,
            close_to_tray: true,
            ..Settings::default()
        })
        .expect("the rig's own settings change");
    assert!(rig.coordinator.current_notice().is_none());

    // A fresh ask repipelines; the quit's terminal stop spends it.
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the fresh ask reached the notice", || {
        rig.coordinator.current_notice().is_some()
    });
    assert!(rig.shell.begin_quit());
    assert!(rig.coordinator.current_notice().is_none());
    assert_eq!(rig.coordinator.ask(), AskReceipt::NotRunning);
}

/// Requirement 4, causally (correction v3): a REAL RecoveryActor over
/// SCRIPTED OWNED window/dispatcher effects and an OWNED controlled
/// clock — attempts fire only when the fixture advances that clock, so
/// no wall-time interval can rescue a missing hook. The coordinator's
/// OWN clock is controlled too and NEVER advances: it stays strictly
/// before the stored main deadline, so the two-second main-deadline
/// path can never substitute for the registered recovery hook. The
/// close parks on a REAL Held return; a real successful recovery
/// completion (episode/job/demand released through the recovery's OWN
/// scheduling) resumes it through the armed hook — no manual
/// coordinator wake; the ADAPTER hide call completion is observed.
#[test]
fn real_recovery_completion_resumes_the_parked_close() {
    let can_succeed = Arc::new(AtomicBool::new(false));
    let failed_attempts = Arc::new(AtomicUsize::new(0));
    struct ScriptedRecoveryWindow {
        can_succeed: Arc<AtomicBool>,
        failed_attempts: Arc<AtomicUsize>,
    }
    impl crate::tray::recovery::WindowOps for ScriptedRecoveryWindow {
        fn unminimize(&self) -> Result<(), String> {
            if self.can_succeed.load(SeqCst) {
                Ok(())
            } else {
                self.failed_attempts.fetch_add(1, SeqCst);
                Err("the fixture window does not exist yet".into())
            }
        }

        fn reveal(&self) -> Result<(), String> {
            Ok(())
        }

        fn visible(&self) -> bool {
            self.can_succeed.load(SeqCst)
        }

        fn minimized_supported(&self) -> bool {
            false
        }

        fn minimized(&self) -> bool {
            false
        }
    }
    struct InlineDispatch;

    impl crate::tray::recovery::JobDispatch for InlineDispatch {
        fn dispatch(&self, job: RecoveryJob) -> Result<(), DispatchRefused> {
            job();
            Ok(())
        }
    }

    // The controlled RECOVERY clock: attempts fire only on its
    // advance, and its ACTUAL wait condvar is the one the actor's
    // park waits on (v5: the advance is tied to the actor, not to a
    // separately allocated condvar).
    let recovery_clock = ControlledClock::new();
    let recovery_now: Arc<dyn Fn() -> std::time::Instant + Send + Sync> = {
        let clock = Arc::clone(&recovery_clock);
        Arc::new(move || clock.now())
    };
    let recovery = RecoveryActor::start(
        Arc::new(ScriptedRecoveryWindow {
            can_succeed: Arc::clone(&can_succeed),
            failed_attempts: Arc::clone(&failed_attempts),
        }),
        Arc::new(InlineDispatch),
        Arc::new(|| {}),
        recovery_now,
        Arc::clone(&recovery_clock.wake),
    )
    .expect("the real recovery actor starts");

    // EXACTLY ONE coordinator for this leaf (v5): the scripted REAL
    // handle binds into the root BEFORE the production adapter captures
    // root.recovery(), and the single coordinator is constructed over
    // the controlled coordinator clock — no earlier coordinator exists.
    let coord_clock = ControlledClock::new();
    let coord_now: Arc<dyn Fn() -> std::time::Instant + Send + Sync> = {
        let clock = Arc::clone(&coord_clock);
        Arc::new(move || clock.now())
    };
    let (rig, _store) = Rig::build_with(
        false,
        RecoverySetup::Scripted(recovery.clone()),
        false,
        |_| None,
        Arc::new(NoAuthenticator),
        Some(coord_now),
    );

    // A real demand through the recovery's OWN API: the first attempt
    // FAILS on the scripted window — observed by the actual attempt
    // counter, not by demand alone — and the demand stays retained, so
    // pending() is truthfully true.
    assert!(recovery.request());
    within(
        "a real recovery attempt FAILED on the scripted window",
        || failed_attempts.load(SeqCst) >= 1,
    );
    within("the failed attempt leaves the demand pending", || {
        recovery.pending()
    });
    let ask_instant = coord_clock.now();
    // An UNSEEN close needs TWO proved answers: Proof1 (Notice) and
    // the fresh Proof2 after the real write.
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("episode notice", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the REAL settings write landed", || {
        rig.shell.settings.close_to_tray_notice_seen()
    });
    // The REAL Held return and park, OBSERVED at the actor: the
    // cfg(test) returned-ownership counter increments ONLY after
    // take_returned yielded the unique job and give stored it.
    within("the main job sampled pending and was dispatched", || {
        rig.seam.admits_calls.load(SeqCst) >= 3
    });
    within(
        "the held ownership was returned and parked at the actor",
        || rig.coordinator.parked_returned() >= 1,
    );
    within(
        "the held job was parked with the demand still pending",
        || recovery.pending(),
    );
    // THE REAL RECOVERY COMPLETION: the fixture builds the window
    // FIRST (so the resumed close's own hide succeeds and cannot
    // re-arm the demand), then the recovery clock advances past the
    // retry's due instant and the SAME condvar wakes the actor. The
    // attempt recovers, the episode releases episode/job/demand, and
    // the registered hook — the coordinator's ONLY wake — resumes the
    // parked close. The coordinator clock NEVER moved (held strictly
    // before the stored main deadline), so the deadline path could not
    // have done it.
    let window = rig.build_window();
    can_succeed.store(true, SeqCst);
    recovery_clock.advance(Duration::from_millis(300));
    within(
        "the real recovery completion resumed the parked close",
        || rig.seam.admits_calls.load(SeqCst) >= 4,
    );
    within("the recovery episode went idle", || !recovery.pending());
    assert_eq!(coord_clock.now(), ask_instant);
    // The ADAPTER hide call COMPLETED SUCCESSFULLY (an admission count
    // is not a Hide, and a completed Err is not a hide); mock/native
    // rendered visibility stays unproven, labelled.
    within("the real adapter hide returned SUCCESSFULLY", || {
        rig.hide_ok() >= 1
    });
    let _ = window;
    let _ = &rig.app;
    assert!(!rig.shell.quitting());
}

/// WI-954 (visibility truth): a SUCCESSFUL hide publishes the frozen
/// window-visibility event, and every published fact EQUALS the
/// window's actual answer at the same instant — nothing is invented,
/// and where the mock runtime's hide is a physical no-op the equality
/// still holds (both stay what the window says). Native rendered
/// visibility stays unproven on the mock runtime: recorded as a limit,
/// never asserted.
#[test]
fn a_successful_hide_publishes_visibility_facts_matching_the_window() {
    let rig = Rig::new(false, true);
    let window = rig.window.as_ref().expect("the fixture window").clone();
    let published: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    {
        let published = Arc::clone(&published);
        rig.app.listen(WINDOW_VISIBILITY, move |event| {
            // The wire type serializes without a Deserialize impl here;
            // the fixture reads the one fact it needs off the raw JSON.
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(event.payload()) {
                if let Some(visible) = value.get("visible").and_then(|v| v.as_bool()) {
                    published.lock().expect("the published facts").push(visible);
                }
            }
        });
    }
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the REAL settings write landed", || {
        rig.shell.settings.close_to_tray_notice_seen()
    });
    within("the dispatched main job admitted", || {
        rig.seam.admits_calls.load(SeqCst) >= 3
    });
    within("the real adapter hide returned SUCCESSFULLY", || {
        rig.hide_ok() >= 1
    });
    // The published facts equal the window's ACTUAL answer — an
    // equality truth, never a literal `false` claim about the mock.
    let queried = window.is_visible().expect("the window's visibility asks");
    let events = published.lock().expect("the published facts").clone();
    assert!(
        !events.is_empty(),
        "the hide published the frozen visibility event"
    );
    assert!(
        events.iter().all(|visible| *visible == queried),
        "every published fact equals the window's own answer ({queried})"
    );
    assert!(!rig.shell.quitting());
}

/// WI-954 (failure truth): a FAILED hide — the main window is gone —
/// arms the REAL recovery handle's demand and publishes NO hidden
/// fact: the honest failure keeps recovery reachable and invents no
/// visibility.
#[test]
fn a_failed_hide_arms_the_real_recovery_demand_and_publishes_no_hidden_fact() {
    let rig = Rig::new_without_window(false, true);
    let published_hidden = Arc::new(AtomicUsize::new(0));
    {
        let published_hidden = Arc::clone(&published_hidden);
        rig.app.listen(WINDOW_VISIBILITY, move |event| {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(event.payload()) {
                if value.get("visible").and_then(|v| v.as_bool()) == Some(false) {
                    published_hidden.fetch_add(1, SeqCst);
                }
            }
        });
    }
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the REAL settings write landed", || {
        rig.shell.settings.close_to_tray_notice_seen()
    });
    // The main job runs against a root whose window is gone: its hide
    // fails and the REAL handle's demand is armed.
    within("the dispatched main job admitted", || {
        rig.seam.admits_calls.load(SeqCst) >= 3
    });
    within("the REAL recovery demand is pending", || {
        rig.root
            .recovery()
            .as_ref()
            .is_some_and(|recovery| recovery.pending())
    });
    assert_eq!(
        published_hidden.load(SeqCst),
        0,
        "a failed hide published no hidden fact"
    );
    assert!(!rig.shell.quitting());
}

/// Requirement 5, causally (corrections v3+v8): the REAL idle
/// authority is the lock machine's LAST ACTIVITY (never
/// LockState::since_ms), and the hide must not touch it. Sequence:
/// real password unlock holds the REAL key; time advances and
/// `activity()` records the idle restart; the coordinator's close runs
/// and the ADAPTER hide call is observed to return SUCCESS; the
/// held-key identity, protection polling and lock state are unchanged;
/// then `tick()` just BEFORE the original activity-based deadline
/// still finds the shell unlocked, and `tick()` AT it locks with the
/// Idle reason — THE AT-DEADLINE TICK detects a forbidden hide-time
/// activity reset (the BEFORE tick alone does not). Rendered
/// visibility stays unproven on the mock runtime (labelled).
#[test]
fn hide_preserves_the_real_held_key_lock_state_and_idle_deadline() {
    let (rig, store) = Rig::new_protected(true, true);
    let secret = Zeroizing::new(store.recovery_key().expose().to_string());
    assert!(!rig.shell.vault.holds(&store.store_id));
    let unlocked = rig.shell.unlock_with_password(secret).expect("the unlock");
    assert!(!unlocked.locked);
    assert_eq!(unlocked.auto_lock_minutes, Some(10));
    assert!(rig.shell.vault.holds(&store.store_id));
    assert!(rig.shell.lock.protected());
    // The REAL idle authority: time passes and `activity()` restarts
    // the idle window HERE (LockMachine::Inner.last_activity).
    rig.clock.advance(1_000);
    rig.shell.lock.activity();
    let activity_ms = rig.clock.now_ms();
    let idle_deadline = activity_ms + 10 * 60_000;
    // A DISTINCT nontrivial hide instant: after the activity stamp and
    // strictly before the original idle deadline, so a hide-time
    // activity reset would move the deadline and be DETECTED by the
    // AT-deadline tick below.
    rig.clock.advance(4_000);
    let hide_instant_ms = rig.clock.now_ms();
    assert!(hide_instant_ms > activity_ms);
    assert!(hide_instant_ms < idle_deadline);
    let state_before_hide = rig.shell.lock.state();

    // WI-954: the distinct read-class and file-poll truth, registered
    // BEFORE the close. The STORE_CHANGED count is a causal check, not
    // a quiet-time one: the count rides the shell's REAL
    // `on_store_change` extra (the rig's production-shaped wiring), and
    // the poll machinery's own known input (a real store-root mode
    // change) and completion prove it live below.
    let store_changes_before = rig.store_changes.load(SeqCst);
    let foreground_before = rig.shell.reads.foreground_ticket();
    let classes_before = (
        rig.shell.reads.admission_open(),
        rig.shell
            .reads
            .admission_open_for(crate::read_interest::InterestClass::Foreground),
        rig.shell
            .reads
            .admission_open_for(crate::read_interest::InterestClass::Notifier),
    );

    let seam_checks = || rig.seam.admits_calls.load(SeqCst);
    rig.seam.queue_current_proved();
    rig.seam.queue_current_proved();
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("episode notice", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the REAL settings write landed", || {
        rig.shell.settings.close_to_tray_notice_seen()
    });
    within("the main job admitted", || seam_checks() >= 3);
    within("the real adapter hide returned SUCCESSFULLY", || {
        rig.hide_ok() >= 1
    });
    // Across the hide: the held key identity, protection polling and
    // EVERY meaningful real lock-state field unchanged — full equality
    // across the SAME successful adapter hide.
    assert!(rig.shell.vault.holds(&store.store_id));
    assert!(rig.shell.lock.protected());
    let after = rig.shell.lock.state();
    assert_eq!(after, state_before_hide);
    assert!(!rig.shell.quitting());
    // The distinct read truth across the SAME hide: the foreground
    // ticket answer UNCHANGED (the sandbox-refused rig answers the same
    // refusal, an admitted rig the same stamp — whichever this build
    // is), BOTH classes exactly as before.
    let foreground_after = rig.shell.reads.foreground_ticket();
    assert_eq!(foreground_after, foreground_before);
    if let Ok(stamp) = foreground_before {
        assert!(
            rig.shell.reads.foreground_ticket_valid(stamp),
            "the close invalidated no foreground admission stamp"
        );
    }
    let classes_after = (
        rig.shell.reads.admission_open(),
        rig.shell
            .reads
            .admission_open_for(crate::read_interest::InterestClass::Foreground),
        rig.shell
            .reads
            .admission_open_for(crate::read_interest::InterestClass::Notifier),
    );
    assert_eq!(classes_after, classes_before);
    assert_eq!(
        rig.store_changes.load(SeqCst),
        store_changes_before,
        "the close ran no store-file poll (completion: the hide returned)"
    );
    // The poll machinery's own KNOWN INPUT and completion: a real
    // store-root mode change to writable-by-others is detected, the
    // re-read says the store's problem in the core's words, and the
    // publication fires — proving the zero above means "the close did
    // not poll", never "the poll is deaf" (the same input the core's
    // own store-privacy tests use).
    #[cfg(unix)]
    {
        let store_root = rig._dir.path().join("store");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&store_root, std::fs::Permissions::from_mode(0o777))
            .expect("the mode change");
        rig.shell.recheck_if_changed();
        within("the poll publishes a real store change", || {
            rig.store_changes.load(SeqCst) == store_changes_before + 1
        });
        std::fs::set_permissions(&store_root, std::fs::Permissions::from_mode(0o700))
            .expect("the mode restore");
    }
    // The class readback is not a stub: the real pause closes BOTH
    // classes and the resume reopens them.
    rig.shell.reads.pause_and_cancel();
    assert!(!rig.shell.reads.admission_open());
    rig.shell.reads.resume();
    assert!(rig.shell.reads.admission_open());
    // A forbidden hide-time activity reset is DETECTED by the tick AT
    // the ORIGINAL activity-based deadline (not by the preceding one):
    // if the hide had restarted the idle window at its own instant, the
    // AT-deadline tick would still find the shell unlocked.
    rig.clock.set(idle_deadline - 1);
    rig.shell.lock.tick();
    assert!(
        !rig.shell.lock.state().locked,
        "still unlocked one millisecond before the original deadline"
    );
    // AT the deadline the idle lock fires.
    rig.clock.set(idle_deadline);
    rig.shell.lock.tick();
    let locked = rig.shell.lock.state();
    assert!(locked.locked);
    assert!(matches!(
        locked.reason,
        Some(apprafter_desktop_ipc::LockReason::Idle)
    ));
    let _ = &rig.app;
}
