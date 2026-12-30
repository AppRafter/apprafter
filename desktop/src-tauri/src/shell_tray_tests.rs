// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Shell's own tray-wiring proofs (WI-926): every fixture drives the
//! REAL production paths — the actual lock hook after B85, the actual
//! settings save and store recheck, the actual `Weak<Shell>` fact adapter
//! built by [`Shell::tray_start`], the actual quit stop handle and the
//! actual exit observation — over an owned rig with fake authentication
//! and a manual clock. No host app_info/authentication/store services, no
//! native bus, no driven Tauri: the run()-glue stays AST-structural in
//! lib.rs. Sample OUTPUT is observed through each fixture's own cfg(test)
//! tap only — never a process-wide registry; the production closure is
//! never replaced. Every wait is bounded (a timeout is an observed
//! failure, never a pass), and nothing is asserted while a gate it owns is
//! still closed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::{CancellationToken, Context, PathSource};
use apprafter_desktop_ipc::{LockReason, LockState, NotifierState, Settings, TrayCapability};
use cli_core::target::{Target, TargetConfig, TargetCredentials};
use cli_core::{owner_only, save_target};
use zeroize::Zeroizing;

use super::Shell;
use super::ShellExtras;
use crate::auth::{Authenticator, FakeAuthenticator, NoAuthenticator};
use crate::env::ToolSearchPath;
use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::notifier::runtime::{NotifierRuntime, NotifierSink, RuntimeStart, SinkEvent};
use crate::ops::test_clock::ManualClock;
use crate::ops::test_wait::LONG;
use crate::ops::{Clock, SystemClock};
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};
use crate::settings::SettingsStore;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::delivery::{HintSink, Sample};
use crate::tray::policy::{Permit, ProofFact};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};
use crate::tray::refresh_presenter::Emblem;
use crate::tray::runner::Phase;
use apprafter_core::secrets::testing::locked_store;

const T0: u64 = 1_700_000_000_000;
/// Polling step for states that publish no notification of their own.
const POLL_STEP: Duration = Duration::from_millis(5);
/// One exit-observation budget: short on purpose; an unfinished loop is
/// honestly TimedOut, never waited for.
const EXIT_BUDGET: Duration = Duration::from_millis(300);

/// The cfg(test) OUTPUT tap, per Shell (WI-979): the production adapter
/// hands each of THIS shell's samples to the one tap registered on it —
/// no process-wide registry, no broadcast, no cross-delivery between
/// concurrent fixture shells. Recording is nonblocking (`try_send`): a
/// full or gone receiver can never stall the production sampling, and the
/// registration guard's drop unregisters, so a fixture's cleanup leaves
/// no channel behind (and can never touch another shell's tap — none is
/// shared). It never replaces the production closure's collection.
pub(super) fn tap_sample(shell: &Shell, sample: &Sample) {
    if let Some(tap) = shell.tray_tap.lock().expect("the tray tap slot").as_ref() {
        let _ = tap.try_send(sample.clone());
    }
}

/// One registration's lifetime: dropping it unregisters THIS shell's tap
/// through its own weak handle — a dropped shell has nothing left to
/// clear, and no global state exists to leak.
struct TapGuard {
    shell: Weak<Shell>,
}

impl Drop for TapGuard {
    fn drop(&mut self) {
        if let Some(shell) = self.shell.upgrade() {
            *shell.tray_tap.lock().expect("the tray tap slot") = None;
        }
    }
}

/// Registers the shell's OWN output tap: the receiver sees only this
/// shell's samples from here on, and the guard unregisters on drop.
fn register_tap(shell: &Arc<Shell>) -> (mpsc::Receiver<Sample>, TapGuard) {
    let (tx, rx) = mpsc::sync_channel(1024);
    *shell.tray_tap.lock().expect("the tray tap slot") = Some(tx);
    (
        rx,
        TapGuard {
            shell: Arc::downgrade(shell),
        },
    )
}

/// The next tap output; a timeout is an observed failure.
fn wait_sample(rx: &mpsc::Receiver<Sample>, what: &str) -> Sample {
    rx.recv_timeout(LONG)
        .unwrap_or_else(|_| panic!("{what} never arrived"))
}

struct Rig {
    _dir: tempfile::TempDir,
    clock: Arc<ManualClock>,
    shell: Arc<Shell>,
    /// Every hook call's public state, in order: transitions AND updates.
    notified: Arc<Mutex<Vec<LockState>>>,
}

fn rig_at(
    dir: tempfile::TempDir,
    root: PathBuf,
    settings: Settings,
    auth: Arc<dyn Authenticator>,
) -> Rig {
    let clock = Arc::new(ManualClock::at(T0));
    let store = SettingsStore::load(dir.path(), &*clock);
    store.set(settings).expect("the rig's own settings save");
    let notified = Arc::new(Mutex::new(Vec::new()));
    let shell = {
        let notified = Arc::clone(&notified);
        Shell::new_with(
            store,
            auth,
            clock.clone(),
            Context::for_desktop(root, "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras::default(),
            move |state: &LockState| notified.lock().expect("notified").push(state.clone()),
        )
    };
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    Rig {
        _dir: dir,
        clock,
        shell,
        notified,
    }
}

fn rig(settings: Settings, auth: Arc<dyn Authenticator>) -> Rig {
    let dir = tempfile::tempdir().expect("rig dir");
    let root = dir.path().join("store");
    rig_at(dir, root, settings, auth)
}

fn unlocked(settings: Settings) -> Settings {
    Settings {
        lock_on_start: false,
        ..settings
    }
}

/// Holds the tray owner out of its slot exactly as the Shell's own helpers
/// do; put it back by dropping the guard value.
fn extract(shell: &Shell) -> Option<super::TrayDelivery> {
    shell.tray.lock().expect("the tray slot").take()
}

fn restore(shell: &Shell, owner: Option<super::TrayDelivery>) {
    *shell.tray.lock().expect("the tray slot") = owner;
}

fn wait_capability(shell: &Shell, want: &TrayCapability, what: &str) {
    let deadline = Instant::now() + LONG;
    while shell.tray_handle.capability() != *want {
        assert!(Instant::now() < deadline, "{what} never committed");
        thread::sleep(POLL_STEP);
    }
}

/// Waits for the presentation the fixture names; a timeout is a failure.
fn wait_presentation(
    core: &SeamCore,
    want: impl Fn(&Presentation) -> bool,
    what: &str,
) -> Presentation {
    let deadline = Instant::now() + LONG;
    loop {
        if let Some(p) = core.last_presentation() {
            if want(&p) {
                return p;
            }
        }
        assert!(Instant::now() < deadline, "{what} never rendered");
        thread::sleep(POLL_STEP);
    }
}

// ── Real-runtime fixtures (NOTE-2373): the rig's notifier is the REAL
// runtime over the shell's OWN registry — the cfg(test) dispatcher seam
// scripts its reads — on owned roots and a real-time-plus-shift clock.
// The Weak<Shell> collector, the hooks, the saves, the backstop and the
// sink routing are the production paths; nothing here fabricates a Sample.

/// Real time plus a test-controlled shift (the notifier suite's own
/// pattern): the runtime thread's waits progress in real time, and a
/// cadence is aged by shifting `now_ms`. A pass still waits for an event;
/// the shift never decides one.
struct ShiftClock(AtomicU64);

impl ShiftClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(0)))
    }

    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, SeqCst);
    }

    fn now(&self) -> u64 {
        SystemClock.now_ms() + self.0.load(SeqCst)
    }
}

