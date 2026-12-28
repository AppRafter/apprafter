// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-933's lifetime fixtures: the terminal signal's deterministic barriers
//! and the owned lease over a REAL exclusive service on owned fixture
//! roots. Every pass waits for an EVENT — a channel answer, a condition
//! loop with a strike guard (the accepted `await_condition` shape, copied
//! here because the frozen suite's helpers are not reachable) — and never
//! decides by a clock; every panicking fixture panics inside the code
//! under test's own catch. No native app, live cluster, live bus, host
//! store or network is involved.
//!
//! Named `d5_notifier_runtime_lifetime_*`, so the scoped check
//! (`cargo test --lib d5_notifier_runtime`) selects them with the rest of
//! this suite.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc;
use std::sync::{Arc, Barrier, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::{CancellationToken, UiError};
use apprafter_desktop_ipc::{NotifierInfo, NotifierState};
use cli_core::owner_only;

use crate::env::config_store_identifier;
use crate::notifier::inbox::StoreKey;
use crate::notifier::instance_lock::{LockError, WriterLock};
use crate::notifier::service::{NotifierService, ServiceError};
use crate::ops::{Clock, SystemClock};
use crate::read_registry::Registry;
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};

use super::lifetime::{AlreadyBound, DeliveryObservation, EndSignal};
use super::OwnerUnavailable;
use super::{Establishment, NotifierRuntime, RuntimeStart, SinkEvent, TerminalHook};

/// A test that failed its own event never hangs: the strike guard says so.
const LONG: Duration = Duration::from_secs(10);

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

/// A bounded one-shot answer: the fact travels over the channel, the
/// timeout only names a stuck run.
fn bounded<T: Send>(what: &str, rx: mpsc::Receiver<T>) -> T {
    rx.recv_timeout(LONG)
        .unwrap_or_else(|_| panic!("{what} never answered — deadlock?"))
}

/// The pure unit tests' clock: nothing here waits on a clock.
struct FixedClock;
impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        0
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn with_sleep_ms(&self) -> u64 {
        0
    }
    fn awake_ms(&self) -> u64 {
        0
    }
}

/// The started fixtures' dispatcher: refuses exactly as Core's own typed
/// target-not-found (the frozen `Counting` shape) — a cycle may run, the
/// read answers nothing real, no network exists.
struct Refusing;

impl Dispatcher for Refusing {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        Err(Arc::new(CoreError::TargetNotFound {
            name: target.to_string(),
            available: Vec::new(),
        }))
    }
}

/// An owned fixture world: the CONFIG root (whose canonical identity is
/// the store key's input) and the owner-only app-data root the exclusive
/// service opens on.
struct Root {
    _dir: owner_only::TempDir,
    config_root: PathBuf,
    app_data: PathBuf,
}

fn root() -> Root {
    let dir = owner_only::temp_dir("apprafter-wi933-").expect("an owned fixture root");
    let config_root = dir.path().join("store");
    let app_data = dir.path().join("appdata");
    std::fs::create_dir(&config_root).expect("the config root exists");
    owner_only::create_dir(&app_data).expect("the app-data root is owner-only");
    Root {
        _dir: dir,
        config_root,
        app_data,
    }
}

fn key_of(config_root: &std::path::Path) -> StoreKey {
    StoreKey::from_bytes(&config_store_identifier(config_root).expect("the root resolves"))
        .expect("a declared key")
}

/// A bare runtime holding a REAL exclusive service the way the establish
/// loop retains it — the access a started thread grants — plus the
/// service handle for the test's own assertions.
fn retained(root: &Root) -> (Arc<NotifierRuntime>, Arc<NotifierService>) {
    let runtime = Arc::new(NotifierRuntime::new());
    let service = Arc::new(
        NotifierService::open(&root.app_data, key_of(&root.config_root))
            .expect("the fixture service opens"),
    );
    runtime.retain_service_for_test(Arc::clone(&service));
    (runtime, service)
}

/// The counters a bound hook shares with its test.
type Count = Arc<AtomicUsize>;

