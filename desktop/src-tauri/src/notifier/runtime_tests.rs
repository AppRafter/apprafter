// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-812's owned deterministic fixtures, over ACTUAL producers only: the
//! real `NotifierService` (exclusive lock, durable inbox), the real
//! `NotifierCycle` and the real `Registry` joins — the only fixture is the
//! scripted Dispatcher (the packet's allowance) and the shell's own rigs.
//! Every pass waits for an EVENT (a dispatch, a published state, a released
//! lock); the shift clock only ages a cadence so the next event can happen,
//! and never decides a pass (GOTCHA-332). No native app, live cluster,
//! credential or network is involved, and no production invocation ever
//! reaches an active target.
//!
//! Named `d5_notifier_runtime_*` throughout, so the scoped check
//! (`cargo test --lib d5_notifier_runtime`) selects exactly this suite.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
use apprafter_core::status::{Health, Section};
use apprafter_core::{CancellationToken, PathSource, UiError};
use apprafter_desktop_ipc::errors as codes;
use apprafter_desktop_ipc::{InboxKind, NotifierInfo, NotifierState, Settings, TargetPulse};
use cli_core::owner_only;
use zeroize::Zeroizing;

use crate::app::Shell;
use crate::auth::{Authenticator, FakeAuthenticator, NoAuthenticator};
use crate::env::{config_store_identifier, data_store_identifier, native_fence, ToolSearchPath};
use crate::notifier::cycle::freshness::{Freshness, NotifierSnapshot};
use crate::notifier::instance_lock::WriterLock;
use crate::ops::test_wait::within;
use crate::ops::{Clock, SystemClock};
use crate::read_interest::InterestClass;
use crate::read_registry::Registry;
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};
use crate::settings::SettingsStore;

use super::control::{RuntimeControl, Wait};
use super::notice::NoticeHook;
use super::notice::NoticeOutcome;
use super::{refusal_deadline, NotifierRuntime, RuntimeStart, SinkEvent, STARTING_MESSAGE};
use crate::notifier::words::ApprovalNotice;

/// A test that failed its own event never hangs: the strike guard says so.
const LONG: Duration = Duration::from_secs(10);

const TARGET: &str = "prod";
const GONE: &str = "gone";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Poll a condition with a strike guard: the condition decides, the guard
/// only names a stuck run.
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let mut strikes = 0;
    while !ready() {
        std::thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(
            strikes < 2_000,
            "{what} never happened (polls {strikes}) — deadlock?"
        );
    }
}

/// The runtime's test clock: real time plus a test-controlled shift. Real
/// enough that the thread's own waits progress; shiftable so a cadence can
/// be aged. A pass below still waits for an event, never for a clock.
struct ShiftClock(AtomicU64);

impl ShiftClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(0)))
    }

    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, SeqCst);
    }
}

impl Clock for ShiftClock {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms() + self.0.load(SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        SystemClock.monotonic_ms()
    }

    fn with_sleep_ms(&self) -> u64 {
        SystemClock.with_sleep_ms()
    }

    fn awake_ms(&self) -> u64 {
        SystemClock.awake_ms()
    }
}

/// The scripted dispatcher: one fixture target's reach and approval plan, a
/// cancellable gate that can hold a read in flight, the shared clock for the
/// sample stamps. The cycle's real registry joins drive it. A cancellation
/// that reaches the gate answers Core's own `Cancelled` and is RECORDED (the
/// actual run token was observed cancelled); a gate that never opens fails
/// the test — it never fabricates an answer.
struct Scripted {
    clock: Arc<ShiftClock>,
    calls: Mutex<Vec<String>>,
    gate: (Mutex<bool>, Condvar),
    reach: Mutex<ClusterReach>,
    /// The exact scripted plan names of the fixture target's next reads
    /// (WI-980): empty is no plans section content; each name is one
    /// `PendingPlan` with a shared namespace and creation mark, so plan
    /// identity is exactly the name. `plan-1` alone keeps the shape the
    /// pre-WI-980 tests scripted through [`Self::set_plans`].
    plans: Mutex<Vec<String>>,
    observed_cancels: AtomicU64,
}

impl Scripted {
    fn new(clock: Arc<ShiftClock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            calls: Mutex::new(Vec::new()),
            gate: (Mutex::new(true), Condvar::new()),
            reach: Mutex::new(ClusterReach::Reached),
            plans: Mutex::new(Vec::new()),
            observed_cancels: AtomicU64::new(0),
        })
    }

    fn hold_reads(&self) {
        *lock(&self.gate.0) = false;
    }

    fn release(&self) {
        *lock(&self.gate.0) = true;
        self.gate.1.notify_all();
    }

    fn set_plans(&self, waiting: bool) {
        *lock(&self.plans) = if waiting {
            vec!["plan-1".to_owned()]
        } else {
            Vec::new()
        };
    }

    /// WI-980: the exact plan names of the fixture target's next reads —
    /// two NEW names after a baseline read is the two-events-one-notice
    /// fixture, the old name repeated proves duplicates stay quiet.
    fn set_plan_set(&self, names: &[&str]) {
        *lock(&self.plans) = names.iter().map(|name| (*name).to_owned()).collect();
    }

    fn call_count(&self) -> usize {
        lock(&self.calls).len()
    }

    fn observed_cancels(&self) -> u64 {
        self.observed_cancels.load(SeqCst)
    }
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        lock(&self.calls).push(target.to_string());
        let give_up = Instant::now() + LONG;
        {
            let mut open = lock(&self.gate.0);
            while !*open {
                if cancel.is_cancelled() {
                    // The registry's own run token, observed cancelled: the
                    // cancellation reached this actual dispatcher, which
                    // answers Core's own typed cancellation — never an
                    // invented answer, never an automatic release.
                    self.observed_cancels.fetch_add(1, SeqCst);
                    return Err(Arc::new(CoreError::Cancelled));
                }
                assert!(
                    Instant::now() < give_up,
                    "the scripted read never left its gate — deadlock?"
                );
                let (next, _) = self
                    .gate
                    .1
                    .wait_timeout(open, Duration::from_millis(5))
                    .unwrap_or_else(PoisonError::into_inner);
                open = next;
            }
        }
        let mut report =
            fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
        report.target.name = target.to_string();
        report.reach = lock(&self.reach).clone();
        let names = lock(&self.plans).clone();
        if !names.is_empty() {
            report.plans = Section::Read {
                value: PendingPlans {
                    plans: names
                        .into_iter()
                        .map(|name| PendingPlan {
                            namespace: Some("fixture".into()),
                            name: Some(name),
                            classification: Some("critical".into()),
                            created: Some("2026-11-05T00:00:00Z".into()),
                        })
                        .collect(),
                },
            };
        }
        Ok(ReadAnswer::Status {
            report: Box::new(report),
            checked_at: self.clock.now_ms(),
        })
    }
}

/// A dispatcher that only counts: what the second instance and the fence
/// must never reach.
struct Counting(Mutex<Vec<String>>);

impl Counting {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn call_count(&self) -> usize {
        lock(&self.0).len()
    }
}

impl Dispatcher for Counting {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        lock(&self.0).push(target.to_string());
        Err(Arc::new(CoreError::TargetNotFound {
            name: target.to_string(),
            available: Vec::new(),
        }))
    }
}

fn state_name(state: &NotifierState) -> &'static str {
    match state {
        NotifierState::Running => "running",
        NotifierState::Paused { .. } => "paused",
        NotifierState::StoreRefused { .. } => "refused",
        NotifierState::SettingsUnreadable => "settings-unreadable",
        NotifierState::SecondInstance => "second-instance",
        NotifierState::NoTargets => "no-targets",
    }
}

/// What the sink saw after re-entering both RuntimeInner (`service`) and
/// RuntimeControl (`info`). A service may honestly be absent, but looking
/// it up must never deadlock against the emitting caller's guard.
type EventLog = Arc<Mutex<Vec<(SinkEvent, String)>>>;

fn sink_of(runtime: &Arc<NotifierRuntime>, events: EventLog) -> super::NotifierSink {
    let handle = Arc::downgrade(runtime);
    Box::new(move |event| {
        if let Some(runtime) = handle.upgrade() {
            let _service = runtime.service();
            let seen = runtime
                .info()
                .map(|info| state_name(&info.state).to_string())
                .unwrap_or_else(|error| error.message);
            lock(&events).push((event, seen));
        }
    })
}

/// The CONFIG root's exact canonical identity, as lower-case hex.
fn identity(config_root: &Path) -> String {
    let hex = config_store_identifier(config_root).expect("the root resolves");
    String::from_utf8(hex.to_vec()).expect("hex is text")
}

/// The app-data root's own identity — the one the store key must NOT use.
fn wrong_identity(app_data: &Path) -> String {
    String::from_utf8(data_store_identifier(app_data).to_vec()).expect("hex is text")
}

/// A startable world's owned pieces: the two roots (CONFIG store and the
/// owner-only app data), the shift clock, one scripted dispatcher and the
/// event log.
struct Pieces {
    _dir: owner_only::TempDir,
    config_root: PathBuf,
    app_data: PathBuf,
    clock: Arc<ShiftClock>,
    dispatcher: Arc<Scripted>,
    events: EventLog,
}

fn save_target(ctx: &Context, name: &str) {
    let store = ctx.store();
    cli_core::save_target(
        &store,
        &cli_core::target::Target {
            name: name.to_string(),
            config: cli_core::target::TargetConfig {
                provider: "hetzner-cloud".into(),
                region: Some("nbg1".into()),
                default_tier: Some("solo".into()),
                ..Default::default()
            },
            credentials: cli_core::target::TargetCredentials::default(),
        },
    )
    .expect("the fixture target saves");
}

/// `with_config_root: false` leaves the CONFIG store missing — the honest
/// identity refusal's fixture.
fn pieces(targets: &[&str], with_config_root: bool) -> Pieces {
    let dir = owner_only::temp_dir("apprafter-wi812-").expect("an owned fixture root");
    let config_root = dir.path().join("store");
    let app_data = dir.path().join("appdata");
    if with_config_root {
        std::fs::create_dir(&config_root).expect("the config root exists");
    }
    owner_only::create_dir(&app_data).expect("the app-data root is owner-only");
    let ctx = Context::for_desktop(config_root.clone(), "http://127.0.0.1:9");
    for name in targets {
        save_target(&ctx, name);
    }
    let clock = ShiftClock::new();
    let dispatcher = Scripted::new(Arc::clone(&clock));
    Pieces {
        _dir: dir,
        config_root,
        app_data,
        clock,
        dispatcher,
        events: Arc::new(Mutex::new(Vec::new())),
    }
}

/// Start a bare runtime over `pieces` with its own scripted registry (the
/// production shape: the registry is an input). Returns the runtime.
fn start(pieces: &Pieces) -> Arc<NotifierRuntime> {
    start_with_registry(
        pieces,
        Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
    )
}

fn start_with_registry(pieces: &Pieces, registry: Arc<Registry>) -> Arc<NotifierRuntime> {
    let runtime = Arc::new(NotifierRuntime::new());
    let sink = sink_of(&runtime, pieces.events.clone());
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry,
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    runtime
}

fn await_info(
    what: &str,
    runtime: &NotifierRuntime,
    mut ready: impl FnMut(&NotifierInfo) -> bool,
) -> NotifierInfo {
    let mut found: Option<NotifierInfo> = None;
    await_condition(what, || {
        if let Ok(info) = runtime.info() {
            if ready(&info) {
                found = Some(info.clone());
                return true;
            }
        }
        false
    });
    found.expect("the awaited info")
}

fn await_calls(what: &str, dispatcher: &Scripted, at_least: usize) {
    await_condition(what, || dispatcher.call_count() >= at_least);
}

fn await_service(what: &str, runtime: &NotifierRuntime) {
    await_condition(what, || runtime.service().is_ok());
}

/// The world over the ACTUAL Shell: its handle is the shell's own, so the
/// hook, the born state, the recheck wake and `begin_quit` drive the very
/// runtime the tests start — with a scripted registry, never the shell's
/// live dispatcher.
struct ShellWorld {
    _dir: owner_only::TempDir,
    config_root: PathBuf,
    app_data: PathBuf,
    clock: Arc<ShiftClock>,
    dispatcher: Arc<Scripted>,
    shell: Arc<Shell>,
    runtime: Arc<NotifierRuntime>,
    events: EventLog,
    /// The protected store, when the world has one.
    store: Option<LockedTestStore>,
}