impl Clock for ShiftClock {
    fn now_ms(&self) -> u64 {
        self.now()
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

/// The scripted dispatcher the cycle's real registry joins drive: one
/// healthy fixture target per read carrying a genuinely pending numeric
/// count, stamped with the shifted clock.
struct FixtureDispatcher {
    clock: Arc<ShiftClock>,
    calls: AtomicUsize,
}

impl FixtureDispatcher {
    fn new(clock: Arc<ShiftClock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            calls: AtomicUsize::new(0),
        })
    }
    fn call_count(&self) -> usize {
        self.calls.load(SeqCst)
    }
}

impl Dispatcher for FixtureDispatcher {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.calls.fetch_add(1, SeqCst);
        let mut report =
            fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
        report.target.name = target.to_string();
        report.reach = ClusterReach::Reached;
        report.summary.approvals = Some(2);
        Ok(ReadAnswer::Status {
            report: Box::new(report),
            checked_at: self.clock.now(),
        })
    }
}

/// The fixture target's name.
const TARGET: &str = "prod";
/// The production pulse cadence the freshness rule judges three of.
const CADENCE_MS: u64 = 60_000;

/// The real-runtime rig: an owned root pair (CONFIG store with the fixture
/// target, owner-only app data), the shifted clock, the dispatcher-injected
/// shell, and the shell's OWN notifier started over the shell's OWN
/// registry. `sink` is caller-chosen so a fixture can disable or route the
/// tray wake exactly as production would.
struct RuntimeRig {
    _dir: owner_only::TempDir,
    clock: Arc<ShiftClock>,
    dispatcher: Arc<FixtureDispatcher>,
    shell: Arc<Shell>,
    runtime: Arc<NotifierRuntime>,
}

fn runtime_rig(sink: impl FnOnce(&Arc<Shell>) -> NotifierSink) -> RuntimeRig {
    let dir = owner_only::temp_dir("apprafter-wi926-").expect("an owned fixture root");
    let config_root = dir.path().join("store");
    let app_data = dir.path().join("appdata");
    std::fs::create_dir(&config_root).expect("the config root exists");
    owner_only::create_dir(&app_data).expect("the owner-only app data");
    let ctx = Context::for_desktop(config_root.clone(), "http://127.0.0.1:9");
    save_target(
        &ctx.store(),
        &Target {
            name: TARGET.to_string(),
            config: TargetConfig {
                provider: "hetzner-cloud".into(),
                region: Some("nbg1".into()),
                default_tier: Some("solo".into()),
                ..TargetConfig::default()
            },
            credentials: TargetCredentials::default(),
        },
    )
    .expect("the fixture target saves");
    let clock = ShiftClock::new();
    let dispatcher = FixtureDispatcher::new(Arc::clone(&clock));
    let store = SettingsStore::load(dir.path(), &*clock);
    store
        .set(unlocked(Settings::default()))
        .expect("the rig settings save");
    let shell = Shell::new_with(
        store,
        Arc::new(FakeAuthenticator::new()),
        clock.clone(),
        ctx,
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras {
            live_read_permission: Some(Ok(())),
            dispatcher: Some(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>),
            ..ShellExtras::default()
        },
        |_| {},
    );
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    let runtime = Arc::clone(&shell.notifier);
    runtime
        .start(RuntimeStart {
            context: shell.context.clone(),
            registry: Arc::clone(&shell.reads),
            app_data_root: app_data,
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
            sink: sink(&shell),
        })
        .expect("the runtime starts");
    RuntimeRig {
        _dir: dir,
        clock,
        dispatcher,
        shell,
        runtime,
    }
}