fn hook(fire: impl Fn() + Send + Sync + 'static) -> (TerminalHook, Count) {
    let count: Count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let hook: TerminalHook = Arc::new(move || {
        seen.fetch_add(1, SeqCst);
        fire();
    });
    (hook, count)
}

/// One real publication through the runtime's own `publish` — the exact
/// shape a cycle refusal takes (the word publishes WHILE the service stays
/// retained).
fn publish_word(runtime: &Arc<NotifierRuntime>, message: &str) {
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let sink: Arc<dyn Fn(SinkEvent) + Send + Sync> = Arc::new(|_| {});
    runtime.publish(
        &clock,
        None,
        Some(runtime.state_info(NotifierState::StoreRefused {
            reason: UiError {
                code: None,
                message: message.to_string(),
                help: None,
                causes: Vec::new(),
                fields: Default::default(),
            },
        })),
        None,
        None,
        None,
        &sink,
    );
}

/// Start THE given runtime's REAL scheduler thread over `root` with the
/// given sink — the production shape: the registry is an input, the sink
/// is the app's. The caller binds any terminal hook BEFORE calling this
/// (the production registration order).
fn start_on(runtime: &Arc<NotifierRuntime>, root: &Root, sink: super::NotifierSink) {
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(root.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::new(Refusing) as Arc<dyn Dispatcher>),
            app_data_root: root.app_data.clone(),
            clock: Arc::new(SystemClock),
            sink,
        })
        .expect("the runtime starts");
}

fn await_info(what: &str, runtime: &NotifierRuntime, mut ready: impl FnMut(&NotifierInfo) -> bool) {
    await_condition(what, || {
        runtime.info().map(|info| ready(&info)).unwrap_or(false)
    });
}

// ---------------------------------------------------------------------
// The EndSignal's deterministic barriers (pure, no runtime).
// ---------------------------------------------------------------------

/// The phase-order barrier pinned exactly: a producer holds between mark
/// and release, a concurrent bind observes PENDING and ZERO calls, and
/// the later release invokes exactly once.
#[test]
fn d5_notifier_runtime_lifetime_a_bind_between_mark_and_release_is_pending_with_zero_calls() {
    let signal = Arc::new(EndSignal::new());
    let (hook, count) = hook(|| {});
    signal.mark_closed();
    assert_eq!(
        signal.bind(hook),
        Ok(DeliveryObservation::Pending),
        "binding tests readiness, never admission"
    );
    assert_eq!(count.load(SeqCst), 0, "no callback before the release");
    assert_eq!(signal.observation(), DeliveryObservation::Pending);
    assert_eq!(
        signal.release_delivery(),
        DeliveryObservation::Done,
        "the producer's release delivers"
    );
    assert_eq!(count.load(SeqCst), 1, "exactly once");
    assert_eq!(signal.observation(), DeliveryObservation::Done);
}

/// A release that landed before any bind is not lost: it delivers nothing
/// (nothing is bound yet), and the bind that follows delivers exactly once
/// by the same CAS.
#[test]
fn d5_notifier_runtime_lifetime_a_release_before_the_bind_is_not_lost() {
    let signal = Arc::new(EndSignal::new());
    let (hook, count) = hook(|| {});
    signal.mark_closed();
    assert_eq!(
        signal.release_delivery(),
        DeliveryObservation::Unbound,
        "nothing bound: nothing delivered, nothing invented"
    );
    assert_eq!(count.load(SeqCst), 0);
    assert_eq!(
        signal.bind(hook),
        Ok(DeliveryObservation::Done),
        "the bind delivers the already-released signal"
    );
    assert_eq!(count.load(SeqCst), 1);
    assert_eq!(signal.observation(), DeliveryObservation::Done);
}