enum ShellKind {
    /// Unlocked at start, lock-on-start off.
    FilesUnlocked,
    /// Lock on at start with an available authenticator: born locked, files.
    FilesBornLocked,
    /// A protected store: born locked, both classes shut.
    ProtectedBornLocked,
}

fn secret(store: &LockedTestStore) -> Zeroizing<String> {
    Zeroizing::new(store.recovery_key().expose().to_string())
}

fn shell_world(kind: ShellKind, targets: &[&str]) -> ShellWorld {
    shell_world_of(kind, targets, true, false)
}

/// `start: false` builds the shell without starting its runtime — the
/// constructor's own fixture. `hold_gate: true` arms the scripted read gate
/// BEFORE the start, so the first cycle is held in flight from birth.
fn shell_world_of(kind: ShellKind, targets: &[&str], start: bool, hold_gate: bool) -> ShellWorld {
    let dir = owner_only::temp_dir("apprafter-wi812-shell-").expect("an owned fixture root");
    let config_root = dir.path().join("store");
    std::fs::create_dir(&config_root).expect("the config root exists");
    let app_data = dir.path().join("appdata");
    owner_only::create_dir(&app_data).expect("the app-data root is owner-only");
    let ctx = Context::for_desktop(config_root.clone(), "http://127.0.0.1:9");
    for name in targets {
        save_target(&ctx, name);
    }
    let clock = ShiftClock::new();
    let store = match kind {
        ShellKind::ProtectedBornLocked => Some(locked_store(&config_root, &[])),
        _ => None,
    };
    let settings = match kind {
        ShellKind::FilesUnlocked => Settings {
            lock_on_start: false,
            ..Settings::default()
        },
        _ => Settings::default(),
    };
    let settings_store = SettingsStore::load(dir.path(), &*clock);
    settings_store.set(settings).expect("the settings save");
    let auth: Arc<dyn Authenticator> = match kind {
        ShellKind::ProtectedBornLocked => Arc::new(NoAuthenticator),
        _ => Arc::new(FakeAuthenticator::new()),
    };
    // The dispatcher is built BEFORE the shell and injected through the
    // cfg(test) seam, so the shell's ONE registry — the very one the actual
    // LockHook, the quit and the recheck drive — is scripted-backed.
    let dispatcher = Scripted::new(Arc::clone(&clock));
    if hold_gate {
        dispatcher.hold_reads();
    }
    let shell = Shell::new_with(
        settings_store,
        auth,
        clock.clone(),
        ctx,
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        crate::app::ShellExtras {
            // The fixtures' own explicit fence allowance (WI-808's existing
            // seam): the scripted store is the world under test.
            live_read_permission: Some(Ok(())),
            dispatcher: Some(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>),
            ..crate::app::ShellExtras::default()
        },
        |_| {},
    );
    let runtime = shell.notifier.clone();
    // The runtime is started with EXACTLY the registry lib.rs hands over.
    let registry = Arc::clone(&shell.reads);
    assert!(
        Arc::ptr_eq(&registry, &shell.reads),
        "the fixture starts the runtime on the shell's own registry"
    );
    let events: EventLog = Arc::new(Mutex::new(Vec::new()));
    let sink = sink_of(&runtime, events.clone());
    if start {
        runtime
            .start(RuntimeStart {
                context: shell.context.clone(),
                registry,
                app_data_root: app_data.clone(),
                clock: clock.clone(),
                sink,
            })
            .expect("the runtime starts");
    } else {
        drop(sink);
    }
    ShellWorld {
        _dir: dir,
        config_root,
        app_data,
        clock,
        dispatcher,
        shell,
        runtime,
        events,
        store,
    }
}

// ── 1: construction starts nothing ──────────────────────────────────────

/// The shell's constructor (and the bare handle's) stays side-effect free
/// for the notifier: no thread has started anything, the info answers the
/// safe starting error, the service access answers the same, and no
/// `notifier` child exists under the app-data root — no store opened, no
/// lock file.
#[test]
fn d5_notifier_runtime_the_shell_and_the_handle_construct_nothing() {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], false, false);
    let error = world.runtime.info().expect_err("not started yet");
    assert_eq!(error.code.as_deref(), Some(codes::INTERNAL));
    assert_eq!(error.message, STARTING_MESSAGE);
    assert!(world.runtime.service().is_err(), "no service access yet");
    assert!(
        !world.app_data.join("notifier").exists(),
        "construction opened no store and no lock"
    );
    let bare = NotifierRuntime::new();
    assert!(bare.info().is_err() && bare.service().is_err());
}

// ── 2: the explicit start opens the canonical layout and persists ───────

/// The start opens the exclusive service on the app-data root under the
/// CONFIG root's canonical identity (never the app-data identity), and the
/// first cycle persists the approval row the scripted Core report carried.
/// The sink told both changes, re-entering the runtime as it did.
#[test]
fn d5_notifier_runtime_the_start_opens_the_canonical_layout_and_persists_the_inbox() {
    let pieces = pieces(&[TARGET], true);
    pieces.dispatcher.set_plans(true);
    let runtime = start(&pieces);
    await_calls("the first cycle reads", &pieces.dispatcher, 1);
    let info = await_info("the first answer", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    assert_eq!(info.targets.len(), 1, "the target has its pulse");

    // The exact layout, keyed by the CONFIG root's canonical identity.
    let hex = identity(&pieces.config_root);
    let notifier = pieces.app_data.join("notifier");
    assert!(notifier.join("lock").is_file(), "the exclusive lock file");
    assert!(
        notifier.join(format!("inbox-{hex}.json")).is_file(),
        "the durable inbox file exists under the CONFIG identity"
    );
    let wrong = wrong_identity(&pieces.app_data);
    assert_ne!(
        hex, wrong,
        "the identity is the CONFIG root's, never the app-data's"
    );
    assert!(
        !notifier.join(format!("inbox-{wrong}.json")).exists(),
        "no store under the app-data identity"
    );

    // The persisted inbox: one approval row, readable through the service.
    let service = runtime.service().expect("the service is open");
    let snapshot = service.snapshot(4_000_000).expect("the snapshot answers");
    assert_eq!(snapshot.items.len(), 1, "the approval row persisted");
    assert_eq!(snapshot.items[0].kind, InboxKind::Approval);

    // The sink re-entered the runtime and saw the real answers.
    let events = lock(&pieces.events);
    assert!(
        events
            .iter()
            .any(|(event, seen)| *event == SinkEvent::Pulse && seen == "running"),
        "the pulse change was told, and the sink's reentry saw running: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|(event, seen)| *event == SinkEvent::Inbox && seen == "running"),
        "the inbox change was told: {events:?}"
    );
}

// ── 3: the second instance stands down ──────────────────────────────────

/// While the first runtime holds the exclusive lock, a second runtime on the
/// same app-data root answers `SecondInstance`, runs no read, exposes no
/// service, and the first goes on. A started runtime also refuses a second
/// start explicitly.
#[test]
fn d5_notifier_runtime_a_busy_lock_makes_the_second_instance_stand_down() {
    let pieces = pieces(&[TARGET], true);
    let first = start(&pieces);
    await_service("the first instance opens", &first);

    let second = Arc::new(NotifierRuntime::new());
    let counted = Counting::new();
    let sink = sink_of(&second, Arc::new(Mutex::new(Vec::new())));
    second
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&counted) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the second runtime starts");
    let info = await_info("the second instance's state", &second, |info| {
        matches!(info.state, NotifierState::SecondInstance)
    });
    assert!(
        matches!(info.state, NotifierState::SecondInstance),
        "{info:?}"
    );
    assert!(second.service().is_err(), "no service behind the first");
    assert_eq!(counted.call_count(), 0, "the second instance reads nothing");
    await_info("the first goes on", &first, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let again = first.start(RuntimeStart {
        context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
        registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
        app_data_root: pieces.app_data.clone(),
        clock: pieces.clock.clone(),
        sink: Box::new(|_| {}),
    });
    assert!(again.is_err(), "a started runtime refuses a second start");
}

// ── 4: a files-store lock keeps the cycles running ──────────────────────

/// A files-store app lock closes the foreground class only; the runtime's
/// cycles — notifier class — keep running: an aged cadence plus a wake makes
/// the locked app dispatch again, and the lock still stands.
#[test]
fn d5_notifier_runtime_a_files_lock_keeps_the_cycles_running() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    await_calls("the first cycle reads", &world.dispatcher, 1);
    let _ = await_info("the first cycle published", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .first()
                .and_then(|row| row.checked_at)
                .is_some()
    });
    world.shell.lock_now();
    assert!(
        !world
            .shell
            .reads
            .admission_open_for(InterestClass::Foreground),
        "the files lock shut the foreground class"
    );
    assert!(
        world
            .shell
            .reads
            .admission_open_for(InterestClass::Notifier),
        "the notifier class stays admitted"
    );
    world.clock.advance(61_000);
    world.runtime.wake();
    await_calls("the cycle ran during the lock", &world.dispatcher, 2);
    assert!(world.shell.lock.state().locked, "the lock still stands");
}

// ── 5: born-locked starts ───────────────────────────────────────────────

/// Born locked on a protected store: the retained fact replays at attach,
/// the first cycle pauses without enumerating, and no read runs.
#[test]
fn d5_notifier_runtime_a_born_locked_protected_start_pauses_with_no_read() {
    let world = shell_world(ShellKind::ProtectedBornLocked, &[TARGET]);
    assert!(world.shell.lock.state().locked, "born locked");
    let info = await_info("the paused answer", &world.runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    let NotifierState::Paused { since } = info.state else {
        panic!("{info:?}")
    };
    assert!(since > 0, "the pause carries its own historical stamp");
    assert_eq!(
        world.dispatcher.call_count(),
        0,
        "a paused start reads nothing"
    );
}

/// Born locked on a files store: the notifier's admission is open, and the
/// first cycle reads.
#[test]
fn d5_notifier_runtime_a_born_locked_files_start_reads() {
    let world = shell_world(ShellKind::FilesBornLocked, &[TARGET]);
    assert!(world.shell.lock.state().locked, "born locked");
    await_calls("the born-locked files start reads", &world.dispatcher, 1);
}

// ── 6: the protected pause and its catch-up ─────────────────────────────

/// Born locked protected, the unlock forces one catch-up read regardless of
/// freshness, and the runtime comes back Running.
#[test]
fn d5_notifier_runtime_an_unlock_after_a_protected_pause_forces_one_catch_up() {
    let world = shell_world(ShellKind::ProtectedBornLocked, &[TARGET]);
    let store = world.store.as_ref().expect("the protected store");
    await_info("paused", &world.runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    assert_eq!(world.dispatcher.call_count(), 0);
    world
        .shell
        .unlock_with_password(secret(store))
        .expect("the recovery key unlocks");
    await_calls("the catch-up read", &world.dispatcher, 1);
    await_info("running again", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
}

/// A protected flip heard DURING a read pauses the cycle: the runtime's
/// borrowed registry — the shell's own — cancels the in-flight read (the
/// dispatcher observes the actual cancelled token), the stale Running is
/// never published over the pause, the Paused answer lands promptly (the
/// mid-cycle wake is not swallowed into the 60 s spacing), and the unlock
/// forces the catch-up with no stale Paused republished afterwards.
#[test]
fn d5_notifier_runtime_a_protected_flip_during_a_read_pauses_and_the_unlock_catches_up() {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], true, true);
    await_calls("the read is in flight", &world.dispatcher, 1);
    world.shell.lock_now();
    let store = locked_store(&world.config_root, &[]);
    let flipped = Instant::now();
    world.shell.recheck();
    await_condition("the cancel reaches the dispatcher", || {
        world.dispatcher.observed_cancels() == 1
    });
    assert_eq!(
        world.dispatcher.observed_cancels(),
        1,
        "the shell's own registry cancelled the runtime's read"
    );
    let info = await_info("paused", &world.runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    assert!(
        matches!(info.state, NotifierState::Paused { .. }),
        "the flip paused the cycle: {info:?}"
    );
    assert!(
        flipped.elapsed() < Duration::from_secs(30),
        "the mid-cycle wake published the pause promptly, never after the spacing"
    );
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "the cancelled read was never re-dispatched"
    );
    world.dispatcher.release();
    world
        .shell
        .unlock_with_password(secret(&store))
        .expect("the recovery key unlocks");
    await_calls("the catch-up read", &world.dispatcher, 2);
    await_info("running again", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let events = lock(&world.events);
    let last_pulse = events
        .iter()
        .rev()
        .find(|(event, _)| *event == SinkEvent::Pulse)
        .map(|(_, seen)| seen.as_str());
    assert_eq!(
        last_pulse,
        Some("running"),
        "no stale Paused is republished after the unlock: {events:?}"
    );
}
/// A files-store app lock alone preserves the runtime's in-flight read: the
/// read is not cancelled (the foreground class closed, the notifier's not),
/// and after the unlock the held answer completes and is accepted.
#[test]
fn d5_notifier_runtime_a_files_lock_preserves_the_in_flight_read() {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], true, true);
    await_calls("the read is in flight", &world.dispatcher, 1);
    world.shell.lock_now();
    assert!(
        !world
            .shell
            .reads
            .admission_open_for(InterestClass::Foreground),
        "the files lock shut the foreground class"
    );
    world.shell.unlock().expect("the files lock unlocks");
    world.dispatcher.release();
    await_info("the held answer was accepted", &world.runtime, |info| {
        info.targets
            .first()
            .is_some_and(|pulse| pulse.checked_at.is_some())
    });
    assert_eq!(
        world.dispatcher.observed_cancels(),
        0,
        "a files lock never cancelled the notifier's read"
    );
}