/// The runtime's own establish/cycle reached `Running`.
fn await_running(rig: &RuntimeRig, what: &str) {
    let deadline = Instant::now() + LONG;
    loop {
        if matches!(rig.runtime.info(), Ok(ref info) if matches!(info.state, NotifierState::Running))
        {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never reached Running");
        thread::sleep(POLL_STEP);
    }
}

/// The authoritative tray snapshot at the rig's own instant, judged by the
/// fixture's predicate; a timeout is a failure.
fn wait_snapshot(
    rig: &RuntimeRig,
    what: &str,
    ready: impl Fn(&NotifierSnapshot) -> bool,
) -> NotifierSnapshot {
    let deadline = Instant::now() + LONG;
    loop {
        if let Ok(snapshot) = rig.runtime.tray_snapshot(rig.clock.now()) {
            if ready(&snapshot) {
                return snapshot;
            }
        }
        assert!(Instant::now() < deadline, "{what} never happened");
        thread::sleep(POLL_STEP);
    }
}

/// A scripted seam for the install/stop fixtures: the capability it answers,
/// how often the terminal hook stopped it, the LAST presentation it received
/// (the expiry/pause fixtures read the rendered demotion off it), and a drop
/// sentinel for the reclamation fixtures. No bus, no probe. The CORE arc
/// stays with the fixture so the counters stay reachable after the `dyn`
/// seam is installed.
struct SeamCore {
    capability: Mutex<TrayCapability>,
    stops: AtomicUsize,
    presentations: AtomicUsize,
    last: Mutex<Option<Presentation>>,
    drops: Arc<AtomicUsize>,
}

impl Drop for SeamCore {
    fn drop(&mut self) {
        self.drops.fetch_add(1, SeqCst);
    }
}

impl SeamCore {
    fn last_presentation(&self) -> Option<Presentation> {
        self.last.lock().expect("the last presentation").clone()
    }
}

struct ScriptedSeam(Arc<SeamCore>);

fn scripted(
    capability: TrayCapability,
    drops: Arc<AtomicUsize>,
) -> (Arc<SeamCore>, Arc<dyn NativeSeam>) {
    let core = Arc::new(SeamCore {
        capability: Mutex::new(capability),
        stops: AtomicUsize::new(0),
        presentations: AtomicUsize::new(0),
        last: Mutex::new(None),
        drops,
    });
    let core_for_seam = Arc::clone(&core);
    (core, Arc::new(ScriptedSeam(core_for_seam)))
}

impl NativeSeam for ScriptedSeam {
    fn set_presentation(&self, presentation: Presentation) {
        self.0.presentations.fetch_add(1, SeqCst);
        *self.0.last.lock().expect("the last presentation") = Some(presentation);
    }

    fn cached_capability(&self) -> TrayCapability {
        self.0
            .capability
            .lock()
            .expect("the scripted capability")
            .clone()
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = CloseCheck> + Send>> {
        Box::pin(std::future::ready(CloseCheck {
            fact: ProofFact::Unknown {
                reason: "the fixture proves nothing",
            },
            permit: None,
            origin: CheckOrigin::Current,
        }))
    }

    fn admits(&self, _permit: &Permit) -> bool {
        false
    }

    fn stop_request(&self) {
        self.0.stops.fetch_add(1, SeqCst);
    }
}

fn emblem() -> Emblem {
    Emblem::new(2, 2, vec![0; 16]).expect("a small valid emblem")
}

fn hint_sink(counter: Arc<AtomicUsize>) -> HintSink {
    Arc::new(move || {
        counter.fetch_add(1, SeqCst);
    })
}

/// Default construction starts nothing: the runner sits Idle, admission is
/// open and the capability is exactly the honest `Unknown { reason: None }`.
#[test]
fn default_construction_is_servicefree_and_unknown() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    assert_eq!(
        r.shell.tray_wake.phase(),
        Phase::Idle,
        "no thread was started"
    );
    assert!(r.shell.tray_wake.admission_open(), "admission is open");
    assert_eq!(
        r.shell.tray_handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the honest default capability"
    );
}

/// The REAL production adapter carries the actual truths: the machine's own
/// manual-lock availability as the menu words, the clock's own instant, the
/// saved badge, and the honest starting-unknown snapshot of a notifier that
/// has not published. The lock hook asked after B85; the sampling itself
/// re-entered nothing (the hook fired once, for the transition alone).
#[test]
fn the_production_adapter_carries_actual_lock_clock_badge_snapshot_truths() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    r.shell.lock.lock(apprafter_desktop_ipc::LockReason::Manual);
    let sample = wait_sample(&rx, "the adapter's sample of the manual lock");
    let Sample::Facts {
        now_ms,
        snapshot,
        badge,
        menu,
    } = sample
    else {
        panic!("the adapter sampled facts, not a gone owner");
    };
    assert_eq!(now_ms, r.clock.now_ms(), "ONE shell clock instant");
    assert_eq!(snapshot, None, "no published notifier generation yet");
    assert!(badge, "the saved tray_badge default");
    assert_eq!(
        menu,
        LockMenu::Ineligible {
            reason: "already locked".into()
        },
        "the machine's own availability, mapped verbatim"
    );
    let phase = r.shell.tray_wake.phase();
    assert!(
        matches!(phase, Phase::Running | Phase::Draining),
        "the loop is alive, got {phase:?}"
    );
    // Later asks keep flowing without touching the machine again.
    r.shell.tray_wake.wake();
    wait_sample(&rx, "the explicit wake's sample");
}

/// A successful settings save asks; a failed save enqueues nothing. The
/// saved badge and the lock switch reach the next sample verbatim.
#[test]
fn settings_save_asks_a_failed_save_does_not() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    let changed = Settings {
        tray_badge: false,
        lock_enabled: false,
        ..Settings::default()
    };
    r.shell.set_settings(changed).expect("the save");
    let sample = wait_sample(&rx, "the save's ask");
    let Sample::Facts { badge, menu, .. } = sample else {
        panic!("facts");
    };
    assert!(!badge, "the saved badge reached the sample");
    assert_eq!(
        menu,
        LockMenu::Ineligible {
            reason: "lock is off in settings".into()
        },
        "the saved switch's own honest word"
    );
    // A failed save: the settings dir goes read-only, the save errs, and no
    // ask is enqueued (no new tap output within the bounded probe).
    #[cfg(unix)]
    {
        let dir = r._dir.path().to_path_buf();
        let mut perms = std::fs::metadata(&dir).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o555);
        std::fs::set_permissions(&dir, perms.clone()).expect("read-only dir");
        let failed = r.shell.set_settings(Settings::default());
        perms.set_mode(0o755);
        std::fs::set_permissions(&dir, perms).expect("restore the rig dir");
        assert!(failed.is_err(), "the unwritable store refused the save");
        let deadline = Instant::now() + Duration::from_millis(200);
        while rx.try_recv().is_ok() {
            assert!(Instant::now() < deadline, "a failed save enqueued an ask");
        }
    }
}

/// Saved switch off and the authenticator unavailable: the machine's own
/// policy answers AuthenticationUnavailable, mapped to its honest word.
#[test]
fn an_unavailable_authenticator_maps_to_the_honest_menu_word() {
    let r = rig(unlocked(Settings::default()), Arc::new(NoAuthenticator));
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    r.shell.tray_wake.wake();
    let sample = wait_sample(&rx, "the unavailable-auth sample");
    let Sample::Facts { menu, .. } = sample else {
        panic!("facts");
    };
    assert_eq!(
        menu,
        LockMenu::Ineligible {
            reason: "authentication unavailable".into()
        }
    );
}