/// Two simultaneous registrations race the OnceLock: exactly one wins,
/// the loser reads `AlreadyBound` — never a panic, never a failure count —
/// and the hook still runs only through a producer's release.
#[test]
fn d5_notifier_runtime_lifetime_simultaneous_binds_answer_exactly_one_ok() {
    let signal = Arc::new(EndSignal::new());
    let (first, count) = hook(|| {});
    let (second, loser_count) = hook(|| {});
    let gate = Arc::new(Barrier::new(2));
    let answers: Arc<Mutex<Vec<Result<DeliveryObservation, AlreadyBound>>>> =
        Arc::new(Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for bound in [first, second] {
            let signal = Arc::clone(&signal);
            let gate = Arc::clone(&gate);
            let answers = Arc::clone(&answers);
            scope.spawn(move || {
                gate.wait();
                let answer = signal.bind(bound);
                lock(&answers).push(answer);
            });
        }
    });
    let answers = lock(&answers).clone();
    assert_eq!(answers.len(), 2, "both racers answered");
    assert_eq!(
        answers.iter().filter(|answer| answer.is_ok()).count(),
        1,
        "exactly one bind won: {answers:?}"
    );
    assert!(
        answers
            .iter()
            .all(|answer| answer.is_ok() || matches!(answer, Err(AlreadyBound))),
        "the only error is AlreadyBound: {answers:?}"
    );
    assert_eq!(count.load(SeqCst) + loser_count.load(SeqCst), 0);
    signal.mark_closed();
    assert_eq!(signal.release_delivery(), DeliveryObservation::Done);
    assert_eq!(
        count.load(SeqCst) + loser_count.load(SeqCst),
        1,
        "exactly the winning hook ran"
    );
}

/// The honest running fact: while the winner is inside the hook, every
/// observer — the reentrant bind, the observation, an unrelated reader
/// thread — sees `Running`, never `Done`, and no reader blocks on the
/// running callback. The reentrant bind answers `AlreadyBound` without
/// recursing into the hook.
#[test]
fn d5_notifier_runtime_lifetime_a_running_callback_is_observed_running_and_readers_never_block() {
    let signal = Arc::new(EndSignal::new());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (ack_tx, ack_rx) = mpsc::channel::<()>();
    let reentered: Arc<Mutex<Vec<DeliveryObservation>>> = Arc::new(Mutex::new(Vec::new()));
    let binds: Arc<Mutex<Vec<Result<DeliveryObservation, AlreadyBound>>>> =
        Arc::new(Mutex::new(Vec::new()));
    let signal_for_hook = Arc::clone(&signal);
    let reentered_for_hook = Arc::clone(&reentered);
    let binds_for_hook = Arc::clone(&binds);
    // The hook must be `Send + Sync`: a bare `Receiver` is not, so the one
    // consuming thread reaches it through a mutex.
    let ack_for_hook = Mutex::new(ack_rx);
    let (hook, count) = hook(move || {
        entered_tx.send(()).expect("the test still waits");
        lock(&binds_for_hook).push(signal_for_hook.bind(Arc::new(|| {})));
        lock(&reentered_for_hook).push(signal_for_hook.observation());
        let _ = lock(&ack_for_hook).recv_timeout(LONG);
    });
    assert_eq!(signal.bind(hook), Ok(DeliveryObservation::Pending));
    // The producer's admission first: without it the release is the honest
    // refusal the invalid-release fixture pins, and nothing runs.
    signal.mark_closed();
    let (done_tx, done_rx) = mpsc::channel();
    let producer = {
        let signal = Arc::clone(&signal);
        std::thread::spawn(move || {
            let outcome = signal.release_delivery();
            let _ = done_tx.send(outcome);
        })
    };
    bounded("the hook entered", entered_rx);
    assert_eq!(
        signal.observation(),
        DeliveryObservation::Running,
        "a running callback is never a completed delivery"
    );
    let (seen_tx, seen_rx) = mpsc::channel();
    let observed = {
        let signal = Arc::clone(&signal);
        std::thread::spawn(move || {
            let _ = seen_tx.send(signal.observation());
        })
    };
    assert_eq!(
        bounded("the unrelated reader answered", seen_rx),
        DeliveryObservation::Running,
        "observation blocks on nothing"
    );
    observed.join().expect("the reader joins");
    ack_tx.send(()).expect("the hook still waits");
    assert_eq!(
        bounded("the producer returned", done_rx),
        DeliveryObservation::Done
    );
    producer.join().expect("the producer joins");
    assert_eq!(signal.observation(), DeliveryObservation::Done);
    assert_eq!(count.load(SeqCst), 1);
    assert!(
        lock(&binds)
            .iter()
            .all(|answer| matches!(answer, Err(AlreadyBound))),
        "the reentrant bind answers AlreadyBound, no recursion"
    );
    assert!(
        lock(&reentered)
            .iter()
            .all(|seen| *seen == DeliveryObservation::Running),
        "the hook observed its own running state honestly"
    );
}