// ── 7: honest refusals, and the store-change retry ──────────────────────

/// A missing CONFIG store is an explicit refusal — the shell goes on — and a
/// store-change wake makes the runtime retry, open and read once the store
/// exists.
#[test]
fn d5_notifier_runtime_a_missing_store_refuses_and_a_store_change_wake_retries() {
    let pieces = pieces(&[], false);
    let runtime = start(&pieces);
    let info = await_info("the refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    let NotifierState::StoreRefused { reason } = &info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.code.as_deref(), Some(codes::INTERNAL));
    assert_eq!(
        reason.message,
        "the target store's identity is not readable"
    );
    assert!(runtime.service().is_err(), "no service behind a refusal");
    assert_eq!(
        pieces.dispatcher.call_count(),
        0,
        "no read behind a refusal"
    );

    // The store appears (the owner configured a target): the store-change
    // wake — the very call the shell's recheck makes — retries the start.
    std::fs::create_dir(&pieces.config_root).expect("the store appears");
    save_target(
        &Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
        TARGET,
    );
    runtime.wake();
    await_calls("the retried cycle reads", &pieces.dispatcher, 1);
    await_service("the service opened on the retry", &runtime);
}

/// An unusable notifier child (a plain file where the private child must be)
/// refuses with its OWN actionable category — not the generic line — and,
/// once the obstacle is gone, a wake retries.
#[test]
fn d5_notifier_runtime_an_unusable_notifier_child_refuses_and_a_change_wake_retries() {
    let pieces = pieces(&[TARGET], true);
    owner_only::create_new(&pieces.app_data.join("notifier")).expect("the obstacle");
    let runtime = start(&pieces);
    let info = await_info("the refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    let NotifierState::StoreRefused { reason } = &info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.message, super::OPEN_REFUSED_PRIVATE);
    assert_ne!(
        reason.message,
        super::OPEN_REFUSAL,
        "the privacy category is distinct from the generic line"
    );
    assert!(
        pieces.app_data.join("notifier").is_file(),
        "the obstacle was never healed or replaced"
    );
    std::fs::remove_file(pieces.app_data.join("notifier")).expect("the obstacle goes");
    runtime.wake();
    await_calls("the retried cycle reads", &pieces.dispatcher, 1);
    await_service("the service opened on the retry", &runtime);
}

/// WI-968's production regression: an ORDINARY safe owner-controlled
/// app-data container — the platform creator's own mode, `0755` on Unix
/// (pinned), the inherited folder ACL on Windows — establishes the private
/// notifier store, the cycle reads and the pulse AND inbox changes are
/// told, and the container's own mode is never chmodded by the app.
#[test]
fn d5_notifier_runtime_an_ordinary_app_data_container_establishes_and_publishes() {
    let dir = owner_only::temp_dir("apprafter-wi968-").expect("an owned fixture root");
    let config_root = dir.path().join("store");
    std::fs::create_dir(&config_root).expect("the config root exists");
    save_target(
        &Context::for_desktop(config_root.clone(), "http://127.0.0.1:9"),
        TARGET,
    );
    let app_data = dir.path().join("appdata");
    std::fs::create_dir(&app_data).expect("the ordinary container is created");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&app_data, std::fs::Permissions::from_mode(0o755))
            .expect("the ordinary container is exactly 0755");
    }
    let clock = ShiftClock::new();
    let dispatcher = Scripted::new(Arc::clone(&clock));
    let events: EventLog = Arc::new(Mutex::new(Vec::new()));
    let runtime = Arc::new(NotifierRuntime::new());
    let sink = sink_of(&runtime, events.clone());
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>),
            app_data_root: app_data.clone(),
            clock: clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    await_calls("the cycle reads", &dispatcher, 1);
    await_service("the service opened on the ordinary container", &runtime);
    let info = await_info("the running answer", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    assert!(
        !info.targets.is_empty(),
        "the read target is published: {info:?}"
    );
    let events = lock(&events);
    assert!(
        events
            .iter()
            .any(|(event, seen)| *event == SinkEvent::Pulse && seen == "running"),
        "the pulse change was told: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|(event, seen)| *event == SinkEvent::Inbox && seen == "running"),
        "the inbox change was told: {events:?}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        assert_eq!(
            std::fs::metadata(&app_data)
                .expect("the container stands")
                .permissions()
                .mode()
                & 0o777,
            0o755,
            "the ordinary container's own mode was never chmodded"
        );
        assert_eq!(
            std::fs::metadata(app_data.join("notifier"))
                .expect("the private child exists")
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "the app's notifier child is owner-only from its creation"
        );
        let uid = unsafe { libc::geteuid() };
        assert_eq!(
            std::fs::metadata(app_data.join("notifier"))
                .expect("the private child exists")
                .uid(),
            uid,
            "the child is owned by this account"
        );
    }
}

/// WI-968's distinct diagnostic on the production path: a genuinely unsafe
/// container — world-writable, any account could plant or swap the store —
/// refuses with the actionable PRIVATE category (never the generic line),
/// runs no read, and the account's own repair (narrowing it) lets a
/// store-change wake retry open. Unix: the mode lever.
#[cfg(unix)]
#[test]
fn d5_notifier_runtime_a_world_writable_container_refuses_with_the_private_category() {
    use std::os::unix::fs::PermissionsExt;
    let pieces = pieces(&[TARGET], true);
    std::fs::set_permissions(&pieces.app_data, std::fs::Permissions::from_mode(0o777))
        .expect("the unsafe container");
    let runtime = start(&pieces);
    let info = await_info("the refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    let NotifierState::StoreRefused { reason } = &info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.message, super::OPEN_REFUSED_PRIVATE);
    assert_ne!(reason.message, super::OPEN_REFUSAL);
    assert_eq!(
        pieces.dispatcher.call_count(),
        0,
        "no read behind a refusal"
    );
    assert!(
        !pieces.app_data.join("notifier").exists(),
        "nothing was created under the unsafe container"
    );
    // The account narrows the container itself; the wake retries and opens.
    std::fs::set_permissions(&pieces.app_data, std::fs::Permissions::from_mode(0o700))
        .expect("the account repairs the container");
    runtime.wake();
    await_calls("the retried cycle reads", &pieces.dispatcher, 1);
    await_service("the service opened after the repair", &runtime);
}

/// A refused live-read fence is published as the exact typed error the
/// registry holds, runs no read, and the shell around it stays usable.
#[test]
fn d5_notifier_runtime_a_refused_fence_is_carried_exactly_and_the_shell_stays_usable() {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], false, false);
    let expected = native_fence::gate(true, Path::new("/never/probed"), None)
        .expect_err("an unset sandbox refuses");
    let runtime = Arc::new(NotifierRuntime::new());
    let sink = sink_of(&runtime, world.events.clone());
    runtime
        .start(RuntimeStart {
            context: world.shell.context.clone(),
            registry: Registry::with_live_read_permission(
                Err(expected.clone()),
                Arc::clone(&world.dispatcher) as Arc<dyn Dispatcher>,
            ),
            app_data_root: world.app_data.clone(),
            clock: world.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    let info = await_info("the fence refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    let NotifierState::StoreRefused { reason } = info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason, expected, "the exact fence error, never a rebuild");
    assert_eq!(world.dispatcher.call_count(), 0, "no read behind the fence");
    // The shell around the refused notifier goes on.
    let _ = world.shell.lock.state();
    let _ = world.shell.recheck();
}

// ── 8: the sink, the no-targets honesty, quit ───────────────────────────

/// An empty store is a real answer only once a cycle answered: before the
/// start the info refuses; after it, the honest NoTargets — and the sink
/// re-entered the runtime for it without a deadlock.
#[test]
fn d5_notifier_runtime_an_empty_store_is_no_targets_and_the_sink_reenters_without_a_deadlock() {
    let pieces = pieces(&[], true);
    let runtime = start(&pieces);
    let info = await_info("the first real answer", &runtime, |info| {
        !matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert!(
        matches!(info.state, NotifierState::NoTargets),
        "an empty store is honestly NoTargets: {info:?}"
    );
    let events = lock(&pieces.events);
    assert!(
        events
            .iter()
            .any(|(event, seen)| *event == SinkEvent::Pulse && seen == "no-targets"),
        "the sink read the real answer by re-entering: {events:?}"
    );
}

/// An idle quit: `begin_quit` is terminal — the thread exits, the exclusive
/// lock releases (the service's last owner dropped it), the service access
/// refuses from then on, nothing dispatches again, and no start reopens.
#[test]
fn d5_notifier_runtime_an_idle_quit_releases_the_service_and_dispatches_nothing_after() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    await_calls("the first cycle reads", &world.dispatcher, 1);
    await_service("the service is open", &world.runtime);
    assert!(world.shell.begin_quit());
    await_condition("the lock releases", || {
        WriterLock::acquire(&world.app_data).is_ok()
    });
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "no dispatch after the quit"
    );
    assert!(world.runtime.service().is_err(), "the service is gone");
    let again = world.runtime.start(RuntimeStart {
        context: world.shell.context.clone(),
        registry: Registry::new(Arc::clone(&world.dispatcher) as Arc<dyn Dispatcher>),
        app_data_root: world.app_data.clone(),
        clock: world.clock.clone(),
        sink: Box::new(|_| {}),
    });
    assert!(again.is_err(), "a quit runtime never reopens");
}

/// A quit during a read: the registry's terminal cancel reaches the runtime's
/// borrowed read (the dispatcher observes the cancelled token), the thread
/// winds down, the lock releases, and no second dispatch happens.
#[test]
fn d5_notifier_runtime_a_quit_during_a_read_cancels_it_and_releases_without_a_later_dispatch() {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], true, true);
    await_calls("the read is in flight", &world.dispatcher, 1);
    assert!(world.shell.begin_quit());
    await_condition("the lock releases", || {
        WriterLock::acquire(&world.app_data).is_ok()
    });
    // The gate is still closed: the read can only have ended by the
    // registry's own cancellation reaching the dispatcher.
    await_condition("the cancel reaches the dispatcher", || {
        world.dispatcher.observed_cancels() == 1
    });
    assert_eq!(
        world.dispatcher.observed_cancels(),
        1,
        "the quit cancelled the read"
    );
    world.dispatcher.release();
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "the cancelled read was the only dispatch"
    );
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "the cancelled read was the only dispatch"
    );
}

// ── 9: vanished targets leave the retained pulses too ───────────────────