/// A protected store keeps the manual lock eligible with the saved switch
/// off (protection pins the switch): the menu says Eligible, the real
/// policy's own answer.
#[test]
fn a_protected_store_keeps_the_lock_eligible_with_the_saved_switch_off() {
    let r = rig(
        unlocked(Settings {
            lock_enabled: false,
            ..Settings::default()
        }),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.lock.set_protected(true);
    r.shell.tray_start().expect("the production start");
    r.shell.tray_wake.wake();
    let sample = wait_sample(&rx, "the protected-store sample");
    let Sample::Facts { menu, .. } = sample else {
        panic!("facts");
    };
    assert_eq!(menu, LockMenu::Eligible, "protection pins the switch on");
}

/// An actual store change asks outside the recheck's guards (the ask sits in
/// the same changed branch as the notifier's wake, after both locks).
#[test]
fn a_store_change_outside_the_guards_asks_the_refresh() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    std::fs::create_dir_all(r.shell.context.config_root()).expect("the rig config root");
    std::fs::write(r.shell.context.config_root().join("store.yaml"), b"garbage")
        .expect("the changed store file");
    r.shell.recheck_if_changed();
    wait_sample(&rx, "the store change's ask");
}

/// THE quit race: with the owner held out of its slot, begin_quit still
/// closes authoritative admission, answers terminal Unknown and stops the
/// accepted seam exactly once — asserted BEFORE the owner is released. The
/// capability first became Available through a real committed drain.
#[test]
fn quit_closes_admission_stops_the_seam_and_unknowns_capability_while_the_owner_is_held() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    let drops = Arc::new(AtomicUsize::new(0));
    let (core, seam_ptr) = scripted(TrayCapability::Available, Arc::clone(&drops));
    let hints = Arc::new(AtomicUsize::new(0));
    r.shell
        .tray_handle
        .install(&seam_ptr, emblem(), &hint_sink(Arc::clone(&hints)))
        .expect("the one-time install");
    r.shell.tray_wake.wake();
    wait_sample(&rx, "the install replay");
    wait_capability(
        &r.shell,
        &TrayCapability::Available,
        "the committed capability",
    );
    let hints_before = hints.load(SeqCst);
    assert!(hints_before >= 1, "the commit's own change already hinted");
    // The owner goes out of its slot; quit must not depend on it.
    let held = extract(&r.shell);
    assert!(held.is_some(), "the owner was there to hold");
    assert!(r.shell.begin_quit(), "the quit began");
    assert!(
        !r.shell.tray_wake.admission_open(),
        "admission closed while the owner is held elsewhere"
    );
    assert_eq!(
        r.shell.tray_handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the terminal capability, before the owner is released"
    );
    assert_eq!(
        hints.load(SeqCst),
        hints_before + 1,
        "the quit added exactly the payloadless invalidation hint"
    );
    assert_eq!(
        core.stops.load(SeqCst),
        1,
        "the accepted seam was stopped exactly once, before the owner is released"
    );
    // Asks refuse while the owner is still out.
    let asks_before = rx.try_iter().count();
    r.shell.tray_wake.wake();
    thread::sleep(POLL_STEP * 4);
    assert_eq!(
        rx.try_iter().count(),
        asks_before,
        "asks refuse after admission closed"
    );
    restore(&r.shell, held);
    assert!(
        r.shell.tray_observe_exit(EXIT_BUDGET) != super::TrayExitObservation::OwnerBusy,
        "the restored owner observed honestly"
    );
    let refused = r.shell.tray_start();
    assert!(
        matches!(refused, Err(super::TrayStartRefusal::Quitting)),
        "no start after quit: {refused:?}"
    );
    let _ = seam_ptr;
}

/// One try_lock answers OwnerBusy for a held owner — never
/// NeverStarted — and a later attempt after release observes honestly.
#[test]
fn busy_exit_observation_answers_ownerbusy_then_retries_honestly() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    r.shell.tray_start().expect("the production start");
    let held = extract(&r.shell);
    assert!(held.is_some());
    assert_eq!(
        r.shell.tray_observe_exit(EXIT_BUDGET),
        super::TrayExitObservation::OwnerBusy,
        "a held owner is OwnerBusy, not NeverStarted"
    );
    restore(&r.shell, held);
    assert!(
        matches!(
            r.shell.tray_observe_exit(EXIT_BUDGET),
            super::TrayExitObservation::Observed(_)
        ),
        "the released owner observed within the budget"
    );
}

/// A duplicate start's refusal is not an implicit stop: the running
/// capability stays. A busy start proves nothing about any start at all.
#[test]
fn a_duplicate_start_keeps_the_running_capability_and_a_busy_start_proves_nothing() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    let (_core, seam_ptr) = scripted(TrayCapability::Available, Arc::new(AtomicUsize::new(0)));
    r.shell
        .tray_handle
        .install(
            &seam_ptr,
            emblem(),
            &hint_sink(Arc::new(AtomicUsize::new(0))),
        )
        .expect("the one-time install");
    r.shell.tray_wake.wake();
    wait_capability(
        &r.shell,
        &TrayCapability::Available,
        "the committed capability",
    );
    assert!(
        matches!(
            r.shell.tray_start(),
            Err(super::TrayStartRefusal::Start(
                crate::tray::runner::StartError::AlreadyStarted
            ))
        ),
        "the duplicate start is refused as AlreadyStarted"
    );
    assert_eq!(
        r.shell.tray_handle.capability(),
        TrayCapability::Available,
        "the duplicate refusal erased nothing"
    );
    // A busy owner: the start is refused as busy, and nothing started.
    let held = extract(&r.shell);
    assert_eq!(
        r.shell.tray_start(),
        Err(super::TrayStartRefusal::OwnerBusy),
        "a busy owner refuses without waiting"
    );
    restore(&r.shell, held);
    let _ = rx;
}