/// A panicking hook is published truthfully — `Panicked`, never `Done` —
/// and no path ever retries it: a second release, a second bind and every
/// later observation answer the same published panic.
#[test]
fn d5_notifier_runtime_lifetime_a_panicking_hook_is_truthful_and_never_retried() {
    let signal = Arc::new(EndSignal::new());
    let (hook, count) = hook(|| panic!("the scripted terminal failure"));
    assert_eq!(signal.bind(hook), Ok(DeliveryObservation::Pending));
    signal.mark_closed();
    assert_eq!(
        signal.release_delivery(),
        DeliveryObservation::Panicked,
        "the panic is the published outcome"
    );
    assert_eq!(count.load(SeqCst), 1);
    assert_eq!(signal.observation(), DeliveryObservation::Panicked);
    assert_eq!(
        signal.release_delivery(),
        DeliveryObservation::Panicked,
        "no retry"
    );
    assert_eq!(count.load(SeqCst), 1, "the hook ran once");
    assert_eq!(
        signal.bind(Arc::new(|| {})),
        Err(AlreadyBound),
        "once-only: a panicked bind is still bound"
    );
    assert_eq!(signal.observation(), DeliveryObservation::Panicked);
}

/// An invalid release before any mark is the caller's misuse: it invokes
/// nothing, publishes no readiness, and the signal still delivers exactly
/// once through the producer's valid mark+release that follows.
#[test]
fn d5_notifier_runtime_lifetime_an_invalid_release_before_the_mark_invokes_nothing() {
    let signal = Arc::new(EndSignal::new());
    let (hook, count) = hook(|| {});
    assert_eq!(signal.bind(hook), Ok(DeliveryObservation::Pending));
    assert_eq!(
        signal.release_delivery(),
        DeliveryObservation::Pending,
        "the honest refusal: nothing invoked, nothing published"
    );
    assert_eq!(count.load(SeqCst), 0, "an invalid release never invokes");
    assert!(!signal.is_closed());
    signal.mark_closed();
    assert_eq!(signal.release_delivery(), DeliveryObservation::Done);
    assert_eq!(
        count.load(SeqCst),
        1,
        "exactly once, through the valid path"
    );
}

// ---------------------------------------------------------------------
// The RMW handshake under real contention (bounded actual concurrency).
// ---------------------------------------------------------------------