/// A target removed from the store leaves the retained pulses as well as the
/// targets, so a paused snapshot taken afterwards cannot resurrect it.
#[test]
fn d5_notifier_runtime_vanished_targets_leave_the_retained_pulses_too() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET, GONE]);
    await_info("both targets known", &world.runtime, |info| {
        info.targets.len() == 2
    });
    let store = world.shell.context.store();
    cli_core::remove_target(&store, GONE).expect("the fixture target goes");
    world.runtime.wake();
    await_info("the enumeration dropped it", &world.runtime, |info| {
        info.targets.len() == 1 && info.targets[0].target == TARGET
    });
    // Now the pause: its snapshot is built from the retained pulses — the
    // vanished target must not come back.
    world.shell.lock_now();
    world.shell.lock.set_protected(true);
    let info = await_info("paused", &world.runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    assert_eq!(
        info.targets
            .iter()
            .map(|pulse| pulse.target.as_str())
            .collect::<Vec<_>>(),
        vec![TARGET],
        "the paused snapshot does not resurrect the vanished target"
    );
}

// ── 10: the control's own semantics ─────────────────────────────────────

/// A wake that lands between the generation read and the wait is observed —
/// `Signal`, never a lost sleep; a past deadline answers at once (checked
/// subtraction, no wrap); the quit wins every wait; and a repeated fact
/// never wakes while a changed one does.
#[test]
fn d5_notifier_runtime_the_wake_between_the_generation_and_the_wait_is_never_lost() {
    let now = || SystemClock.now_ms();
    let control = RuntimeControl::new();
    let seen = control.generation();
    control.signal();
    assert!(
        matches!(
            control.wait_until(seen, now() + 3_600_000, now),
            Wait::Signal
        ),
        "a wake before the wait is not lost"
    );
    // A past deadline: at once, never a wrap.
    let seen = control.generation();
    assert!(matches!(
        control.wait_until(seen, now() - 1, now),
        Wait::Deadline
    ));
    // The quit wins, even over a past deadline.
    control.quit();
    assert!(matches!(
        control.wait_until(seen, now() - 1, now),
        Wait::Quit
    ));

    // A files-store lock alone is no wake; entering and leaving a protected
    // pause are.
    let control = RuntimeControl::new();
    control.apply_lock_state(true, false, 1);
    let quiet = control.generation();
    control.apply_lock_state(false, false, 2);
    assert_eq!(
        control.generation(),
        quiet,
        "files-store lock facts never wake the scheduler"
    );
    control.apply_lock_state(true, true, 3);
    assert_eq!(
        control.generation(),
        quiet + 1,
        "entering a protected pause wakes"
    );
    control.apply_lock_state(false, true, 4);
    assert_eq!(control.generation(), quiet + 2, "leaving it wakes");
    assert!(!control.protected_paused(), "the pause lifted");

    // A repeated fact is no wake; a changed protected one is.
    let control = RuntimeControl::new();
    control.apply_lock_state(true, true, 1);
    let quiet = control.generation();
    control.apply_lock_state(true, true, 2);
    assert_eq!(control.generation(), quiet, "a repeated update never wakes");
    control.apply_lock_state(false, true, 3);
    assert_eq!(control.generation(), quiet + 1, "a real change wakes");
    assert!(!control.protected_paused(), "the pause lifted");
}

/// History retention, the reviewer's exact counterexample: 100 protected
/// lock/unlock pairs overflow the bound, and the queue keeps the FIRST
/// pause, the FINAL unlock (the current verdict — never deleted) and the
/// bound, with hook order. A repeated pair is never restamped.
#[test]
fn d5_notifier_runtime_a_retained_protected_pause_survives_a_pending_overflow() {
    let control = RuntimeControl::new();
    control.apply_lock_state(true, true, 1);
    control.apply_lock_state(true, true, 5);
    assert_eq!(
        control.pending_facts().first(),
        Some(&(true, true, 1)),
        "an equal repeat never restamps the first paused since"
    );
    for i in 0..100u64 {
        control.apply_lock_state(true, true, 2 * i + 1);
        control.apply_lock_state(false, true, 2 * i + 2);
    }
    let facts = control.pending_facts();
    assert_eq!(
        facts.first(),
        Some(&(true, true, 1)),
        "the first protected pause survives: {facts:?}"
    );
    assert_eq!(
        facts.last(),
        Some(&(false, true, 200)),
        "the final unlock is the current verdict and is never deleted"
    );
    assert!(facts.len() <= 100, "the bound holds: {}", facts.len());
    assert!(
        facts.windows(2).all(|pair| pair[0] != pair[1]),
        "no equal facts stay adjacent"
    );
}

/// The refusal spacing is the cycle's own rule around the attempt:
/// max(start+60s, end+15s).
#[test]
fn d5_notifier_runtime_the_refusal_spacing_is_the_cycle_s_rule() {
    assert_eq!(refusal_deadline(1_000, 2_000), 61_000);
    assert_eq!(refusal_deadline(1_000, 50_000), 65_000);
}

/// A REAL attach after the reviewer's 100 protected pairs: the replayed
/// final unlock opens the cycle and forces exactly one catch-up — the
/// first cycle reads, and a wake later (the cache still young) reads
/// nothing more. Mixed files/protected facts behave the same.
#[test]
fn d5_notifier_runtime_a_real_attach_after_100_pairs_opens_and_catches_up_exactly_once() {
    let pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    for i in 0..100u64 {
        runtime.apply_lock_state(true, true, 2 * i + 1);
        runtime.apply_lock_state(false, true, 2 * i + 2);
    }
    runtime.apply_lock_state(true, false, 999);
    runtime.apply_lock_state(false, false, 1_000);
    let sink = sink_of(&runtime, pieces.events.clone());
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    await_calls("the replayed unlock's catch-up read", &pieces.dispatcher, 1);
    runtime.wake();
    // A bounded window over the still-young cache: a surviving forced flag
    // would dispatch again at once; exactly once means it never does.
    let mut strikes = 0;
    while strikes < 200 {
        assert_eq!(
            pieces.dispatcher.call_count(),
            1,
            "a second forced read appeared — not exactly once"
        );
        strikes += 1;
        std::thread::park_timeout(Duration::from_millis(2));
    }
    assert_eq!(
        pieces.dispatcher.call_count(),
        1,
        "the catch-up ran exactly once"
    );
}

/// The latest locked pair stays paused, with ITS OWN since — the pause was
/// lifted by the last unlock before it, so its stamp is its own start,
/// never a restamp of the first pair's.
#[test]
fn d5_notifier_runtime_the_latest_locked_pair_stays_paused_with_its_own_since() {
    let pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    for i in 0..99u64 {
        runtime.apply_lock_state(true, true, 2 * i + 1);
        runtime.apply_lock_state(false, true, 2 * i + 2);
    }
    runtime.apply_lock_state(true, true, 199);
    let sink = sink_of(&runtime, pieces.events.clone());
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    let info = await_info("paused", &runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    let NotifierState::Paused { since } = info.state else {
        panic!("{info:?}")
    };
    assert_eq!(since, 199, "the latest pause carries its own start");
    assert_eq!(
        pieces.dispatcher.call_count(),
        0,
        "no read behind the pause"
    );
}

/// A spawn failure leaves the honest fixed refusal in the info AND in the
/// service access — never "starting" forever.
#[test]
fn d5_notifier_runtime_a_spawn_failure_publishes_an_honest_fixed_refusal() {
    // The store never matters: the failure happens before any spawn.
    let _pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    let error = runtime.simulated_spawn_failure();
    assert_eq!(error.to_string(), super::START_FAILED);
    let info = runtime.info().expect("the failure was published");
    let NotifierState::StoreRefused { reason } = info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.code.as_deref(), Some(codes::INTERNAL));
    assert_eq!(reason.message, super::START_FAILED);
    let service = runtime
        .service()
        .err()
        .expect("no service behind the failure");
    assert_eq!(
        service.message,
        super::START_FAILED,
        "the same honest answer"
    );
}

/// A scheduler failure's cleanup: every retained handle goes (the exclusive
/// lock releases), the control detaches, and the safe fixed refusal is the
/// published answer — the panic payload never reaches it.
#[test]
fn d5_notifier_runtime_a_scheduler_failure_cleans_every_retained_handle() {
    let pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    let sink: Arc<dyn Fn(SinkEvent) + Send + Sync> =
        Arc::from(sink_of(&runtime, pieces.events.clone()));
    // A real exclusive service, retained the way the thread retains it.
    let key = crate::notifier::inbox::StoreKey::from_bytes(
        &config_store_identifier(&pieces.config_root).expect("the root resolves"),
    )
    .expect("a declared key");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(&pieces.app_data, key)
            .expect("the fixture service opens"),
    );
    runtime.retain_service_for_test(Arc::clone(&service));
    runtime
        .service()
        .expect("the retained service is the access");
    let clock: Arc<dyn Clock> = Arc::clone(&pieces.clock) as Arc<dyn Clock>;
    runtime.wind_down_failed(&clock, &sink);
    let info = runtime.info().expect("the failure was published");
    let NotifierState::StoreRefused { reason } = info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.message, super::CYCLE_FAILED);
    let refused = runtime.service().err().expect("the service handle went");
    assert_eq!(refused.message, super::CYCLE_FAILED);
    drop(service);
    await_condition("the exclusive lock releases", || {
        WriterLock::acquire(&pieces.app_data).is_ok()
    });
}

/// The wait honors clock steps: a step forward past the deadline answers
/// Deadline at the real span (checked subtraction, no wrap); a step back
/// re-arms without spinning and a wake still ends it — no long sleeps.
#[test]
fn d5_notifier_runtime_the_wait_honors_clock_steps_without_wrap_or_spin() {
    let base = SystemClock.now_ms();
    let now = Arc::new(AtomicU64::new(base));
    // Forward: the deadline lies 150 real ms out; the clock steps far past
    // it after 50 ms. The wait answers Deadline at its own span, wrapped by
    // nothing: the re-check reads the stepped clock.
    let control = RuntimeControl::new();
    let seen = control.generation();
    let step = Arc::clone(&now);
    let began = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::park_timeout(Duration::from_millis(50));
            step.fetch_add(10_000, SeqCst);
        });
        let wait = control.wait_until(seen, base + 150, || now.load(SeqCst));
        assert!(matches!(wait, Wait::Deadline), "{wait:?}");
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "the forward step answered at the span, never wrapped"
        );
    });
    // Backward: the deadline is re-armed against a stepped-back clock —
    // bounded recompute, no wrap, no spin — and a wake still ends the wait
    // at once instead of sleeping the re-armed span. The clock first reads
    // its base again: the forward half's step is undone.
    now.store(base, SeqCst);
    let control = RuntimeControl::new();
    let seen = control.generation();
    let step = Arc::clone(&now);
    let began = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::park_timeout(Duration::from_millis(50));
            step.fetch_sub(10_000, SeqCst);
        });
        let control = &control;
        scope.spawn(move || {
            std::thread::park_timeout(Duration::from_millis(300));
            control.signal();
        });
        let wait = control.wait_until(seen, base + 150, || now.load(SeqCst));
        assert!(matches!(wait, Wait::Signal), "{wait:?}");
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "the stepped-back wait stayed bounded and the wake ended it"
        );
    });
}

#[test]
fn d5_notifier_runtime_a_quit_rejects_an_inbox_commit_too() {
    let pieces = pieces(&[TARGET], true);
    let key = super::StoreKey::from_bytes(&config_store_identifier(&pieces.config_root).unwrap())
        .unwrap();
    let service = super::NotifierService::open(&pieces.app_data, key).unwrap();
    let runtime = NotifierRuntime::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let received = Arc::clone(&events);
    let sink: Arc<dyn Fn(SinkEvent) + Send + Sync> = Arc::from(Box::new(move |event| {
        lock(&received).push(event);
    })
        as Box<dyn Fn(SinkEvent) + Send + Sync>);
    let clock: Arc<dyn Clock> = pieces.clock.clone();
    runtime.quit();
    // Even a valid durable snapshot must not become a new Inbox publication
    // after quit. Pulse and Inbox share the same linearization boundary.
    // A post-quit publication is no answer at all: nothing fresh.
    runtime.publish(
        &clock,
        Some(&service),
        Some(NotifierInfo {
            state: NotifierState::NoTargets,
            targets: Vec::new(),
        }),
        None,
        None,
        None,
        &sink,
    );
    assert!(lock(&events).is_empty(), "no post-quit publication");
    assert!(runtime.info().is_err(), "no pulse committed either");
}