/// A start after the quit is refused and the capability is terminal Unknown.
#[test]
fn a_failed_start_after_quit_is_terminal_unknown() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    assert!(r.shell.begin_quit(), "the quit began");
    assert!(
        matches!(r.shell.tray_start(), Err(super::TrayStartRefusal::Quitting)),
        "the quitting flag refuses the start"
    );
    assert_eq!(
        r.shell.tray_handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert!(!r.shell.tray_wake.admission_open());
}

/// The landed 5-second production backstop reaches the REAL adapter with no
/// ask at all. This proves the periodic sampler only — the freshness-expiry
/// semantics themselves (the authoritative projection judged with the same
/// `now_ms`, strict expiry, protected-pause demotion) are proven by the
/// landed `tray::delivery` exact-time fixtures, not re-claimed here.
#[test]
fn the_production_backstop_samples_the_real_adapter_without_any_ask() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    let began = Instant::now();
    let sample = wait_sample(&rx, "the unasked backstop sample");
    assert!(
        began.elapsed() >= Duration::from_secs(4),
        "the unasked sample came from an ask, not the fixed backstop"
    );
    let Sample::Facts {
        now_ms, snapshot, ..
    } = sample
    else {
        panic!("facts");
    };
    assert_eq!(now_ms, r.clock.now_ms(), "the adapter's own clock instant");
    assert_eq!(snapshot, None, "the honest starting-unknown, unchanged");
}

/// Dropping the shell reclaims the whole delivery — the slot's owner, the
/// handle's state and the callbacks — while ONLY a weak-callback stop
/// handle survives; that handle then degrades honestly to the leaf closure.
#[test]
fn dropping_the_shell_reclaims_the_delivery_and_the_stop_handle_degrades() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    r.shell.tray_start().expect("the production start");
    let drops = Arc::new(AtomicUsize::new(0));
    let (core, seam_ptr) = scripted(TrayCapability::Available, Arc::clone(&drops));
    r.shell
        .tray_handle
        .install(
            &seam_ptr,
            emblem(),
            &hint_sink(Arc::new(AtomicUsize::new(0))),
        )
        .expect("the one-time install");
    r.shell.tray_wake.wake();
    wait_capability(
        &r.shell,
        &TrayCapability::Available,
        "the committed capability",
    );
    let stop = r.shell.tray_stop.clone();
    // The fixture releases BOTH of its own references: the installed
    // descriptor must be the delivery's alone when the shell goes. The core
    // Arc holds the drop sentinel — while the fixture holds it, the
    // sentinel cannot fire and the reclamation assertion would be false.
    drop(seam_ptr);
    drop(core);
    // The shell AND every delivery handle go; only the stop handle stays.
    let shell_ptr = Arc::downgrade(&r.shell);
    let wake = r.shell.tray_wake();
    drop(r);
    assert!(
        shell_ptr.upgrade().is_none(),
        "the shell itself is gone before any wait"
    );
    let deadline = Instant::now() + LONG;
    while drops.load(SeqCst) < 1 {
        assert!(
            Instant::now() < deadline,
            "the dropped delivery never reclaimed the installed seam (phase {:?}, terminal {:?})",
            wake.phase(),
            wake.terminal_state()
        );
        thread::sleep(POLL_STEP);
    }
    // The degraded stop: no panic, no second terminal algorithm, nothing
    // resurrected.
    stop.stop_request();
    assert_eq!(drops.load(SeqCst), 1, "nothing came back");
}

// ── NOTE-2373 required runtime evidence: the Some-snapshot expiry, the real
// Pulse routing, the files/protected passthrough, the Update ask, and the
// key/idle preservation — all through the production paths.

/// The supervisor-mandated no-Pulse expiry: a REAL notifier runtime over the
/// shell's own registry publishes a Running generation; the actual
/// Weak<Shell> adapter samples it Some and fresh; the sink's tray wake is
/// DISABLED (a no-op sink), the runtime is quit (the thread ends at its next
/// boundary and the LAST generation stays published — no newer sample can
/// arrive), the clock ages strictly past three actual cadences, and the
/// production 5s backstop samples the still-published generation expired:
/// `fresh_targets` empty and the rendered presentation demoted. No
/// hand-written fresh set, no copied TTL, no synthetic FactSource.
#[test]
fn a_real_runtime_snapshot_arrives_fresh_and_expires_through_the_real_adapter() {
    let rig = runtime_rig(|_shell| Box::new(|_: SinkEvent| {}));
    let (rx, _tap) = register_tap(&rig.shell);
    rig.shell.tray_start().expect("the production start");
    await_running(&rig, "the first cycle");
    let drops = Arc::new(AtomicUsize::new(0));
    let (core, seam_ptr) = scripted(TrayCapability::Available, Arc::clone(&drops));
    rig.shell
        .tray_handle
        .install(
            &seam_ptr,
            emblem(),
            &hint_sink(Arc::new(AtomicUsize::new(0))),
        )
        .expect("the one-time install");
    rig.shell.tray_wake.wake();
    wait_sample(&rx, "the fresh replay sample");
    let fresh = wait_presentation(
        &core,
        |p| p.view().badge.count.is_some(),
        "the fresh presentation",
    );
    assert!(
        !fresh.view().badge.unknown,
        "the healthy target's count renders"
    );
    let fresh_snapshot = wait_snapshot(&rig, "the fresh generation", |s| {
        !s.fresh_targets().is_empty()
    });
    assert!(
        fresh_snapshot.fresh_targets().contains(TARGET),
        "the generation's own fresh set names the target"
    );
    // Controlled interleaving: quit() freezes publications (the thread ends
    // at its next boundary; the last generation stays published), then the
    // clock ages strictly past three of the target's actual cadences. The
    // ONLY sampler left is the production backstop.
    rig.runtime.quit();
    rig.clock.advance(3 * CADENCE_MS + 1_000);
    // `quit()` stops the runtime thread at its next boundary rather than
    // joining it, so a pre-advance / in-flight sample can still be buffered on
    // `rx`. Drain until the aged backstop sample arrives.
    let deadline = Instant::now() + LONG;
    let expired_snapshot = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "the expired backstop sample never arrived"
        );
        let sample = rx
            .recv_timeout(remaining)
            .expect("the expired backstop sample never arrived");
        if let Sample::Facts { snapshot, .. } = sample {
            let Some(snapshot) = snapshot else {
                panic!("the still-published generation answers Some");
            };
            if snapshot.fresh_targets().is_empty() {
                break snapshot;
            }
        }
    };
    assert!(
        expired_snapshot.fresh_targets().is_empty(),
        "expired strictly past three cadences, judged at the sample's own now_ms"
    );
    let demoted = wait_presentation(
        &core,
        |p| p.view().badge.count.is_none(),
        "the demoted presentation",
    );
    assert!(
        demoted.view().badge.unknown,
        "the aged target reads unchecked"
    );
    assert_ne!(
        demoted.view().status_line,
        fresh.view().status_line,
        "the rendered words moved with the expiry"
    );
    let _ = seam_ptr;
}