/// The binder-versus-producer race, for real: both threads start at a
/// common barrier and use the actual EndSignal methods only. Bounded
/// rounds alternate a returning and a panicking hook. After BOTH threads
/// have answered (bounded channel waits, then joins — cleanup lands even
/// on a failing round), exactly one invocation has landed and the
/// observation is terminal — `Done` or the truthful `Panicked` — never a
/// stranded `Pending` or `Unbound`. Runtime regression evidence for the
/// modification-order handshake, NOT an exhaustive weak-memory proof.
#[test]
fn d5_notifier_runtime_lifetime_concurrent_bind_and_release_deliver_exactly_once() {
    const ROUNDS: usize = 32;
    for round in 0..ROUNDS {
        let signal = Arc::new(EndSignal::new());
        let panics = round % 2 == 1;
        let (bind_tx, bind_rx) = mpsc::channel();
        let (prod_tx, prod_rx) = mpsc::channel();
        let gate = Arc::new(Barrier::new(2));
        let (hook, count) = hook(move || {
            if panics {
                panic!("the scripted concurrent failure");
            }
        });
        let signal_for_binder = Arc::clone(&signal);
        let signal_for_producer = Arc::clone(&signal);
        let gate_for_binder = Arc::clone(&gate);
        let gate_for_producer = Arc::clone(&gate);
        let binder = std::thread::spawn(move || {
            gate_for_binder.wait();
            let _ = bind_tx.send(signal_for_binder.bind(hook));
        });
        let producer = std::thread::spawn(move || {
            gate_for_producer.wait();
            signal_for_producer.mark_closed();
            let _ = prod_tx.send(signal_for_producer.release_delivery());
        });
        // Both answers bounded; the joins follow the answers, so both
        // threads have finished their work before anything is asserted.
        let binder_answer = bounded("the binder answered", bind_rx);
        let producer_answer = bounded("the producer answered", prod_rx);
        binder.join().expect("the binder joins");
        producer.join().expect("the producer joins");

        assert_eq!(
            count.load(SeqCst),
            1,
            "round {round}: exactly one invocation"
        );
        let terminal = if panics {
            DeliveryObservation::Panicked
        } else {
            DeliveryObservation::Done
        };
        assert_eq!(
            signal.observation(),
            terminal,
            "round {round}: terminal after both complete"
        );
        assert!(
            binder_answer.is_ok(),
            "round {round}: the single binder is never AlreadyBound: {binder_answer:?}"
        );
        assert!(
            !matches!(binder_answer, Ok(DeliveryObservation::Unbound)),
            "round {round}: the binder always knows its own hook: {binder_answer:?}"
        );
        assert!(
            !matches!(producer_answer, DeliveryObservation::Pending),
            "round {round}: the producer never answers pending after its own swap: {producer_answer:?}"
        );
    }
}

// ---------------------------------------------------------------------
// The owned lease and the real producers (real service, real paths).
// ---------------------------------------------------------------------

/// THE retention rule: the lease and its clones keep the REAL exclusive
/// service after the runtime drops its own handle — a competing open stays
/// busy until the LAST lease is gone, then the same root opens again.
#[test]
fn d5_notifier_runtime_lifetime_the_lease_keeps_the_writer_lock_until_its_last_owner_drops() {
    let root = root();
    let (runtime, service) = retained(&root);
    assert_eq!(runtime.establishment(), Establishment::Primary);
    let owner = runtime.tray_owner().expect("the retained primary leases");
    let clone = owner.clone();

    runtime.release_service_for_test();
    drop(service);
    let busy = || WriterLock::acquire(&root.app_data).err();
    assert_eq!(busy(), Some(LockError::Busy), "the leases hold the lock");
    assert!(
        matches!(
            NotifierService::open(&root.app_data, key_of(&root.config_root)),
            Err(ServiceError::Lock(LockError::Busy))
        ),
        "a competing open is the typed busy, never a steal"
    );

    drop(owner);
    assert_eq!(busy(), Some(LockError::Busy), "the clone still holds");

    drop(clone);
    assert!(busy().is_none(), "the last owner's drop releases");
    assert!(
        NotifierService::open(&root.app_data, key_of(&root.config_root)).is_ok(),
        "the same root opens again"
    );
}

/// A bare, unestablished runtime answers the typed pending refusal — the
/// bounded installer's retry fact — and leases nothing.
#[test]
fn d5_notifier_runtime_lifetime_an_unestablished_runtime_answers_pending() {
    let runtime = Arc::new(NotifierRuntime::new());
    assert_eq!(runtime.establishment(), Establishment::Pending);
    assert!(matches!(
        runtime.tray_owner(),
        Err(OwnerUnavailable::Pending)
    ));
}