#[test]
fn d5_notifier_runtime_files_first_history_preserves_the_protected_catch_up() {
    let pieces = pieces(&[TARGET], true);
    let key = super::StoreKey::from_bytes(&config_store_identifier(&pieces.config_root).unwrap())
        .unwrap();
    let service = Arc::new(super::NotifierService::open(&pieces.app_data, key).unwrap());
    let registry = Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>);
    let clock = Arc::clone(&pieces.clock);
    let cycle = Arc::new(super::NotifierCycle::new(
        Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
        registry,
        service,
        Box::new(move || clock.now_ms()),
    ));
    cycle.run_cycle().unwrap();
    assert_eq!(pieces.dispatcher.call_count(), 1);
    let control = RuntimeControl::new();
    control.apply_lock_state(false, false, 0);
    control.apply_lock_state(true, true, 1);
    control.apply_lock_state(false, true, 2);
    for i in 0..200 {
        control.apply_lock_state(i % 2 == 0, false, 10 + i);
    }
    let facts = control.pending_facts();
    assert!(
        facts.contains(&(true, true, 1)),
        "the first fact was NOT the pause: {facts:?}"
    );
    assert!(facts.len() <= 6, "semantic history stays bounded");
    control.attach(&cycle);
    let caught_up = cycle.run_cycle().unwrap();
    assert_eq!(caught_up.info.state, NotifierState::Running);
    assert_eq!(
        pieces.dispatcher.call_count(),
        2,
        "history forces the young-cache catch-up"
    );
    cycle.run_cycle().unwrap();
    assert_eq!(pieces.dispatcher.call_count(), 2, "one catch-up only");
}

#[test]
fn d5_notifier_runtime_wait_budget_counts_monotonic_time_and_suspend() {
    struct FixedClock {
        wall: u64,
        mono: u64,
        sleep: u64,
    }
    impl Clock for FixedClock {
        fn now_ms(&self) -> u64 {
            self.wall
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono
        }
        fn with_sleep_ms(&self) -> u64 {
            self.sleep
        }
        fn awake_ms(&self) -> u64 {
            self.mono
        }
    }
    let began = crate::ops::Stamp {
        wall_ms: 1_000_000,
        monotonic_ms: 10,
    };
    // No sleeps advance these clocks. In both backward-step cases the full
    // cycle budget already elapsed, either awake or suspended; wall time
    // must not re-arm it. A forward wall step also counts in full.
    for clock in [
        FixedClock {
            wall: 1_000,
            mono: 60_011,
            sleep: 20,
        },
        FixedClock {
            wall: 1_000,
            mono: 10,
            sleep: 60_021,
        },
        FixedClock {
            wall: 1_060_001,
            mono: 10,
            sleep: 20,
        },
    ] {
        let runtime = Arc::new(NotifierRuntime::new());
        let waiting = Arc::clone(&runtime);
        let clock: Arc<dyn Clock> = Arc::new(clock);
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tx.send(waiting.wait_until(&clock, 0, 1_060_000, (began, 20)))
                .unwrap();
        });
        let answer = rx.recv_timeout(LONG);
        runtime.quit(); // A broken wait is released before the hang guard fails.
        thread.join().unwrap();
        assert!(
            !answer.unwrap(),
            "elapsed budget ends in Deadline, not Quit"
        );
    }
}

#[test]
fn d5_notifier_runtime_b24_a_foreground_contact_reenters_service_and_hints_once() {
    let pieces = pieces(&["prod"], true);
    let runtime = start(&pieces);
    await_condition("the first pulse", || {
        runtime
            .info()
            .is_ok_and(|info| info.targets.iter().any(|row| row.target == "prod"))
    });
    let before = lock(&pieces.events).len();
    // The actual started sink calls service() before logging the hint.
    // Holding RuntimeInner across emit would deadlock this call; the
    // existing event-driven guard fails it after LONG instead of hanging.
    let recorded = within("the contact sink re-entering service", {
        let runtime = Arc::clone(&runtime);
        move || runtime.record_contact("prod", 9_000_000_000_000)
    });
    assert!(recorded.expect("recorded"), "the presented contact changed");
    let info = runtime.info().expect("published");
    let row = info
        .targets
        .iter()
        .find(|row| row.target == "prod")
        .expect("the row");
    assert_eq!(row.last_contact, Some(9_000_000_000_000));
    let events_after = lock(&pieces.events).len();
    assert_eq!(
        events_after,
        before + 1,
        "exactly one payloadless pulse hint: {events_after} after {before}"
    );
    // An older stamp is a monotone no-op: no rewind, no second hint.
    assert!(!runtime
        .record_contact("prod", 8_000_000_000_000)
        .expect("recorded"),);
    let events_after = lock(&pieces.events).len();
    assert_eq!(events_after, before + 1);
    runtime.quit();
}

#[test]
fn d5_notifier_runtime_b24_a_disabled_target_still_exposes_the_persisted_contact() {
    let pieces = pieces(&["prod"], true);
    let runtime = start(&pieces);
    await_condition("the first pulse", || {
        runtime
            .info()
            .is_ok_and(|info| info.targets.iter().any(|row| row.target == "prod"))
    });
    let service = runtime.service().expect("the exclusive service");
    service.toggle_set("prod", None, false).expect("the toggle");
    runtime
        .record_contact("prod", 9_000_000_000_000)
        .expect("recorded");
    runtime.wake();
    await_condition("the disabled pulse keeps the durable contact", || {
        runtime.info().is_ok_and(|info| {
            info.targets.iter().any(|row| {
                row.target == "prod" && !row.enabled && row.last_contact == Some(9_000_000_000_000)
            })
        })
    });
}

#[test]
fn d5_notifier_runtime_b24_the_presented_contact_never_rewinds_under_the_control_guard() {
    // Deterministic reverse publication, guard-bounded: A commits 100 and
    // presents, B commits 200 and presents, A's late presents-100 lands —
    // the published stamp stays 200 and the older answer emits nothing.
    let control = RuntimeControl::new();
    let row = apprafter_desktop_ipc::TargetPulse {
        target: "prod".into(),
        health: apprafter_core::status::Health::Unknown,
        approvals: None,
        approvals_unknown_reason: None,
        reach: None,
        platform_version: None,
        checked_at: None,
        last_contact: None,
        next_check: None,
        enabled: true,
    };
    control.commit(
        Some(NotifierInfo {
            state: NotifierState::Running,
            targets: vec![row],
        }),
        Freshness::Unknown,
        None,
        None,
        None,
    );
    assert_eq!(
        control.present_contact("prod", Some(100)),
        vec![SinkEvent::Pulse]
    );
    assert_eq!(
        control.present_contact("prod", Some(200)),
        vec![SinkEvent::Pulse]
    );
    assert!(
        control.present_contact("prod", Some(100)).is_empty(),
        "the late presents-100 rewinds nothing and emits nothing"
    );
    let info = control.info().expect("published");
    assert_eq!(info.targets[0].last_contact, Some(200));
}

#[test]
fn d5_notifier_runtime_b24_sequential_quit_admission_evidence_for_the_contact_write() {
    let pieces = pieces(&[TARGET], true);
    let runtime = start(&pieces);
    await_condition("the first pulse", || {
        runtime
            .info()
            .is_ok_and(|info| info.targets.iter().any(|row| row.target == TARGET))
    });
    let service = runtime.service().expect("the exclusive service");
    assert!(runtime
        .record_contact(TARGET, 9_000_000_000_000)
        .expect("recorded"),);
    runtime.quit();
    // Past the quit's own verdict no call attempts a lookup or IO: the
    // typed refusal answers and the durable frame holds exactly the
    // pre-quit commit (a held commit lands whole, never partially).
    assert!(runtime.record_contact(TARGET, 9_500_000_000_000).is_err());
    let saved = service
        .observation(TARGET, 60_000)
        .expect("readable")
        .expect("a frame");
    assert_eq!(saved.last_contact, Some(9_000_000_000_000));
}

// ── WI-819: the toggle write's acknowledgement ───────────────────────────
//
// The REAL handler's proofs (NOTE-1492): a durable write merges its fresh
// verdict into the CURRENTLY published info under the control's one guard,
// ordered by the service's own write sequence, with the toggle epoch
// refusing every cycle report still in flight. No status read runs for an
// ack; failed writes, unknown targets, settings-unreadable stores and a
// quitting runtime stay honest.

/// The toggle file's exact path for a world's CONFIG identity.
fn toggle_file_of(world: &ShellWorld) -> std::path::PathBuf {
    let key = super::StoreKey::from_bytes(
        &config_store_identifier(&world.config_root).expect("the root resolves"),
    )
    .expect("the key validates");
    world
        .app_data
        .join("notifier")
        .join(format!("targets-{}.json", key.hex()))
}

#[test]
fn d5_notifier_toggle_readback_the_real_handler_publishes_the_new_verdict() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let first = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let pulse = first
        .targets
        .iter()
        .find(|row| row.target == TARGET)
        .expect("the target's pulse");
    assert!(pulse.enabled, "the default-on verdict");
    assert_eq!(world.dispatcher.call_count(), 1, "one read for one target");

    // OFF through the REAL handler: the ack merges the fresh verdict and
    // hints it, and the woken catch-up runs no read for it.
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), false)
        .expect("the durable write");
    let off = await_info("the OFF ack", &world.runtime, |info| {
        matches!(info.state, NotifierState::NoTargets)
            && info.targets.iter().all(|row| !row.enabled)
    });
    assert!(
        off.targets.iter().any(|row| row.target == TARGET),
        "the disabled row stays published, not dropped"
    );

    // ON again: the verdict returns through the same handler.
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), true)
        .expect("the durable write");
    await_info("the ON ack", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .iter()
                .any(|row| row.target == TARGET && row.enabled)
    });
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "no cluster read ran for either ack or catch-up"
    );
}

#[test]
fn d5_notifier_toggle_readback_a_held_cycle_publication_cannot_overwrite_the_fresh_verdict() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let _ = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    // The next cycle wakes on the aged deadline and holds INSIDE its read —
    // its report is computed under the old verdict and still in flight.
    world.dispatcher.hold_reads();
    world.clock.advance(60_001);
    world.runtime.wake();
    await_calls("the held cycle entered its read", &world.dispatcher, 2);

    // The write lands mid-flight: the fresh verdict publishes at once.
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), false)
        .expect("the durable write");
    let fresh = await_info("the OFF verdict while held", &world.runtime, |info| {
        matches!(info.state, NotifierState::NoTargets)
            && info.targets.iter().all(|row| !row.enabled)
    });

    // The held read answers: the stale report is refused whole, and the
    // woken re-run — never a read, the target is disabled — publishes the
    // world's newer facts around the same verdict.
    let events_at = lock(&world.events).len();
    world.dispatcher.release();
    await_condition("the woken cycle republished", || {
        lock(&world.events).len() > events_at
    });
    let settled = world.runtime.info().expect("the settled answer");
    assert!(
        matches!(settled.state, NotifierState::NoTargets)
            && settled.targets.iter().all(|row| !row.enabled),
        "the stale ON verdict never landed: {settled:?}"
    );
    assert_eq!(
        world.dispatcher.call_count(),
        2,
        "the held read and no further one"
    );
    assert!(
        settled
            .targets
            .iter()
            .find(|row| row.target == TARGET)
            .and_then(|row| row.last_contact)
            .unwrap_or(0)
            >= fresh
                .targets
                .iter()
                .find(|row| row.target == TARGET)
                .and_then(|row| row.last_contact)
                .unwrap_or(0),
        "the newer contact stamp around the same verdict survived"
    );
}