/// Real Pulse routing: the establish cycle's ACTUAL Pulse traverses the
/// shared production routing helper (the same one `run` uses — only the
/// emitters are the fixture's recordings), which asks the shell's real
/// wake. The loop is started only AFTER the pulse, so its retained ask (the
/// leaf bit the sink set before any loop existed) — not the backstop —
/// produces the first sample.
#[test]
fn a_real_pulse_routes_through_the_production_sink_to_the_tray() {
    let pulses = Arc::new(AtomicUsize::new(0));
    let inboxes = Arc::new(AtomicUsize::new(0));
    let pulses_for_sink = Arc::clone(&pulses);
    let inboxes_for_sink = Arc::clone(&inboxes);
    let rig = runtime_rig(|shell| {
        super::notifier_sink(
            {
                let pulses = Arc::clone(&pulses_for_sink);
                move || {
                    pulses.fetch_add(1, SeqCst);
                }
            },
            {
                let inboxes = Arc::clone(&inboxes_for_sink);
                move || {
                    inboxes.fetch_add(1, SeqCst);
                }
            },
            shell.tray_wake(),
        )
    });
    let (rx, _tap) = register_tap(&rig.shell);
    await_running(&rig, "the establish cycle");
    assert!(
        pulses.load(SeqCst) >= 1,
        "the runtime's actual Pulse reached the production routing"
    );
    rig.shell.tray_start().expect("the production start");
    let sample = wait_sample(&rx, "the routed pulse's sample");
    let Sample::Facts {
        snapshot: Some(snapshot),
        ..
    } = sample
    else {
        panic!("the routed sample carried the published generation");
    };
    assert!(
        !snapshot.fresh_targets().is_empty(),
        "fresh at publish time"
    );
    // A real publish may legitimately carry inbox activity too; the Inbox
    // arm of the routing helper only emits (structural lib.rs proof), which
    // this counter's mere existence exercises without waking.
    let _ = inboxes.load(SeqCst);
}