/// The real busy path: a second runtime's establish meets the first's
/// exclusive lock, publishes the typed verdict and answers the typed
/// `SecondInstance` refusal — the second instance never leases.
#[test]
fn d5_notifier_runtime_lifetime_a_busy_lock_runtime_answers_second_instance() {
    let root = root();
    let first = Arc::new(NotifierRuntime::new());
    start_on(&first, &root, Box::new(|_| {}));
    await_condition("the first instance owns", || first.service().is_ok());
    assert_eq!(first.establishment(), Establishment::Primary);

    let second = Arc::new(NotifierRuntime::new());
    start_on(&second, &root, Box::new(|_| {}));
    await_info("the typed busy verdict", &second, |info| {
        matches!(info.state, NotifierState::SecondInstance)
    });
    assert_eq!(second.establishment(), Establishment::SecondInstance);
    assert!(matches!(
        second.tray_owner(),
        Err(OwnerUnavailable::SecondInstance)
    ));

    first.quit();
    await_condition("the lock releases", || {
        WriterLock::acquire(&root.app_data).is_ok()
    });
}

/// The quit's ownership facts: from the quit's own instant the runtime
/// answers `Ended` — the cleanup has not even dropped the retained
/// service — and a lease acquired BEFORE the quit flips `live` false while
/// still holding the real lock: the pairing promises the lock, not the
/// future.
#[test]
fn d5_notifier_runtime_lifetime_a_quit_ends_ownership_and_flips_a_held_lease() {
    let root = root();
    let (runtime, service) = retained(&root);
    let owner = runtime.tray_owner().expect("the lease before the quit");
    assert!(owner.live());

    runtime.quit();
    assert!(matches!(runtime.tray_owner(), Err(OwnerUnavailable::Ended)));
    assert!(
        runtime.service().is_ok(),
        "the retained handle has not gone"
    );
    assert!(
        !owner.live(),
        "post-acquisition terminal: the same signal flips the lease"
    );
    assert!(
        WriterLock::acquire(&root.app_data).is_err(),
        "the lease still holds the real lock"
    );
    drop(owner);
    drop(service);
}

/// The quit producer's delivery pinned end to end: the bound hook fires
/// EXACTLY once, outside every guard, before the retained service's own
/// drop — and inside the hook the reentrant getter answers the ended fact,
/// the reentrant quit returns at once (no recursion, no wait), and the
/// observation is the honest `Running`.
#[test]
fn d5_notifier_runtime_lifetime_quit_invokes_the_hook_once_outside_guards_and_reentry_is_safe() {
    let root = root();
    let (runtime, service) = retained(&root);
    let reentered: Arc<Mutex<Vec<DeliveryObservation>>> = Arc::new(Mutex::new(Vec::new()));
    let getter: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let runtime_for_hook = Arc::clone(&runtime);
    let reentered_for_hook = Arc::clone(&reentered);
    let getter_for_hook = Arc::clone(&getter);
    let (hook, count) = hook(move || {
        lock(&reentered_for_hook).push(runtime_for_hook.terminal.observation());
        runtime_for_hook.quit();
        lock(&getter_for_hook).push(matches!(
            runtime_for_hook.tray_owner(),
            Err(OwnerUnavailable::Ended)
        ));
        assert!(
            runtime_for_hook.service().is_ok(),
            "the retained service drops only after the delivery"
        );
    });
    assert_eq!(
        runtime.bind_terminal(hook),
        Ok(DeliveryObservation::Pending)
    );
    runtime.quit();
    assert_eq!(count.load(SeqCst), 1, "exactly once");
    assert_eq!(
        runtime.terminal.observation(),
        DeliveryObservation::Done,
        "the quit delivered"
    );
    assert_eq!(
        runtime.bind_terminal(Arc::new(|| {})),
        Err(AlreadyBound),
        "the production registration is once-only"
    );
    let reentered = lock(&reentered).clone();
    assert!(
        reentered
            .iter()
            .all(|seen| *seen == DeliveryObservation::Running),
        "the hook observed its own running state honestly: {reentered:?}"
    );
    let getter = lock(&getter).clone();
    assert!(
        getter.iter().all(|seen| *seen),
        "the reentrant getter answered the ended fact: {getter:?}"
    );
    drop(service);
}