#[test]
fn d5_notifier_toggle_readback_two_writers_publish_in_durable_order() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let _ = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    // Two REAL durable writes on the one exclusive service; their verdicts
    // are each read right after their own write, as the handler does.
    let service = world.runtime.service().expect("the attached service");
    let off = service
        .toggle_set(TARGET, None, false)
        .expect("the OFF write");
    let ctx = world.shell.context.clone();
    let verdict_off = super::toggle_verdict(&ctx, &service).expect("the OFF verdict");
    let on = service
        .toggle_set(TARGET, None, true)
        .expect("the ON write");
    let verdict_on = super::toggle_verdict(&ctx, &service).expect("the ON verdict");
    assert!(off < on, "the sequences order the writes");

    // The acks race: the LATER durable write's commit lands first, then the
    // stale one arrives. The stale sequence is dropped — the durable ON
    // stands, published.
    world.runtime.refresh_toggles(on, Some(verdict_on));
    world.runtime.refresh_toggles(off, Some(verdict_off));
    let info = world.runtime.info().expect("the answer");
    assert!(
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .iter()
                .any(|row| row.target == TARGET && row.enabled),
        "the stale OFF commit never rewound the durable ON: {info:?}"
    );
    assert!(
        service.toggle_snapshot().enabled(TARGET, None),
        "the durable verdict is the later write's"
    );
}

#[test]
fn d5_notifier_toggle_readback_a_refused_write_publishes_nothing() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let _ = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let file = toggle_file_of(&world);
    std::fs::write(&file, b"not json").expect("the corrupt bytes");
    let events_before = lock(&world.events).len();

    // The REAL handler answers the store's own refusal and publishes nothing.
    let error = crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), false)
        .expect_err("the corrupt store refuses");
    assert_eq!(error.code.as_deref(), Some(codes::INTERNAL), "{error:?}");
    let info = world.runtime.info().expect("the answer stands");
    assert!(
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .iter()
                .any(|row| row.target == TARGET && row.enabled),
        "the refused write changed nothing: {info:?}"
    );
    assert_eq!(
        lock(&world.events).len(),
        events_before,
        "no hint for a refused write"
    );

    // The corrupt file's own verdict, from the woken cycle past its deadline:
    // all-off.
    world.clock.advance(70_000);
    world.runtime.wake();
    let unreadable = await_info("the settings-unreadable cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::SettingsUnreadable)
    });
    assert!(
        unreadable.targets.iter().all(|row| !row.enabled),
        "every target answers off: {unreadable:?}"
    );
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "an all-off world reads nothing more"
    );
    // No auto-repair: the user's bytes stand and the handler still refuses.
    assert_eq!(
        std::fs::read(&file).expect("the bytes").as_slice(),
        b"not json",
        "the corrupt file was left alone"
    );
    assert!(
        crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), true).is_err(),
        "the store still refuses mutations"
    );
}

#[test]
fn d5_notifier_toggle_readback_an_unknown_target_is_never_invented() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let before = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    // The store takes any name; the inventory does not list this one.
    crate::read_commands::notifier_set_target(&world.shell, "ghost".into(), false)
        .expect("the preference persists");
    let info = world.runtime.info().expect("the answer");
    assert!(
        info.targets.iter().all(|row| row.target != "ghost"),
        "no row was invented for the unknown name: {info:?}"
    );
    assert_eq!(info.targets.len(), before.targets.len(), "nothing added");
    // The persisted preference is real, but the next natural cycle still
    // lists only the inventory, with its verdict unchanged.
    let service = world.runtime.service().expect("the attached service");
    assert!(!service.toggle_snapshot().enabled("ghost", None));
    world.clock.advance(70_000);
    let later = await_info("the natural cycle", &world.runtime, |info| {
        info.targets.iter().all(|row| row.target != "ghost")
    });
    assert!(
        later
            .targets
            .iter()
            .any(|row| row.target == TARGET && row.enabled),
        "the known target's verdict stands: {later:?}"
    );
}

#[test]
fn d5_notifier_toggle_readback_a_quitting_runtime_writes_nothing_more() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let _ = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    assert!(world.shell.begin_quit());
    let error = crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), false)
        .expect_err("the quit refuses further work");
    assert_eq!(
        error.code.as_deref(),
        Some("apprafter::desktop::closing"),
        "{error:?}"
    );
    // Once the thread has released the store, the durable truth shows no
    // preference: the refused write never happened.
    let key = super::StoreKey::from_bytes(
        &config_store_identifier(&world.config_root).expect("the root resolves"),
    )
    .expect("the key validates");
    await_condition("the store reopens after the quit", || {
        super::NotifierService::open(&world.app_data, key.clone()).is_ok()
    });
    let reopened = super::NotifierService::open(&world.app_data, key).expect("the reopened store");
    assert!(
        reopened.toggle_snapshot().enabled(TARGET, None),
        "no OFF row was persisted past the quit"
    );
}

#[test]
fn d5_notifier_toggle_readback_a_disabled_target_is_never_read_until_the_write_wakes_it() {
    // OFF with no first Status: the preference is seeded through the REAL
    // store before the runtime opens, so the very first cycle answers a
    // disabled world without reading anything.
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], false, false);
    let key = super::StoreKey::from_bytes(
        &config_store_identifier(&world.config_root).expect("the root resolves"),
    )
    .expect("the key validates");
    let seeder = super::NotifierService::open(&world.app_data, key).expect("the store opens");
    seeder
        .toggle_set(TARGET, None, false)
        .expect("the seeded preference");
    drop(seeder);
    let sink = sink_of(&world.runtime, world.events.clone());
    world
        .runtime
        .start(RuntimeStart {
            context: world.shell.context.clone(),
            registry: Arc::clone(&world.shell.reads),
            app_data_root: world.app_data.clone(),
            clock: world.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    let first = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::NoTargets)
    });
    assert!(
        first
            .targets
            .iter()
            .any(|row| row.target == TARGET && !row.enabled),
        "the disabled row publishes: {first:?}"
    );
    assert_eq!(world.dispatcher.call_count(), 0, "no status ever ran");

    // The REAL handler turns it ON: the woken catch-up reads the target once.
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), true)
        .expect("the durable write");
    await_info("the ON verdict", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .iter()
                .any(|row| row.target == TARGET && row.enabled)
    });
    await_calls("the woken catch-up read", &world.dispatcher, 1);
    assert_eq!(
        world.dispatcher.call_count(),
        1,
        "exactly the woken catch-up's one read"
    );
}

// ── WI-902: the authoritative freshness snapshot for the tray ────────────
//
// The published generation's own presentation validity, judged at explicit
// times: the accessor never polls, never reads a store, and never samples
// a clock of its own. Every pass here reads the SAME published generation
// the cycle committed — info and fresh set from one guard.

/// A minimal pulse with only the fields freshness reads.
fn pulse_of(target: &str, enabled: bool, checked_at: Option<u64>) -> TargetPulse {
    TargetPulse {
        target: target.to_string(),
        health: Health::Unknown,
        approvals: None,
        approvals_unknown_reason: None,
        reach: None,
        platform_version: None,
        checked_at,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

fn running_info(stamp: u64) -> NotifierInfo {
    NotifierInfo {
        state: NotifierState::Running,
        targets: vec![pulse_of(TARGET, true, Some(stamp))],
    }
}

fn paused_info(since: u64) -> NotifierInfo {
    NotifierInfo {
        state: NotifierState::Paused { since },
        targets: vec![pulse_of(TARGET, true, Some(1_000))],
    }
}

fn current_freshness(cadence: u64) -> Freshness {
    Freshness::Current(BTreeMap::from([(TARGET.to_string(), cadence)]))
}

fn snap_at(runtime: &NotifierRuntime, now_ms: u64) -> NotifierSnapshot {
    runtime
        .tray_snapshot(now_ms)
        .expect("the published snapshot answers")
}

fn unreachable_error() -> UiError {
    UiError {
        code: Some(codes::INTERNAL.to_string()),
        message: "fixture unreachable".into(),
        help: None,
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}

/// The normal 60 s cadence stays fresh well past one cadence (31 s and
/// 61 s), expires only strictly after three of its own cadences, and the
/// accessor answers from the published generation alone: no new poll, no
/// second dispatch, whatever the asked time.
#[test]
fn d5_notifier_freshness_a_running_generation_stays_fresh_past_one_cadence_and_expires_strictly_after_three(
) {
    let pieces = pieces(&[TARGET], true);
    let runtime = start(&pieces);
    let info = await_info("the first cycle", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let stamp = info.targets[0]
        .checked_at
        .expect("the first cycle's sampled stamp");
    for (age, fresh) in [
        (31_000u64, true),
        (61_000, true),
        (180_000, true),
        (180_001, false),
    ] {
        let snap = snap_at(&runtime, stamp.saturating_add(age));
        assert_eq!(
            snap.info.state, info.state,
            "the snapshot carries the published generation's own info"
        );
        assert_eq!(
            snap.fresh_targets.contains(TARGET),
            fresh,
            "age {age} ms: {snap:?}"
        );
        if fresh {
            assert_eq!(
                snap.fresh_targets.len(),
                1,
                "the enabled target is the whole fresh set: {snap:?}"
            );
        }
    }
    assert_eq!(
        pieces.dispatcher.call_count(),
        1,
        "no snapshot read re-polled the target"
    );
}

/// A real 300 s backoff maps to its own cadence: the fresh window is three
/// of THOSE, never a duration guessed from the pulse's next_check, and the
/// backoff itself reads nothing while it stands.
#[test]
fn d5_notifier_freshness_a_real_backoff_maps_to_the_300s_window_not_a_next_check_guess() {
    let pieces = pieces(&[TARGET], true);
    let runtime = start(&pieces);
    let first = await_info("the reached first cycle", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let first_stamp = first.targets[0]
        .checked_at
        .expect("the first cycle's sampled stamp");
    *lock(&pieces.dispatcher.reach) = ClusterReach::Unreachable {
        error: unreachable_error(),
    };
    for expected in 2..=12 {
        let cycle_at = first_stamp.saturating_add((expected as u64 - 1) * 61_000);
        pieces.clock.advance(61_000);
        runtime.wake();
        await_calls(
            &format!(
                "the unreachable streak reaching call {expected} (pre-wait count {})",
                pieces.dispatcher.call_count()
            ),
            &pieces.dispatcher,
            expected,
        );
        // Wait for cycle `expected` to finish observing and publish before advancing
        // the clock again so `expected + 1`'s advance cannot land before cycle
        // `expected` schedules its `next_check`.
        let _ = await_info("the unreachable cycle's publication", &runtime, |info| {
            matches!(info.state, NotifierState::Running)
                && info
                    .targets
                    .first()
                    .and_then(|row| row.checked_at)
                    .is_some_and(|stamp| stamp >= cycle_at)
        });
    }
    // The eleventh unreachable check armed the backoff: its publication is
    // the arming cycle's own.
    let armed_at = first_stamp.saturating_add(11 * 61_000);
    let armed = await_info("the arming cycle's publication", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .first()
                .and_then(|row| row.checked_at)
                .is_some_and(|stamp| stamp >= armed_at)
    });
    let stamp = armed.targets[0]
        .checked_at
        .expect("the arming cycle's sampled stamp");
    // While the backoff stands the deferred cycle reads nothing: a read
    // attempt would count itself before its gate wait.
    pieces.dispatcher.hold_reads();
    pieces.clock.advance(61_000);
    runtime.wake();
    std::thread::park_timeout(Duration::from_millis(200));
    assert_eq!(
        pieces.dispatcher.call_count(),
        12,
        "the armed backoff defers its read"
    );
    pieces.dispatcher.release();
    // The window is three of the target's OWN 300 s cadence — far past one.
    for (age, fresh) in [(31_000u64, true), (900_000, true), (900_001, false)] {
        let snap = snap_at(&runtime, stamp.saturating_add(age));
        assert_eq!(
            snap.fresh_targets.contains(TARGET),
            fresh,
            "age {age} ms under the 300 s cadence: {snap:?}"
        );
    }
    let snap = snap_at(&runtime, stamp.saturating_add(310_000));
    assert!(
        snap.fresh_targets.contains(TARGET),
        "310 s stays fresh: the cadence is the metadata's, not the next_check's"
    );
}

/// A protected pause's entry invalidates the fresh set before the paused
/// world renders; the unlock restores nothing — the set stays empty until
/// the forced catch-up's own genuine publication lands.
#[test]
fn d5_notifier_freshness_a_protected_pause_invalidates_and_the_unlock_stays_unknown_until_the_catchup(
) {
    let world = shell_world_of(ShellKind::FilesUnlocked, &[TARGET], true, false);
    let first = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let stamp = first.targets[0]
        .checked_at
        .expect("the first cycle's sampled stamp");
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .contains(TARGET),
        "the running generation is fresh"
    );
    // The protected flip: the lock lands, the protected store appears, the
    // recheck hears the protection.
    world.shell.lock_now();
    let store = locked_store(&world.config_root, &[]);
    world.shell.recheck();
    let paused = await_info("paused", &world.runtime, |info| {
        matches!(info.state, NotifierState::Paused { .. })
    });
    let NotifierState::Paused { since } = paused.state else {
        panic!("{paused:?}")
    };
    assert!(since > 0, "the pause carries its own historical stamp");
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .is_empty(),
        "the pre-protected-lock stamps present nothing fresh"
    );
    // The unlock's forced catch-up, held in flight: still nothing fresh.
    world.dispatcher.hold_reads();
    world
        .shell
        .unlock_with_password(secret(&store))
        .expect("the recovery key unlocks");
    await_calls("the held catch-up read", &world.dispatcher, 2);
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .is_empty(),
        "the unlock stays unknown until the catch-up publishes"
    );
    world.dispatcher.release();
    let again = await_info("running again", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let stamp_again = again.targets[0]
        .checked_at
        .expect("the catch-up's sampled stamp");
    assert!(
        snap_at(&world.runtime, stamp_again.saturating_add(31_000))
            .fresh_targets
            .contains(TARGET),
        "the genuine catch-up's generation is fresh again"
    );
}

/// A files-store app lock pauses nothing and invalidates nothing (owner
/// O-d1): the fresh set stands through the lock, and the lock's own cycles
/// republish fresh generations as before.
#[test]
fn d5_notifier_freshness_a_files_lock_preserves_the_presentation() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let first = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let stamp = first.targets[0]
        .checked_at
        .expect("the first cycle's sampled stamp");
    world.shell.lock_now();
    assert!(world.shell.lock.state().locked, "the files lock stands");
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .contains(TARGET),
        "a files lock invalidates no presentation"
    );
    world.clock.advance(61_000);
    world.runtime.wake();
    await_calls("the cycle ran during the lock", &world.dispatcher, 2);
    let later = await_info("the locked cycle's publication", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
            && info
                .targets
                .first()
                .and_then(|row| row.checked_at)
                .is_some_and(|seen| seen >= 61_000)
    });
    let stamp2 = later.targets[0]
        .checked_at
        .expect("the locked cycle's sampled stamp");
    assert!(
        snap_at(&world.runtime, stamp2.saturating_add(31_000))
            .fresh_targets
            .contains(TARGET),
        "the locked cycle's own generation is fresh"
    );
}