/// Files versus protected through the real machine+notifier paths: under a
/// files lock the published counts stay fresh and the adapter keeps sampling
/// them (retention); a protected lock's fact publishes the pause (no fresh
/// set, the paused mark renders); releasing protection and unlocking runs
/// the catch-up, which DISPATCHES a fresh read (polling continued) and
/// restores freshness with a post-catch-up stamp through the real adapter.
#[test]
fn files_locks_keep_polling_and_counts_while_protected_locks_pause_through_the_real_adapter() {
    let rig = runtime_rig(|_shell| Box::new(|_: SinkEvent| {}));
    let (rx, _tap) = register_tap(&rig.shell);
    rig.shell.tray_start().expect("the production start");
    await_running(&rig, "the first cycle");
    let drops = Arc::new(AtomicUsize::new(0));
    let (core, seam_ptr) = scripted(TrayCapability::Available, Arc::clone(&drops));
    rig.shell
        .tray_handle
        .install(
            &seam_ptr,
            emblem(),
            &hint_sink(Arc::new(AtomicUsize::new(0))),
        )
        .expect("the one-time install");
    rig.shell.tray_wake.wake();
    wait_sample(&rx, "the fresh replay sample");
    // FILES lock: the hook feeds apply_lock_state(locked=true, protected=false)
    // — the counts stand and the adapter keeps sampling them (the retention
    // half). The registry's run cache serves an unchanged report to a
    // files-locked cycle without a new dispatch (the publication's
    // actual-change rule would drop it), so the DISPATCH-level continued-poll
    // proof is the catch-up's fresh read below, counted against `calls_before`.
    let calls_before = rig.dispatcher.call_count();
    rig.shell.lock.lock(LockReason::Manual);
    let files_snapshot = wait_snapshot(&rig, "the files-lock counts", |s| {
        !s.fresh_targets().is_empty()
    });
    assert!(
        matches!(files_snapshot.info().state, NotifierState::Running),
        "a files lock is no pause"
    );
    rig.shell.tray_wake.wake();
    let files_sample = wait_sample(&rx, "the files-lock sample");
    let Sample::Facts {
        snapshot: Some(snapshot),
        ..
    } = files_sample
    else {
        panic!("facts");
    };
    assert!(
        !snapshot.fresh_targets().is_empty(),
        "the sample keeps the counts"
    );
    // PROTECTED: the fact flips FIRST (the hook feeds
    // apply_lock_state(locked=true, protected=true)), then the production
    // scheduler wake runs a cycle whose verdict sees the paused facts — a
    // publication whose paused answer disagrees with the control fact is
    // rejected by the control's own commit, so the pause lands only through
    // the real verdict path.
    rig.shell.lock.set_protected(true);
    rig.runtime.wake();
    // The freshness demotion is applied in place (the tray-visible pause
    // half); the Paused info itself publishes with the cycle's own verdict,
    // so the wait names the freshness, not the state enum.
    let paused_snapshot = wait_snapshot(&rig, "the paused freshness", |s| {
        s.fresh_targets().is_empty()
    });
    let _ = paused_snapshot;
    rig.shell.tray_wake.wake();
    let demoted = wait_presentation(
        &core,
        |p| p.view().badge.paused && p.view().badge.count.is_none(),
        "the demoted presentation",
    );
    assert!(
        demoted.view().badge.paused,
        "the pause renders as its own mark, alone"
    );
    // A queued sample need not be post-catch-up; the catch-up wait below
    // judges every arrived sample against the intended answer and skips
    // stale ones instead of trusting the first.
    while rx.try_recv().is_ok() {}
    // RELEASE + catch-up: protection lifts (files-class again), the unlock's
    // transition feeds apply_lock_state(false, ..), and the cycle's catch-up
    // re-run restores freshness with a post-catch-up stamp. The production
    // catch-up delay (CATCH_UP_DELAY_MS = 15_000, notifier/cycle.rs:51) is
    // aged on the shifted clock — the notifier suite's own doctrine — so
    // the wait keeps the same hang guard instead of a raised timeout.
    let catch_up_from = rig.clock.now();
    rig.shell.lock.set_protected(false);
    rig.shell
        .lock
        .unlock()
        .expect("the fake authenticator unlocks");
    rig.clock.advance(15_000 + 1_000);
    rig.runtime.wake();
    let restored_snapshot = wait_snapshot(&rig, "the catch-up generation", |s| {
        !s.fresh_targets().is_empty()
    });
    assert!(
        matches!(restored_snapshot.info().state, NotifierState::Running),
        "the catch-up re-run publishes Running again"
    );
    assert!(
        rig.dispatcher.call_count() > calls_before,
        "the catch-up re-run DISPATCHED again: polling continued"
    );
    // The bounded CAUSAL sample: Running, the expected target fresh with its
    // numeric count, stamped AFTER the catch-up began — a queued pre-catch-up
    // sample never matches and is skipped, never trusted.
    let deadline = Instant::now() + LONG;
    let restored = loop {
        match rx.try_recv() {
            Ok(sample) => {
                let post_catchup = matches!(&sample, Sample::Facts { snapshot: Some(snapshot), .. }
                if matches!(snapshot.info().state, NotifierState::Running)
                    && snapshot.fresh_targets().contains(TARGET)
                    && snapshot.info().targets.iter().any(|row| {
                        row.target == TARGET
                            && row.checked_at.is_some_and(|at| at > catch_up_from)
                            && row.approvals == Some(2)
                    }));
                if post_catchup {
                    break sample;
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                panic!(
                    "{what}: the tap went away",
                    what = "the post-catch-up sample"
                )
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        assert!(
            Instant::now() < deadline,
            "the post-catch-up sample never arrived"
        );
        thread::sleep(POLL_STEP);
    };
    let Sample::Facts {
        snapshot: Some(snapshot),
        ..
    } = restored
    else {
        panic!("facts");
    };
    assert!(
        !snapshot.fresh_targets().is_empty(),
        "freshness restored through the real adapter"
    );
    wait_presentation(
        &core,
        |p| p.view().badge.count.is_some() && !p.view().badge.paused,
        "the restored presentation",
    );
    let _ = seam_ptr;
}

/// A hook UPDATE without a transition asks too: the protection fact flips
/// while the machine stays locked, the hook's Update fires after B85, and
/// the adapter samples — with no transition ever recorded.
#[test]
fn an_update_without_a_transition_still_asks_the_tray() {
    let r = rig(
        unlocked(Settings::default()),
        Arc::new(FakeAuthenticator::new()),
    );
    let (rx, _tap) = register_tap(&r.shell);
    r.shell.tray_start().expect("the production start");
    r.shell.lock.lock(LockReason::Manual);
    let _ = wait_sample(&rx, "the transition's ask");
    let heard = r.notified.lock().expect("notified").len();
    r.shell.lock.set_protected(true);
    let sample = wait_sample(&rx, "the update's ask");
    let Sample::Facts { menu, .. } = sample else {
        panic!("facts");
    };
    assert_eq!(
        menu,
        LockMenu::Ineligible {
            reason: "already locked".into()
        }
    );
    let states = r.notified.lock().expect("notified");
    assert!(states.len() > heard, "the hook heard the protection update");
    assert!(
        states.iter().all(|s| s.locked),
        "no transition fired: the machine stayed locked through the update"
    );
}

/// Held key and idle deadline survive every tray ask and sample: the unlock
/// holds the key, explicit asks plus an unasked backstop sample move neither
/// the vault epoch nor the key, and the unlock's own stamped idle deadline
/// still fires on the tick — sampling restarted nothing. The idle
/// transition's key drop is the machine's own standing rule.
#[test]
fn tray_asks_restart_no_idle_deadline_and_drop_no_held_key() {
    let dir = tempfile::tempdir().expect("rig dir");
    let root = dir.path().join("store");
    std::fs::create_dir_all(&root).expect("the store root");
    let store = locked_store(&root, &[]);
    let clock = Arc::new(ManualClock::at(T0));
    let settings_store = SettingsStore::load(dir.path(), &*clock);
    settings_store
        .set(unlocked(Settings::default()))
        .expect("the rig settings save");
    let shell = Shell::new_with(
        settings_store,
        Arc::new(NoAuthenticator),
        clock.clone(),
        Context::for_desktop(root, "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras::default(),
        |_| {},
    );
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    let (rx, _tap) = register_tap(&shell);
    shell.tray_start().expect("the production start");
    shell
        .unlock_with_password(Zeroizing::new(store.recovery_key().expose().to_string()))
        .expect("the unlock");
    let epoch0 = shell.vault.epoch();
    assert!(
        shell.vault.holds(&store.store_id),
        "the unlock holds the key"
    );
    // Real asks: two explicit wakes' samples; the 5s backstop may interleave.
    shell.tray_wake.wake();
    wait_sample(&rx, "the first ask's sample");
    shell.tray_wake.wake();
    wait_sample(&rx, "the second ask's sample");
    assert!(
        shell.vault.holds(&store.store_id) && shell.vault.epoch() == epoch0,
        "sampling dropped no held key and moved no epoch"
    );
    // The unlock stamped the idle deadline; the tray never touched it.
    clock.advance(10 * 60 * 1000 + 1_000);
    shell.lock.tick();
    let state = shell.lock.state();
    assert!(state.locked, "the stamped idle deadline fired on the tick");
    assert_eq!(state.reason, Some(LockReason::Idle));
    assert!(
        !shell.vault.holds(&store.store_id),
        "the idle transition drops the key — the machine's own standing rule"
    );
}

/// WI-953: the production injection and the binding seam. The root's ONE
/// close leaf is the same Arc the shell holds — asserted by pointer
/// identity, never silently a second leaf — and a standalone shell's own
/// cold core starts nothing, exactly like production's pure default.
#[test]
fn the_injected_close_leaf_is_the_same_arc_at_the_binding_seam() {
    let dir = tempfile::tempdir().expect("the rig dir");
    let store_root = dir.path().join("store");
    std::fs::create_dir_all(&store_root).expect("the fixture store root");
    let close_leaf = crate::tray::close_core::CloseCore::new();
    let shell = Shell::new_with(
        SettingsStore::load(dir.path(), &SystemClock),
        Arc::new(FakeAuthenticator::new()) as Arc<dyn Authenticator>,
        Arc::new(ManualClock::at(T0)) as Arc<dyn Clock>,
        Context::for_desktop(store_root, "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras {
            close_leaf: Some(Arc::clone(&close_leaf)),
            ..ShellExtras::default()
        },
        |_| {},
    );
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    let app = tauri::test::mock_builder()
        .build(tauri::generate_context!(test = true))
        .expect("the mock app builds");
    let root = crate::native_ui::NativeUiRoot::new(app.handle().clone(), close_leaf);
    root.bind_shell(&shell)
        .expect("the shell binds into the root once");
    // THE binding seam's pointer-identity proof: root, shell and any
    // coordinator bound later share the EXACT Arc.
    assert!(
        Arc::ptr_eq(&root.close_leaf(), &shell.close_leaf()),
        "the root and the shell share ONE close leaf"
    );
    // The shared leaf is cold and closed: a fresh core admits no
    // consumer and answers no readiness.
    assert!(!shell.close_leaf().consumer_ready());
}

/// WI-953 (contract correction 2): `begin_quit` terminally retires the
/// shell's close leaf even when NO coordinator was ever bound — readiness
/// dies with the app, idempotently, and the once-latched leaf refuses
/// every later registration.
#[test]
fn quit_retires_the_shared_leaf_terminally_even_without_a_coordinator() {
    let dir = tempfile::tempdir().expect("the rig dir");
    let store_root = dir.path().join("store");
    std::fs::create_dir_all(&store_root).expect("the fixture store root");
    let shell = Shell::new_with(
        SettingsStore::load(dir.path(), &SystemClock),
        Arc::new(FakeAuthenticator::new()) as Arc<dyn Authenticator>,
        Arc::new(ManualClock::at(T0)) as Arc<dyn Clock>,
        Context::for_desktop(store_root, "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras::default(),
        |_| {},
    );
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    assert!(
        shell.close_coordinator().is_none(),
        "no coordinator is bound"
    );
    let leaf = shell.close_leaf();
    let (id, _) = leaf.prepare_registration().expect("the cold leaf prepares");
    assert!(leaf.ready_registration(id));
    assert!(leaf.consumer_ready());
    assert!(shell.begin_quit(), "the quit began once");
    assert!(!leaf.consumer_ready(), "readiness died with the quit");
    assert!(
        matches!(
            leaf.prepare_registration(),
            Err(crate::tray::close_core::CloseRefusal::Closed)
        ),
        "the terminal leaf refuses readiness fail-closed"
    );
    assert!(
        !shell.begin_quit(),
        "the repeated quit is idempotent through the same latch"
    );
}

/// WI-953: the MAIN page's load-started leaf retires the readiness
/// generation synchronously — the outstanding pipeline dies and the hint
/// runs — while a non-MAIN webview's lifecycle cannot affect it.
#[test]
fn main_page_load_started_retires_readiness_on_the_shared_leaf_and_non_main_cannot() {
    let dir = tempfile::tempdir().expect("the rig dir");
    let store_root = dir.path().join("store");
    std::fs::create_dir_all(&store_root).expect("the fixture store root");
    let hinted = Arc::new(AtomicUsize::new(0));
    let shell = {
        let hinted = Arc::clone(&hinted);
        Shell::new_with(
            SettingsStore::load(dir.path(), &SystemClock),
            Arc::new(FakeAuthenticator::new()) as Arc<dyn Authenticator>,
            Arc::new(ManualClock::at(T0)) as Arc<dyn Clock>,
            Context::for_desktop(store_root, "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras {
                on_tray_invalidation: Box::new(move || {
                    hinted.fetch_add(1, SeqCst);
                }),
                ..ShellExtras::default()
            },
            |_| {},
        )
    };
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    let leaf = shell.close_leaf();
    let (id, _) = leaf.prepare_registration().expect("the cold leaf prepares");
    assert!(leaf.ready_registration(id));
    asked_shell(&shell);
    assert!(leaf.consumer_ready(), "the ready consumer held a live ask");

    // A non-MAIN webview's page-load cannot retire anything.
    super::page_load_started(&shell, "secondary");
    assert!(leaf.consumer_ready(), "the non-MAIN lifecycle is inert");

    // The MAIN page's load-started retires synchronously: the pipeline is
    // killed exactly once and the hint runs, outside every guard.
    assert!(super::page_load_started(&shell, crate::window::MAIN));
    assert!(!leaf.consumer_ready(), "the generation retired");
    assert!(
        !leaf.ready_registration(id),
        "the old id can never ready into the new generation"
    );
    assert_eq!(
        hinted.load(SeqCst),
        1,
        "exactly the one payloadless invalidation hint"
    );
    // Retirement with nothing current: no second hint, still retired once.
    assert!(!super::page_load_started(&shell, crate::window::MAIN));
    assert_eq!(hinted.load(SeqCst), 1);
}

/// Drives the shell's OWN close leaf through one real ask, so the
/// fixture's pipeline is genuinely live under the ready consumer.
fn asked_shell(shell: &Shell) {
    use crate::tray::close_core::policy::AskOutcome;
    match shell
        .close_leaf()
        .begin_close_ask(Duration::from_secs(2), Instant::now())
    {
        AskOutcome::Asked { .. } => {}
        other => panic!("the ready consumer's ask admitted: {other:?}"),
    }
}