/// The REAL failed scheduler, end to end: the hook is bound BEFORE start
/// (the production order), the scripted sink panics on the first real
/// publication, and the actual wind-down retains admission in its own
/// hold, releases the hold, delivers the hook BEFORE the local service's
/// drop (the exclusive lock is still busy inside the hook), and only then
/// runs the slower cleanup and publication. The reentrant getter inside
/// the hook answers `Ended`; the runtime never owns again.
#[test]
fn d5_notifier_runtime_lifetime_the_failed_wind_down_delivers_before_its_service_drop() {
    let root = root();
    let runtime = Arc::new(NotifierRuntime::new());
    let app_data_for_hook = root.app_data.clone();
    let runtime_for_hook = Arc::clone(&runtime);
    let (hook, count) = hook(move || {
        assert!(
            WriterLock::acquire(&app_data_for_hook).is_err(),
            "the wind-down's local service is still held: delivery precedes the drop"
        );
        assert!(matches!(
            runtime_for_hook.tray_owner(),
            Err(OwnerUnavailable::Ended)
        ));
    });
    assert_eq!(
        runtime.bind_terminal(hook),
        Ok(DeliveryObservation::Pending)
    );
    let sink = {
        let fired = Arc::new(AtomicUsize::new(0));
        Box::new(move |_event: SinkEvent| {
            if fired.fetch_add(1, SeqCst) == 0 {
                panic!("the scripted scheduler failure");
            }
        })
    };
    start_on(&runtime, &root, sink);
    await_condition("the wind-down delivered", || count.load(SeqCst) >= 1);
    await_condition("the wind-down terminal observation completes", || {
        runtime.terminal.observation() == DeliveryObservation::Done
    });
    assert_eq!(count.load(SeqCst), 1, "exactly once");
    assert_eq!(runtime.terminal.observation(), DeliveryObservation::Done);
    await_info("the safe fixed refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert_eq!(runtime.establishment(), Establishment::Ended);
    assert!(matches!(runtime.tray_owner(), Err(OwnerUnavailable::Ended)));
    await_condition("the exclusive lock releases", || {
        WriterLock::acquire(&root.app_data).is_ok()
    });
    assert!(
        runtime
            .start(RuntimeStart {
                context: Context::for_desktop(root.config_root.clone(), "http://127.0.0.1:9"),
                registry: Registry::new(Arc::new(Refusing) as Arc<dyn Dispatcher>),
                app_data_root: root.app_data.clone(),
                clock: Arc::new(SystemClock),
                sink: Box::new(|_| {}),
            })
            .is_err(),
        "a failed scheduler never reopens"
    );
}

/// The retained authority the contract names: a post-establishment
/// `StoreRefused` — the exact word a cycle refusal publishes while the
/// service stays retained — substitutes for nothing and revokes nothing.
/// The lease acquired before the word stays live, and a fresh acquisition
/// still answers the paired lease.
#[test]
fn d5_notifier_runtime_lifetime_a_post_establishment_refusal_keeps_the_lease_live() {
    let root = root();
    let (runtime, _service) = retained(&root);
    let owner = runtime.tray_owner().expect("the paired lease");
    assert!(owner.live());

    publish_word(&runtime, "the fixture's published refusal");
    await_info("the refusal word stands", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert!(
        owner.live(),
        "the published word never revokes the paired admission"
    );
    assert_eq!(runtime.establishment(), Establishment::Primary);
    assert!(
        runtime.tray_owner().is_ok(),
        "the retained service still leases through the refusal"
    );
}

/// `live` reads the admission atomics only: while the test holds the
/// runtime's REAL inner guard, a separate thread's `live` answers bounded
/// — no mutex, no IO, no wait on the holder.
#[test]
fn d5_notifier_runtime_lifetime_live_answers_while_the_runtime_inner_is_held() {
    let root = root();
    let (runtime, _service) = retained(&root);
    let owner = runtime.tray_owner().expect("the paired lease");
    let guard = runtime.hold();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = tx.send(owner.live());
    });
    assert!(
        bounded("live answered under the held guard", rx),
        "the lease's own admission read needs no runtime lock"
    );
    assert!(!guard.scheduler_failed, "the guard is the real inner hold");
    drop(guard);
    reader.join().expect("the reader joins");
}