/// The held publication/lock race, at the control itself: a Running report
/// computed before a protected pause lands after the unlock — its info is
/// accepted (the existing verdict), its freshness demotes to Unknown; only
/// a report sampled after the pause's epoch restores the fresh set.
#[test]
fn d5_notifier_freshness_a_held_report_computed_before_a_pause_cannot_resurrect_freshness() {
    let control = RuntimeControl::new();
    let events = control
        .commit(
            Some(running_info(1_000)),
            current_freshness(60_000),
            None,
            None,
            Some(0),
        )
        .events;
    assert!(!events.is_empty(), "the first answer publishes");
    let (info, fresh) = control.published();
    assert_eq!(
        fresh
            .fresh_targets(info.as_ref().expect("the info"), 31_000)
            .len(),
        1
    );
    // The pause entry invalidates under the same hold and bumps the epoch.
    control.apply_lock_state(true, true, 2_000);
    let (_, fresh) = control.published();
    assert_eq!(fresh, Freshness::Unknown, "the pause invalidates at once");
    assert_eq!(control.pause_epoch(), 1);
    // The paused publication stores, and stays Unknown.
    let events = control
        .commit(
            Some(paused_info(2_000)),
            Freshness::Unknown,
            None,
            None,
            None,
        )
        .events;
    assert!(!events.is_empty(), "the paused answer publishes");
    // The unlock restores nothing.
    control.apply_lock_state(false, false, 3_000);
    assert_eq!(control.pause_epoch(), 1, "an unlock is not a pause entry");
    let (_, fresh) = control.published();
    assert_eq!(fresh, Freshness::Unknown);
    // The held pre-pause report lands after the unlock: accepted info,
    // demoted freshness — the race cannot resurrect.
    let events = control
        .commit(
            Some(running_info(1_000)),
            current_freshness(60_000),
            None,
            None,
            Some(0),
        )
        .events;
    assert!(!events.is_empty(), "the held info itself lands");
    let (info, fresh) = control.published();
    assert!(matches!(
        info.expect("the accepted info").state,
        NotifierState::Running
    ));
    assert_eq!(
        fresh,
        Freshness::Unknown,
        "a stale-epoch freshness can never land"
    );
    // The genuine catch-up, sampled after the pause's epoch, lands current.
    let events = control
        .commit(
            Some(running_info(9_000)),
            current_freshness(60_000),
            None,
            None,
            Some(1),
        )
        .events;
    assert!(!events.is_empty(), "the catch-up publishes");
    let (info, fresh) = control.published();
    assert_eq!(
        fresh
            .fresh_targets(info.as_ref().expect("the info"), 31_000)
            .len(),
        1,
        "the genuine publication is fresh"
    );
}

/// A disabled target is absent from the fresh set — and returns when the
/// durable preference re-enables it, its still-young observation standing.
#[test]
fn d5_notifier_freshness_a_disabled_target_is_absent_from_the_fresh_set() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let first = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let stamp = first.targets[0]
        .checked_at
        .expect("the first cycle's sampled stamp");
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), false)
        .expect("the durable write");
    let _ = await_info("the OFF verdict", &world.runtime, |info| {
        matches!(info.state, NotifierState::NoTargets)
            && info.targets.iter().all(|row| !row.enabled)
    });
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .is_empty(),
        "the disabled row is absent"
    );
    crate::read_commands::notifier_set_target(&world.shell, TARGET.into(), true)
        .expect("the durable write");
    // Toggle acceptance merges `enabled: true` into `info` immediately and wakes
    // the scheduler for catch-up; wait for the atomic snapshot to reflect the
    // re-enabled row's fresh observation (in case the OFF cycle already cleared
    // `freshness` before re-enabling).
    await_condition("the re-enabled row's observation lands fresh", || {
        let snap = snap_at(&world.runtime, stamp.saturating_add(31_000));
        matches!(snap.info.state, NotifierState::Running)
            && snap
                .info
                .targets
                .iter()
                .any(|row| row.target == TARGET && row.enabled)
            && snap.fresh_targets.contains(TARGET)
    });
    assert!(
        snap_at(&world.runtime, stamp.saturating_add(31_000))
            .fresh_targets
            .contains(TARGET),
        "the re-enabled row's still-young observation stands"
    );
}

/// Refusal answers are never numeric-current: the missing-store refusal
/// and a second instance publish snapshots with nothing fresh.
#[test]
fn d5_notifier_freshness_refusal_answers_are_never_numeric_current() {
    let refused = pieces(&[], false);
    let runtime = start(&refused);
    let _ = await_info("the refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert!(
        snap_at(&runtime, SystemClock.now_ms().saturating_add(31_000))
            .fresh_targets
            .is_empty(),
        "a store refusal claims nothing fresh"
    );
    let pieces = pieces(&[TARGET], true);
    let first = start(&pieces);
    await_service("the first instance opens", &first);
    let second = Arc::new(NotifierRuntime::new());
    let counted = Counting::new();
    let sink = sink_of(&second, Arc::new(Mutex::new(Vec::new())));
    second
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&counted) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the second runtime starts");
    let _ = await_info("the second instance's state", &second, |info| {
        matches!(info.state, NotifierState::SecondInstance)
    });
    assert!(
        snap_at(&second, pieces.clock.now_ms())
            .fresh_targets
            .is_empty(),
        "a second instance claims nothing fresh"
    );
}

/// A settings-unreadable word is never numeric-current, and a target whose
/// read failed this generation has no stamp: nothing fresh.
#[test]
fn d5_notifier_freshness_unreadable_settings_and_absent_stamps_claim_nothing_fresh() {
    let world = shell_world(ShellKind::FilesUnlocked, &[TARGET]);
    let _ = await_info("the first cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    let file = toggle_file_of(&world);
    std::fs::write(&file, b"not json").expect("the corrupt bytes");
    world.clock.advance(70_000);
    world.runtime.wake();
    let _ = await_info("the settings-unreadable cycle", &world.runtime, |info| {
        matches!(info.state, NotifierState::SettingsUnreadable)
    });
    assert!(
        snap_at(&world.runtime, world.clock.now_ms())
            .fresh_targets
            .is_empty(),
        "the unreadable-settings word claims nothing fresh"
    );
    // A target whose read failed this generation: the row publishes with no
    // stamp at all — never fresh, whatever the time.
    let pieces = pieces(&[TARGET], true);
    let counted = Counting::new();
    let runtime = start_with_registry(
        &pieces,
        Registry::new(Arc::clone(&counted) as Arc<dyn Dispatcher>),
    );
    let info = await_info("the failed-read answer", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    assert!(
        info.targets[0].checked_at.is_none(),
        "the failed read left no stamp: {info:?}"
    );
    assert!(
        snap_at(&runtime, SystemClock.now_ms())
            .fresh_targets
            .is_empty(),
        "an absent stamp is never fresh"
    );
}

// ── WI-980: the native approval-notice dispatch ──────────────────────────
//
// The carried notices of one accepted report reach the injected native
// transport under PER-TARGET admission, decided immediately before each
// transport call against the epochs the report ORIGINATED under and the
// facts of now; every suppression shape stays quiet. The transports here
// are synthetic; the owned-private-bus proof of the REAL adapter is
// tests/notifier_native_bus.rs.

/// One recorded transport call: the notice's target, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NoticeCall(String);

/// A shared recording of the synthetic transport's calls.
type NoticeLog = Arc<Mutex<Vec<NoticeCall>>>;

/// The first-call side effect slot: the mid-dispatch mutation fixture.
type FirstCallEffect = Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>;

/// A recording transport with a live preference switch and an optional
/// FIRST-call side effect: the fixture answers `Queued` with a fresh id,
/// exactly like the real adapter's shape, and a show is a QUEUE — the
/// owned-bus gate owns the arrival proof.
struct NoticeFixture {
    calls: NoticeLog,
    enabled: Arc<AtomicU64>,
    first_call: FirstCallEffect,
}

impl NoticeFixture {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            enabled: Arc::new(AtomicU64::new(1)),
            first_call: Arc::new(Mutex::new(None)),
        }
    }

    /// A side effect the transport performs on its FIRST call, before
    /// recording — the mid-dispatch mutation fixture: a toggle write, a
    /// protected lock or a quit lands INSIDE the batch.
    fn on_first_call(&self, effect: impl Fn() + Send + Sync + 'static) {
        *lock(&self.first_call) = Some(Box::new(effect));
    }

    fn hook(&self) -> NoticeHook {
        let calls = Arc::clone(&self.calls);
        let first_call = Arc::clone(&self.first_call);
        let enabled = Arc::clone(&self.enabled);
        NoticeHook::live(
            Arc::new(move |notice: &ApprovalNotice| {
                {
                    let mut first = lock(&first_call);
                    if let Some(effect) = first.take() {
                        effect();
                    }
                }
                lock(&calls).push(NoticeCall(notice.target.clone()));
                NoticeOutcome::Queued { id: 7 }
            }),
            Arc::new(move || enabled.load(SeqCst) != 0),
        )
    }

    fn calls(&self) -> Vec<String> {
        lock(&self.calls)
            .iter()
            .map(|NoticeCall(target)| target.clone())
            .collect()
    }

    fn await_calls(&self, what: &str, exactly: usize) {
        await_condition(what, || lock(&self.calls).len() >= exactly);
    }

    fn disable_preference(&self) {
        self.enabled.store(0, SeqCst);
    }
}

/// The two notices of one batch: one per target, the cycle's own shape.
fn two_target_notices() -> Vec<ApprovalNotice> {
    [
        ("prod", "prod: 1 change waits for your approval"),
        ("staging", "staging: 1 change waits for your approval"),
    ]
    .into_iter()
    .map(|(target, body)| ApprovalNotice {
        target: target.to_owned(),
        eligible: 1,
        title: "Approval needed".to_owned(),
        body: body.to_owned(),
    })
    .collect()
}

fn target_row(name: &str, enabled: bool) -> TargetPulse {
    TargetPulse {
        target: name.to_owned(),
        health: Health::Ok,
        approvals: None,
        approvals_unknown_reason: None,
        reach: None,
        platform_version: None,
        checked_at: None,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

/// Publish a Running word with both batch targets enabled, through the
/// very guard a report's publication uses, so each per-target admission
/// reads a real published row.
fn publish_enabled_rows(runtime: &NotifierRuntime, staging_enabled: bool) {
    let publication = runtime.control.commit(
        Some(NotifierInfo {
            state: NotifierState::Running,
            targets: vec![
                target_row(TARGET, true),
                target_row("staging", staging_enabled),
            ],
        }),
        Freshness::Unknown,
        None,
        None,
        None,
    );
    assert!(publication.accepted, "the fixture word publishes");
}

/// The positive path, end to end on the real service → runtime →
/// transport route: a baseline cycle (the first comparable read's plans
/// are initial markers) stays quiet; ONE later cycle whose commit
/// genuinely newly persists TWO eligible approvals carries exactly one
/// generic notice for the target and dispatches it once, with the exact
/// B100 words; the duplicate cycle after it adds nothing; and the durable
/// inbox keeps every row — delivery never touches durability.
#[test]
fn d5_notifier_runtime_wi980_two_new_approvals_deliver_one_generic_notice() {
    let pieces = pieces(&[TARGET], true);
    pieces.dispatcher.set_plans(true);
    let fixture = NoticeFixture::new();
    let runtime = {
        let runtime = Arc::new(NotifierRuntime::new());
        // The hook is injected once, before the start — the production
        // order the shell's wiring will follow.
        assert!(
            runtime.set_notice_hook(fixture.hook()),
            "the hook wires before the start"
        );
        let sink = sink_of(&runtime, pieces.events.clone());
        runtime
            .start(RuntimeStart {
                context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
                registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
                app_data_root: pieces.app_data.clone(),
                clock: pieces.clock.clone(),
                sink,
            })
            .expect("the runtime starts");
        runtime
    };

    // Cycle 1: the baseline read carries plans, so they persist as
    // initial markers — inbox-only facts, no notice, no delivery.
    await_calls("the baseline cycle reads", &pieces.dispatcher, 1);
    await_info("the baseline answer", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    await_service("the baseline dispatch settled", &runtime);
    assert!(
        fixture.calls().is_empty(),
        "a baseline-only read never delivers: {:?}",
        fixture.calls()
    );

    // Cycle 2: plan-1 repeats (a duplicate), plan-2 and plan-3 are NEW.
    // Two genuinely new approvals for ONE target fold into ONE notice.
    pieces
        .dispatcher
        .set_plan_set(&["plan-1", "plan-2", "plan-3"]);
    pieces.clock.advance(61_000);
    runtime.wake();
    fixture.await_calls("the new approvals deliver", 1);
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "two new approvals are exactly one generic notice for the target"
    );

    // Cycle 3: the same plans — nothing is genuinely new, nothing delivers.
    pieces.clock.advance(61_000);
    runtime.wake();
    await_calls("the duplicate cycle reads", &pieces.dispatcher, 3);
    std::thread::park_timeout(Duration::from_millis(100));
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "a duplicate cycle delivers nothing more"
    );

    // The inbox stayed durable across every delivery: the baseline's
    // initial marker and both new approvals are all still there.
    let service = runtime.service().expect("the service is open");
    let snapshot = service
        .snapshot(SystemClock.now_ms())
        .expect("the snapshot");
    let approvals = snapshot
        .items
        .iter()
        .filter(|item| item.kind == InboxKind::Approval)
        .count();
    assert_eq!(
        approvals, 3,
        "the initial marker and both new approvals stayed durable"
    );

    // The runtime quits cleanly with the hook alive.
    runtime.quit();
}

/// Per-target admission, mid-batch mutations: the FIRST transport call's
/// own side effect — a real ordered toggle write, a protected lock, the
/// quit — stops the SECOND target, and the same gates pass a fresh
/// dispatch afterwards, proving the refusal was the moved world, not a
/// stuck one. A disabled target in the published word is refused on its
/// own, and a FILES-mode lock (a lock without protection) refuses
/// nothing: its notices flow exactly as unlocked (O-d1).
#[test]
fn d5_notifier_runtime_wi980_per_target_admission_re_evaluates_mid_batch() {
    // ── a toggle write during the first call stops the second target ──
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, true);
    let fixture = NoticeFixture::new();
    let writer = Arc::clone(&runtime);
    fixture.on_first_call(move || {
        // The REAL acknowledgement route a preference write takes: an
        // ordered toggle commit, which advances the toggle epoch the
        // dispatch's second admission reads.
        writer.refresh_toggles(
            1,
            Some(super::toggle::ToggleVerdict {
                settings_unreadable: false,
                enabled: Vec::new(),
            }),
        );
    });
    assert!(runtime.set_notice_hook(fixture.hook()), "the hook wires");
    runtime.dispatch_approval_notices(true, 0, 0, &two_target_notices());
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "the toggle write during the first call stops the second target"
    );
    // A FRESH-epoch dispatch delivers what stayed: the refusal was the
    // moved toggle epoch, never a permanent state.
    let fresh = two_target_notices().remove(1);
    runtime.dispatch_approval_notices(true, 1, 0, std::slice::from_ref(&fresh));
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned(), "staging".to_owned()],
        "the fresh-epoch retry delivers the surviving target"
    );
    runtime.quit();

    // ── a protected lock during the first call stops the second target ──
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, true);
    let fixture = NoticeFixture::new();
    let locker = Arc::clone(&runtime);
    fixture.on_first_call(move || {
        locker.apply_lock_state(true, true, 5_000);
    });
    assert!(runtime.set_notice_hook(fixture.hook()), "the hook wires");
    runtime.dispatch_approval_notices(true, 0, 0, &two_target_notices());
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "the protected lock during the first call stops the second target"
    );
    // The lock lifts; the pause epoch it moved STAYS moved: the old epoch
    // cannot send even unlocked, and only the CURRENT epoch's dispatch
    // delivers.
    runtime.apply_lock_state(false, false, 6_000);
    let stale = two_target_notices().remove(1);
    runtime.dispatch_approval_notices(true, 0, 0, std::slice::from_ref(&stale));
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "the old pause epoch cannot send after a protected lock and unlock"
    );
    runtime.dispatch_approval_notices(true, 0, 1, std::slice::from_ref(&stale));
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned(), "staging".to_owned()],
        "the current pause epoch's own dispatch delivers"
    );
    runtime.quit();

    // ── the quit during the first call stops the second target ──
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, true);
    let fixture = NoticeFixture::new();
    let quitter = Arc::clone(&runtime);
    fixture.on_first_call(move || {
        quitter.quit();
    });
    assert!(runtime.set_notice_hook(fixture.hook()), "the hook wires");
    runtime.dispatch_approval_notices(true, 0, 0, &two_target_notices());
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "the quit during the first call stops the second target"
    );

    // ── a target disabled in the published word is refused on its own ──
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, false);
    let fixture = NoticeFixture::new();
    assert!(runtime.set_notice_hook(fixture.hook()), "the hook wires");
    runtime.dispatch_approval_notices(true, 0, 0, &two_target_notices());
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned()],
        "the disabled target's notice is refused per target"
    );
    runtime.quit();

    // ── a FILES-mode lock (locked, unprotected) refuses NOTHING ──
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, true);
    let fixture = NoticeFixture::new();
    assert!(runtime.set_notice_hook(fixture.hook()), "the hook wires");
    runtime.apply_lock_state(true, false, 7_000);
    runtime.dispatch_approval_notices(true, 0, 0, &two_target_notices());
    assert_eq!(
        fixture.calls(),
        vec![TARGET.to_owned(), "staging".to_owned()],
        "a files lock keeps the batch's generic notices flowing (O-d1)"
    );
    runtime.quit();
}

/// The suppression shapes at the dispatcher itself: a refused
/// (never accepted) publication, the quit, a standing protected pause,
/// the `osNotify` preference off, and the explicit unavailable
/// capability each deliver nothing — while the same open gates deliver
/// the positive control.
#[test]
fn d5_notifier_runtime_wi980_the_dispatch_gate_suppresses_every_refused_shape() {
    let runtime = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&runtime, true);
    let fixture = NoticeFixture::new();
    let notice = ApprovalNotice {
        target: TARGET.to_owned(),
        eligible: 1,
        title: "Approval needed".to_owned(),
        body: "prod: 1 change waits for your approval".to_owned(),
    };
    let hook = fixture.hook();

    // The positive control first: an accepted publication with open gates
    // queues once.
    assert!(runtime.set_notice_hook(hook), "the hook wires");
    runtime.dispatch_approval_notices(true, 0, 0, std::slice::from_ref(&notice));
    assert_eq!(fixture.calls().len(), 1, "the positive control delivers");

    // A refused publication — a stale verdict's answer — never dispatches.
    runtime.dispatch_approval_notices(false, 0, 0, std::slice::from_ref(&notice));
    assert_eq!(
        fixture.calls().len(),
        1,
        "a refused report delivers nothing"
    );

    // The quit closes the dispatch for good.
    runtime.quit();
    runtime.dispatch_approval_notices(true, 0, 0, std::slice::from_ref(&notice));
    assert_eq!(fixture.calls().len(), 1, "nothing delivers after quit");

    // A standing protected pause suppresses (a fresh runtime, not quit).
    let paused = Arc::new(NotifierRuntime::new());
    publish_enabled_rows(&paused, true);
    assert!(paused.set_notice_hook(fixture.hook()), "the hook wires");
    paused.apply_lock_state(true, true, 1_000);
    paused.dispatch_approval_notices(true, 0, 0, std::slice::from_ref(&notice));
    assert_eq!(
        fixture.calls().len(),
        1,
        "a protected pause delivers nothing"
    );

    // The preference off suppresses, whatever the transport could do.
    fixture.disable_preference();
    paused.apply_lock_state(false, false, 2_000);
    paused.dispatch_approval_notices(true, 0, 1, std::slice::from_ref(&notice));
    assert_eq!(fixture.calls().len(), 1, "osNotify off delivers nothing");

    // The explicit unavailable capability: no transport, and its honest
    // word is said exactly once per start — never one line per cycle.
    let unavailable = NoticeHook::unavailable("the adapter refused to bind");
    assert!(
        unavailable.take_unavailable_line(),
        "the unavailable word owes its first line"
    );
    assert!(
        !unavailable.take_unavailable_line(),
        "the unavailable word is said once per start"
    );
    let holder = Arc::new(NotifierRuntime::new());
    assert!(
        holder.set_notice_hook(NoticeHook::unavailable("the adapter refused to bind")),
        "the hook wires"
    );
    holder.dispatch_approval_notices(
        true,
        0,
        0,
        &[ApprovalNotice {
            target: TARGET.to_owned(),
            eligible: 1,
            title: "Approval needed".to_owned(),
            body: "prod: 1 change waits for your approval".to_owned(),
        }],
    );

    // Empty notice lists never touch anything.
    paused.dispatch_approval_notices(true, 0, 1, &[]);
    assert_eq!(fixture.calls().len(), 1);
}

/// WI-917's establishment/ownership fixtures: one coherent suite for the
/// accessor over the retained exclusive-service facts, a child of this
/// module so the shared rigs (the real service, the real registry joins,
/// the shift clock) serve it unchanged.
#[path = "runtime_ownership_tests.rs"]
mod ownership_tests;
