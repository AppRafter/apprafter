// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real-loop fixtures for the owned tray runner (WI-925 Slice A, as
//! corrected after NOTE-2340): every fixture drives the actual spawned
//! thread through the production start/wake/stop/observe paths with
//! injected callbacks — no parallel scheduler, no enum-only mirrors.
//! Gates release on assertion failure (their guards open them even
//! while an assertion unwinds); every wait is bounded by a hang guard,
//! so a timeout is an observed failure, never a pass. The reclamation
//! fixtures prove ACTUAL reclamation on every terminal path — Weak
//! leaf upgrades that fail after cleanup and drop sentinels that fire —
//! including a captured-wake destructor that safely re-enters `wake`
//! and the owned leaf reads, which would deadlock (hang-guard failure)
//! if any destructor ran under a held guard.

use std::cell::RefCell;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use super::{
    fire_terminal, spawn_loop, Completion, DrainControl, Leaf, LoopOwner, NoThread, Phase,
    StartError, TerminalCause, TerminalState, ThreadEnd, TrayStop, TrayWake,
};

/// A short positive test-only backstop for the periodic fixtures.
const SHORT_INTERVAL: Duration = Duration::from_millis(40);
/// A longer-than-every-hang-guard interval: periodic drains can never
/// interfere with exact coalescing counts, and a missing wake from
/// stop/Drop cannot be rescued by the backstop.
const IDLE_INTERVAL: Duration = Duration::from_secs(60);
/// Every bounded wait's guard; exceeding it is a failure, not patience.
const HANG_GUARD: Duration = Duration::from_secs(5);
/// House polling step for states that publish no notification of their
/// own (the accepted monitor's stop slices at the same 2 ms).
const POLL_STEP: Duration = Duration::from_millis(2);

/// Recorded first-terminal causes, asserted as an exact sequence.
type Causes = Arc<Mutex<Vec<TerminalCause>>>;

/// A test gate with release-on-failure discipline: the [`ReleaseOnDrop`]
/// guard opens it even while an assertion unwinds, so no blocking side
/// (drain, terminal callback, TLS destructor) can hang past a failure.
struct Gate {
    open: Mutex<bool>,
    signal: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(false),
            signal: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        // Poison recovery mirrors the production leaf: a timed-out wait
        // may panic while holding the lock, and release-on-failure (the
        // guard that opens this gate during unwind) must still work.
        self.open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn open(&self) {
        let mut open = self.lock();
        *open = true;
        drop(open);
        self.signal.notify_all();
    }

    fn wait(&self) {
        let mut open = self.lock();
        let deadline = Instant::now() + HANG_GUARD;
        while !*open {
            let now = Instant::now();
            assert!(now < deadline, "the gate stayed closed past the hang guard");
            let (woken, _) = self
                .signal
                .wait_timeout(open, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            open = woken;
        }
    }

    /// Bounded, NON-panicking wait for TLS destructors: a panic inside a
    /// TLS destructor aborts the whole process, so a hang-guard timeout
    /// is returned as `false` (recorded and asserted by the fixture)
    /// instead of raised. Release-on-failure still opens the gate during
    /// the fixture's own unwind.
    fn wait_bounded(&self) -> bool {
        let mut open = self.lock();
        let deadline = Instant::now() + HANG_GUARD;
        while !*open {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (woken, _) = self
                .signal
                .wait_timeout(open, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            open = woken;
        }
        true
    }
}

struct ReleaseOnDrop(Arc<Gate>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// The event counter a drain callback bumps; waiters wake on every bump
/// instead of sampling a clock.
struct Counter {
    n: Mutex<usize>,
    signal: Condvar,
}

impl Counter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            n: Mutex::new(0),
            signal: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, usize> {
        // Poison recovery, as in Gate: a timed-out waiter may panic while
        // holding the lock; bump/get/wait_for must keep working.
        self.n
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn bump(&self) {
        let mut n = self.lock();
        *n += 1;
        drop(n);
        self.signal.notify_all();
    }

    fn get(&self) -> usize {
        *self.lock()
    }

    /// Waits for the event "at least `at_least` drains happened",
    /// bounded by the hang guard. Timeouts fail; they never pass.
    fn wait_for(&self, at_least: usize) -> usize {
        let mut n = self.lock();
        let deadline = Instant::now() + HANG_GUARD;
        while *n < at_least {
            let now = Instant::now();
            assert!(
                now < deadline,
                "drain count {} never reached {} within the hang guard",
                *n,
                at_least
            );
            let (woken, _) = self
                .signal
                .wait_timeout(n, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            n = woken;
        }
        *n
    }
}

fn drain_counting(counter: Arc<Counter>) -> impl FnMut() -> DrainControl + Send + 'static {
    move || {
        counter.bump();
        DrainControl::Continue
    }
}

fn terminal_recording(causes: Causes) -> impl FnOnce(TerminalCause) + Send + 'static {
    move |cause| causes.lock().expect("cause sink").push(cause)
}

fn causes_recorder() -> Causes {
    Arc::new(Mutex::new(Vec::new()))
}

/// Waits for the loop-end signal as an event on the leaf's condvar.
fn wait_loop_ended(leaf: &Leaf) {
    let mut st = leaf.lock();
    let deadline = Instant::now() + HANG_GUARD;
    while !st.loop_ended {
        let now = Instant::now();
        assert!(now < deadline, "the loop never ended within the hang guard");
        let (woken, _) = leaf.wait_timeout(st, deadline - now);
        st = woken;
    }
}

/// Bounded slicing wait for a terminal state that publishes no
/// notification of its own (`POLL_STEP`, as the accepted monitor does).
fn wait_terminal_state(leaf: &Leaf, want: TerminalState) {
    let deadline = Instant::now() + HANG_GUARD;
    while leaf.lock().terminal_state != want {
        assert!(
            Instant::now() < deadline,
            "the terminal state never reached {want:?} within the hang guard"
        );
        thread::sleep(POLL_STEP);
    }
}

/// The bounded observation absorbed into the deliberate opt-in blocking
/// join: observe (retrying the honest incomplete outcomes `ThreadPending`
/// and `TimedOut` within the hang guard — a timeout is still a failure)
/// until the closure end is observed, then — only in fixtures whose
/// owned gates are already released — join explicitly.
/// [`Completion::ClosureFinished`] is never relabelled as joined: a
/// returned `Joined` always carries an actual `join_blocking` result. A
/// no-thread answer is returned as-is.
fn observe_until_joined(owner: &mut LoopOwner) -> Completion {
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        let observed = owner.observe_within(Duration::from_millis(200));
        match observed {
            Completion::ClosureFinished => {
                let end = owner
                    .join_blocking()
                    .expect("ClosureFinished proves a retained handle");
                return Completion::Joined(end);
            }
            Completion::Joined(_) | Completion::NoThread(_) => return observed,
            Completion::ThreadPending | Completion::TimedOut => {
                assert!(
                    Instant::now() < deadline,
                    "the thread never reported a joined end within the hang guard"
                );
            }
        }
    }
}

/// Destructor-phase states recorded by [`TlsBlock`] (never panicked —
/// a panic inside a TLS destructor aborts the whole process): waiting
/// for release, released through the gate, or the recorded hang-guard
/// timeout the fixture asserts as a failure.
const DTOR_WAITING: usize = 0;
const DTOR_RELEASED: usize = 1;
const DTOR_TIMED_OUT: usize = 2;

/// A REAL thread-local destructor that reports its entry on a channel
/// and then HOLDS the thread's destructor phase until the fixture opens
/// its gate. Its drop never panics: a hang-guard timeout is recorded
/// and asserted by the fixture instead, and release-on-failure still
/// opens the gate during the fixture's own unwind. TLS destructors run
/// only after the loop closure has fully ended, so the entry event is
/// observed proof of closure completion.
struct TlsBlock {
    gate: Arc<Gate>,
    entry: mpsc::Sender<()>,
    completed: Arc<AtomicUsize>,
}

impl Drop for TlsBlock {
    fn drop(&mut self) {
        let _ = self.entry.send(());
        if self.gate.wait_bounded() {
            self.completed.store(DTOR_RELEASED, Ordering::SeqCst);
        } else {
            self.completed.store(DTOR_TIMED_OUT, Ordering::SeqCst);
        }
    }
}

thread_local! {
    static LOOP_TLS: RefCell<Option<TlsBlock>> = const { RefCell::new(None) };
}

/// Counts its own drops: captured callback state must be RECLAIMED on
/// every terminal path, not merely invoked. The sentinel is CAPTURED by
/// a closure, so it fires exactly when the closure itself is dropped.
struct Sentinel(Arc<AtomicUsize>);

impl Drop for Sentinel {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A captured-wake holder whose destructor safely re-enters `wake` and
/// the owned leaf reads at drop time. Callback destructors run under no
/// guard, so this completes; if any destructor ran under a held lock,
/// the drop would deadlock and the hang guard (or the outer harness
/// timeout) would fail the fixture. The wake arrives through the slot
/// the fixture fills right after start; before that there is nothing to
/// re-enter and the counter alone proves the drop.
struct ReentrantDrop {
    slot: Arc<OnceLock<TrayWake>>,
    reentries: Arc<AtomicUsize>,
}

impl Drop for ReentrantDrop {
    fn drop(&mut self) {
        if let Some(wake) = self.slot.get() {
            wake.wake();
            let _ = wake.phase();
            let _ = wake.terminal_state();
            let _ = wake.admission_open();
        }
        self.reentries.fetch_add(1, Ordering::SeqCst);
    }
}

/// A drain closure that CAPTURES a wake through the fixture-filled slot
/// (the audited G696 shape — legal now that callbacks live outside the
/// leaf and hold no Arc<Leaf>), plus a drop sentinel and the re-entry
/// destructor.
fn wake_capturing_drain(
    slot: Arc<OnceLock<TrayWake>>,
    drops: Arc<AtomicUsize>,
    reentries: Arc<AtomicUsize>,
) -> impl FnMut() -> DrainControl + Send + 'static {
    let re = ReentrantDrop {
        slot: Arc::clone(&slot),
        reentries,
    };
    let sentinel = Sentinel(drops);
    move || {
        let _ = (&sentinel, &re, &slot);
        DrainControl::Continue
    }
}

/// A plain drain closure carrying only its drop sentinel.
fn sentinel_drain(drops: Arc<AtomicUsize>) -> impl FnMut() -> DrainControl + Send + 'static {
    let sentinel = Sentinel(drops);
    move || {
        let _ = &sentinel;
        DrainControl::Continue
    }
}

/// A terminal callback carrying its own drop sentinel while recording
/// the observed first cause.
fn sentinel_terminal(
    causes: Causes,
    drops: Arc<AtomicUsize>,
) -> impl FnOnce(TerminalCause) + Send + 'static {
    let sentinel = Sentinel(drops);
    move |cause| {
        let _ = &sentinel;
        causes.lock().expect("cause sink").push(cause);
    }
}

#[test]
fn pre_start_wakes_coalesce_into_one_first_boundary_drain() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(counted.clone()),
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    // The wake handle exists and works before any start — before Shell.
    let wake = owner.wake_handle();
    wake.wake();
    wake.wake();
    wake.wake();
    owner.start().expect("start");
    assert_eq!(counted.wait_for(1), 1, "three asks are one coalesced bit");
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(counted.get(), 1, "the loop ended; no further drains exist");
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
}

#[test]
fn stop_before_start_refuses_later_starts_and_fires_terminal_once() {
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        terminal_recording(causes.clone()),
        SHORT_INTERVAL,
    );
    owner.stop_request();
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::StopRequested));
    assert_eq!(owner.terminal_state(), TerminalState::Done);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
    // Stopped-before-start refuses any later start, immediately.
    assert_eq!(owner.start(), Err(StartError::AdmissionClosed));
    assert_eq!(owner.start(), Err(StartError::AdmissionClosed));
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::NoThread(NoThread::NeverStarted)
    );
    assert_eq!(
        causes.lock().expect("causes").len(),
        1,
        "the terminal fired exactly once"
    );
}

#[test]
fn spawn_failure_is_typed_terminal_and_never_restarts() {
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        terminal_recording(causes.clone()),
        SHORT_INTERVAL,
    );
    // Failing spawn injected through the SAME production start handling.
    owner.set_spawn_hook(Box::new(|_leaf, _callbacks| {
        Err(io::Error::other("spawn refused by the fixture"))
    }));
    assert_eq!(owner.start(), Err(StartError::SpawnFailed));
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::SpawnFailed));
    assert_eq!(owner.terminal_state(), TerminalState::Done);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::SpawnFailed]
    );
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::NoThread(NoThread::SpawnFailed)
    );
    // After the failure, new start admission stays closed.
    assert_eq!(owner.start(), Err(StartError::AdmissionClosed));
    assert_eq!(causes.lock().expect("causes").len(), 1);
}

#[test]
fn racing_stop_still_retains_the_successful_spawn_handle() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(counted.clone()),
        terminal_recording(causes.clone()),
        SHORT_INTERVAL,
    );
    owner.set_spawn_hook(Box::new(|leaf, callbacks| {
        // A concurrent stop lands between reservation and spawn success:
        // it closes admission and fires the pending terminal, and the
        // spawn STILL succeeds and its handle is STILL retained.
        leaf.close(TerminalCause::StopRequested, false);
        fire_terminal(&leaf, &callbacks);
        spawn_loop(leaf, callbacks, SHORT_INTERVAL)
    }));
    assert_eq!(owner.start(), Ok(()));
    // The retained handle joins: a false NoThread answer is impossible.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::StopRequested));
    assert_eq!(
        causes.lock().expect("causes").len(),
        1,
        "exactly one terminal"
    );
    assert_eq!(counted.get(), 0, "the raced loop ended before any drain");
}

#[test]
fn asks_piled_behind_a_held_drain_coalesce_into_one_boundary_drain() {
    let counted = Counter::new();
    let gate = Gate::new();
    let _release = ReleaseOnDrop(gate.clone());
    let counter = counted.clone();
    let hold_gate = gate.clone();
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            if counter.get() == 2 {
                hold_gate.wait(); // hold the loop inside its admitted drain
            }
            DrainControl::Continue
        },
        terminal_recording(causes_recorder()),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    // Drain 1: the first boundary consumed one ask and none was lost.
    wake.wake();
    assert_eq!(counted.wait_for(1), 1);
    // Drain 2: held INSIDE the admitted drain, so the loop cannot touch
    // the leaf while the fixture piles asks on it.
    wake.wake();
    assert_eq!(counted.wait_for(2), 2);
    wake.wake();
    wake.wake();
    wake.wake();
    // All three asks were set before the held drain ended: they are ONE
    // coalesced bit at the next boundary, and none is lost.
    gate.open();
    assert_eq!(counted.wait_for(3), 3);
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(counted.get(), 3, "three piled asks drained exactly once");
}

#[test]
fn no_ask_periodic_backstop_drains_while_idle() {
    let counted = Counter::new();
    let mut owner = LoopOwner::with_interval(
        drain_counting(counted.clone()),
        terminal_recording(causes_recorder()),
        SHORT_INTERVAL,
    );
    owner.start().expect("start");
    // Not a single wake() call: three drains prove the fixed monotonic
    // backstop samples on its own.
    assert_eq!(counted.wait_for(3), 3);
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
}

#[test]
fn continuous_asks_do_not_postpone_the_fixed_backstop() {
    let counted = Counter::new();
    let mut owner = LoopOwner::with_interval(
        drain_counting(counted.clone()),
        terminal_recording(causes_recorder()),
        SHORT_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    // A sustained ask storm (one ask per ~10 ms for 60 iterations). If
    // every ask postponed the backstop, only ask drains would ever run
    // and the count would stall at the ask count; with the fixed
    // backstop the periodic drains keep firing and add several extra
    // drains beyond every ask.
    let asks = 60;
    for _ in 0..asks {
        wake.wake();
        thread::sleep(Duration::from_millis(10));
    }
    let drains = counted.wait_for(asks + 3);
    assert!(
        drains >= asks + 3,
        "the backstop was postponed by asks: only {drains} drains for {asks} asks"
    );
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
}

#[test]
fn reentrant_ask_from_the_drain_wakes_the_next_boundary() {
    let counted = Counter::new();
    let counter = counted.clone();
    // The wake handle is handed to the drain through a slot the fixture
    // fills right after start; the first drain re-enters `wake` from the
    // loop thread itself, holding no leaf lock.
    let slot: Arc<OnceLock<TrayWake>> = Arc::new(OnceLock::new());
    let re_wake_slot = Arc::clone(&slot);
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            if counter.get() == 1 {
                if let Some(wake) = re_wake_slot.get() {
                    wake.wake();
                }
            }
            DrainControl::Continue
        },
        terminal_recording(causes_recorder()),
        IDLE_INTERVAL,
    );
    owner.start().expect("start");
    let wake = owner.wake_handle();
    let _ = slot.set(wake.clone());
    wake.wake();
    counted.wait_for(1);
    // The reentrant ask woke the very next boundary — no deadlock, no
    // lost ask. The first drain may already have consumed it, so only
    // the total is exact.
    assert_eq!(counted.wait_for(2), 2);
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(
        counted.get(),
        2,
        "exactly the original ask and its reentry ran"
    );
}

#[test]
fn slow_drain_times_out_then_a_retry_joins() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let gate = Gate::new();
    let _release = ReleaseOnDrop(gate.clone());
    let counter = counted.clone();
    let slow_gate = gate.clone();
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            if counter.get() == 1 {
                slow_gate.wait(); // a deliberately uncooperative drain
            }
            DrainControl::Continue
        },
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(counted.wait_for(1), 1, "the drain was admitted and is slow");
    // A slow callback is NOT a clean shutdown: the bounded budget
    // observes an incomplete outcome, honestly.
    assert_eq!(
        owner.observe_within(Duration::from_millis(50)),
        Completion::TimedOut
    );
    gate.open();
    owner.stop_request();
    // The retry observes the actual end and joins the real thread.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
}

#[test]
fn stop_during_an_admitted_drain_admits_at_most_one_late_drain() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let gate = Gate::new();
    let _release = ReleaseOnDrop(gate.clone());
    let counter = counted.clone();
    let slow_gate = gate.clone();
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            if counter.get() == 1 {
                slow_gate.wait();
            }
            DrainControl::Continue
        },
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(counted.wait_for(1), 1);
    // Stop lands while the admitted drain is still outside the guards;
    // the terminal fires on those racing facts.
    owner.stop_request();
    assert_eq!(owner.terminal_state(), TerminalState::Done);
    gate.open();
    // The already-admitted drain finishes late — and it is the last one.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(counted.get(), 1, "no drain runs after the admission closed");
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
}

#[test]
fn drain_panic_closes_admission_and_joins_panicked() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let counter = counted.clone();
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            panic!("the fixture drain unwinds");
        },
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(counted.wait_for(1), 1);
    // The loop's own catch closes admission as LoopPanic, and the joined
    // thread reports Clean — the panic never escaped the loop's own
    // guard. (A joined Panicked end is reserved for an unwind that
    // escapes even that catch.)
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::LoopPanic));
    assert_eq!(owner.terminal_state(), TerminalState::Done);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::LoopPanic]
    );
    // Panic closed admission: asks and starts stay closed.
    wake.wake();
    assert_eq!(owner.start(), Err(StartError::AdmissionClosed));
    assert_eq!(counted.get(), 1);
}

#[test]
fn drain_control_stop_ends_the_loop_and_fires_terminal_once() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let counter = counted.clone();
    let mut owner = LoopOwner::with_interval(
        move || {
            counter.bump();
            DrainControl::Stop
        },
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(counted.wait_for(1), 1);
    // The SourceGone-equivalent answer ends the loop cleanly; the joined
    // thread is Clean while the admission cause is DrainStop.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::DrainStop));
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::DrainStop]
    );
    wake.wake();
    assert_eq!(counted.get(), 1, "a closed loop never drains again");
}

#[test]
fn terminal_panic_is_recorded_failed_not_clean() {
    let causes = causes_recorder();
    let sink = Arc::clone(&causes);
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        move |cause| {
            sink.lock().expect("cause sink").push(cause);
            panic!("the fixture terminal unwinds");
        },
        IDLE_INTERVAL,
    );
    owner.start().expect("start");
    // stop_request runs the panicking terminal and must not propagate
    // its panic; the failure is recorded instead of a clean teardown.
    owner.stop_request();
    assert_eq!(owner.terminal_state(), TerminalState::Failed);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
    // The LOOP end is a separate fact from the callback failure, and it
    // is clean.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    // Drop over an already-failed terminal never re-fires it.
    drop(owner);
    assert_eq!(causes.lock().expect("causes").len(), 1);
}

#[test]
fn terminal_in_progress_is_not_a_completed_callback() {
    let causes = causes_recorder();
    let gate = Gate::new();
    let _release = ReleaseOnDrop(gate.clone());
    let sink = Arc::clone(&causes);
    let slow_gate = gate.clone();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        move |cause| {
            slow_gate.wait();
            sink.lock().expect("cause sink").push(cause);
        },
        IDLE_INTERVAL,
    );
    let leaf = Arc::clone(&owner.leaf);
    owner.start().expect("start");
    // Drop the owner on a helper thread: the drop claims the pending
    // terminal and runs it OUTSIDE every guard — blocked here by the
    // fixture gate. The helper thread cannot return until it completes.
    let dropper = thread::spawn(move || drop(owner));
    wait_terminal_state(&leaf, TerminalState::Running);
    // A callback in progress is not a completed callback: no cause has
    // been recorded yet.
    assert!(causes.lock().expect("causes").is_empty());
    gate.open();
    dropper
        .join()
        .expect("the drop returned after its terminal completed");
    wait_loop_ended(&leaf);
    assert_eq!(leaf.lock().terminal_state, TerminalState::Done);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::OwnerDropped]
    );
    assert_eq!(
        leaf.lock().phase,
        Phase::Closed(TerminalCause::OwnerDropped)
    );
}

#[test]
fn loop_end_visible_while_thread_tail_blocks_reports_thread_pending() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let gate = Gate::new();
    let _release = ReleaseOnDrop(gate.clone());
    let counter = counted.clone();
    let sink = Arc::clone(&causes);
    let slow_gate = gate.clone();
    let tls_gate = gate.clone();
    let tls_completed = Arc::new(AtomicUsize::new(DTOR_RELEASED));
    let (entry_tx, _entry_rx) = mpsc::channel();
    let mut owner = LoopOwner::with_interval(
        move || {
            let first = counter.get() == 0;
            counter.bump();
            if first {
                // Register a REAL thread-local destructor on the loop
                // thread with an always-open gate: this fixture pins the
                // TERMINAL-TAIL window (the post-end callback runs
                // INSIDE the closure after the loop-end signal); the
                // dedicated held-destructor fixture below covers the
                // destructor window itself.
                LOOP_TLS.with(|slot| {
                    *slot.borrow_mut() = Some(TlsBlock {
                        gate: Arc::clone(&tls_gate),
                        entry: entry_tx.clone(),
                        completed: Arc::clone(&tls_completed),
                    });
                });
            }
            DrainControl::Stop
        },
        move |cause| {
            slow_gate.wait(); // the post-end tail blocks inside the closure
            sink.lock().expect("cause sink").push(cause);
        },
        SHORT_INTERVAL,
    );
    owner.start().expect("start");
    assert_eq!(
        counted.wait_for(1),
        1,
        "the fixture drain ran and stopped the loop"
    );
    // The loop-end signal is visible but the closure is still running
    // its own tail: ThreadPending, retried later — never a blocking
    // join.
    assert_eq!(owner.observe_within(HANG_GUARD), Completion::ThreadPending);
    gate.open();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::DrainStop));
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::DrainStop]
    );
}

#[test]
fn observer_returns_while_tls_destructor_blocks_then_join_blocking_covers_dtors() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let tail_gate = Gate::new();
    let tls_gate = Gate::new();
    let _release_tail = ReleaseOnDrop(tail_gate.clone());
    let _release_tls = ReleaseOnDrop(tls_gate.clone());
    let (entry_tx, entry_rx) = mpsc::channel();
    let completed = Arc::new(AtomicUsize::new(DTOR_WAITING));
    let counter = counted.clone();
    let sink = Arc::clone(&causes);
    let tail = tail_gate.clone();
    let tls_hold = tls_gate.clone();
    let tls_entry = entry_tx;
    let tls_completed = Arc::clone(&completed);
    let mut owner = LoopOwner::with_interval(
        move || {
            let first = counter.get() == 0;
            counter.bump();
            if first {
                // Register a REAL thread-local destructor on the loop
                // thread; it reports entry and then HOLDS the thread's
                // destructor phase until the fixture releases it.
                LOOP_TLS.with(|slot| {
                    *slot.borrow_mut() = Some(TlsBlock {
                        gate: Arc::clone(&tls_hold),
                        entry: tls_entry.clone(),
                        completed: Arc::clone(&tls_completed),
                    });
                });
            }
            DrainControl::Stop
        },
        move |cause| {
            tail.wait(); // hold the loop's post-end terminal tail first
            sink.lock().expect("cause sink").push(cause);
        },
        SHORT_INTERVAL,
    );
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(
        counted.wait_for(1),
        1,
        "the admitted drain blocks in the terminal tail"
    );
    // Honest incomplete outcome, exact: the loop end is visible while
    // the closure is still inside its terminal tail — ThreadPending,
    // never a blocking call.
    assert_eq!(owner.observe_within(HANG_GUARD), Completion::ThreadPending);
    // Release the tail: the closure ends and the REAL TLS destructor
    // starts, reports entry and then holds. The entry event is observed
    // proof of closure completion — a coordinated state, not a polled
    // race.
    tail_gate.open();
    entry_rx
        .recv_timeout(HANG_GUARD)
        .expect("the registered TLS destructor entered within the hang guard");
    // While the destructor HOLDS the thread's destructor phase, the
    // bounded observer must return — promptly, repeatedly — with the
    // handle RETAINED and never a join: a blocking join here would hang
    // past the outer timeout and fail.
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::ClosureFinished
    );
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::ClosureFinished
    );
    assert_eq!(
        completed.load(Ordering::SeqCst),
        DTOR_WAITING,
        "the destructor is demonstrably still held"
    );
    // Release the destructor from the fixture's deliberate cleanup path
    // (release-on-failure also opens it during unwind), then join
    // explicitly: the join's return proves the registered destructor
    // phase completed.
    tls_gate.open();
    assert_eq!(owner.join_blocking(), Some(ThreadEnd::Clean));
    assert_eq!(
        completed.load(Ordering::SeqCst),
        DTOR_RELEASED,
        "join_blocking returned before the destructor phase completed"
    );
    // Repeated joins return the stored result; repeated bounded
    // observations return the recorded Joined without consuming
    // anything.
    assert_eq!(owner.join_blocking(), Some(ThreadEnd::Clean));
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::DrainStop));
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::DrainStop]
    );
}

#[test]
fn drop_wakes_the_idle_loop_and_detaches_without_joining() {
    let counted = Counter::new();
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(counted.clone()),
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let leaf = Arc::clone(&owner.leaf);
    owner.start().expect("start");
    // The drop runs on a helper thread: it must return without joining
    // (the 60 s backstop cannot rescue a missing wake inside the 5 s
    // guard), fire the pending terminal outside guards, and let the
    // retained handle detach.
    thread::spawn(move || drop(owner))
        .join()
        .expect("the drop returned without joining");
    wait_loop_ended(&leaf);
    assert_eq!(leaf.lock().terminal_state, TerminalState::Done);
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::OwnerDropped]
    );
    assert_eq!(
        leaf.lock().phase,
        Phase::Closed(TerminalCause::OwnerDropped)
    );
    assert_eq!(counted.get(), 0, "the idle loop ended without any drain");
}

#[test]
fn drop_before_start_reclaims_callbacks_and_leaf() {
    let drops = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let owner = LoopOwner::with_interval(
        sentinel_drain(Arc::clone(&drops)),
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        IDLE_INTERVAL,
    );
    let weak_leaf = Arc::downgrade(&owner.leaf);
    // Never-started drop: Drop still closes admission (OwnerDropped),
    // fires the pending terminal outside guards, and — with no thread
    // and no external strong refs left — reclaims the shared callbacks
    // AND the leaf.
    drop(owner);
    assert!(
        weak_leaf.upgrade().is_none(),
        "the leaf stayed alive after the owner was dropped"
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "both captured closures were reclaimed"
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::OwnerDropped]
    );
}

#[test]
fn pre_start_stop_reclaims_callbacks_and_leaf() {
    let drops = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let owner = LoopOwner::with_interval(
        sentinel_drain(Arc::clone(&drops)),
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    let weak_leaf = Arc::downgrade(&owner.leaf);
    // Explicit pre-start stop: the terminal fires once through the
    // shared callbacks, the wake's owned reads admit the closure, and
    // cleanup reclaims everything the callbacks captured.
    owner.stop_request();
    assert_eq!(owner.terminal_state(), TerminalState::Done);
    assert!(!wake.admission_open(), "asks and starts stay closed");
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
    drop(owner);
    drop(wake);
    assert!(weak_leaf.upgrade().is_none(), "the leaf survived its owner");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "both captured closures were reclaimed"
    );
}

#[test]
fn spawn_failure_reclaims_callbacks_and_leaf() {
    let drops = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        sentinel_drain(Arc::clone(&drops)),
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        SHORT_INTERVAL,
    );
    owner.set_spawn_hook(Box::new(|_leaf, _callbacks| {
        Err(io::Error::other("spawn refused by the fixture"))
    }));
    let weak_leaf = Arc::downgrade(&owner.leaf);
    assert_eq!(owner.start(), Err(StartError::SpawnFailed));
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::SpawnFailed));
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::SpawnFailed]
    );
    // No thread ever existed; dropping the owner still releases the
    // shared callbacks and the leaf.
    drop(owner);
    assert!(weak_leaf.upgrade().is_none(), "the leaf survived its owner");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "both captured closures were reclaimed"
    );
}

#[test]
fn running_stop_join_reclaims_callbacks_and_leaf() {
    let drops = Arc::new(AtomicUsize::new(0));
    let reentries = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let slot: Arc<OnceLock<TrayWake>> = Arc::new(OnceLock::new());
    let mut owner = LoopOwner::with_interval(
        wake_capturing_drain(
            Arc::clone(&slot),
            Arc::clone(&drops),
            Arc::clone(&reentries),
        ),
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    let _ = slot.set(wake.clone());
    let weak_leaf = Arc::downgrade(&owner.leaf);
    owner.start().expect("start");
    // The captured wake (the audited G696 shape) stays legal: the drain
    // ran with the loop alive and no cycle pinned anything.
    owner.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
    // After the joined thread, the owner drop and the removal of every
    // external strong reference — the wake AND the fixture's own slot,
    // which itself pins a wake — the leaf and BOTH captured closures
    // are gone; the captured wake's destructor re-entered wake and the
    // owned reads guard-free, exactly once.
    drop(owner);
    drop(wake);
    drop(slot);
    assert!(weak_leaf.upgrade().is_none(), "the leaf survived its owner");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "both captured closures were reclaimed"
    );
    assert_eq!(
        reentries.load(Ordering::SeqCst),
        1,
        "the captured wake's destructor re-entered wake/reads exactly once"
    );
}

#[test]
fn drain_panic_reclaims_callbacks_and_leaf() {
    let drops = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let drain_drops = Arc::clone(&drops);
    let mut owner = LoopOwner::with_interval(
        {
            let sentinel = Sentinel(drain_drops);
            move || {
                let _ = &sentinel;
                panic!("the fixture drain unwinds");
            }
        },
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        IDLE_INTERVAL,
    );
    let wake = owner.wake_handle();
    let weak_leaf = Arc::downgrade(&owner.leaf);
    owner.start().expect("start");
    wake.wake();
    // The panicking drain's closure box is dropped during the unwind —
    // outside every guard — and the loop's catch closes admission.
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::LoopPanic));
    drop(owner);
    drop(wake);
    assert!(weak_leaf.upgrade().is_none(), "the leaf survived its owner");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "both captured closures were reclaimed"
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::LoopPanic]
    );
}

// WI-926: the quit-side stop handle. The same authoritative leaf, a weak
// edge to the callbacks, the EXISTING fire_terminal — proven on the real
// loop, including the outliving-owner degradation and a stop captured
// inside a callback.

#[test]
fn a_stop_handle_closes_admission_and_fires_the_terminal_once_like_the_owner() {
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let stop = owner.stop_handle();
    let wake = owner.wake_handle();
    let weak_leaf = Arc::downgrade(&owner.leaf);
    owner.start().expect("start");
    // The handle closes the SAME leaf: asks refuse, admission reads closed.
    stop.stop_request();
    assert!(!wake.admission_open(), "the handle closed the shared leaf");
    assert_eq!(owner.phase(), Phase::Closed(TerminalCause::StopRequested));
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested],
        "the existing terminal hook fired exactly once"
    );
    // A second handle stop is the once-guard's no-op; the owner's own stop
    // neither re-fires nor changes the first cause.
    stop.stop_request();
    owner.stop_request();
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
    // The handle holds the leaf strongly: only after it is dropped too does
    // the leaf go, with the callbacks already reclaimed by the join.
    drop(owner);
    drop(wake);
    assert!(
        weak_leaf.upgrade().is_some(),
        "the handle's strong leaf edge keeps the leaf readable"
    );
    drop(stop);
    assert!(
        weak_leaf.upgrade().is_none(),
        "the leaf survived every edge"
    );
}

#[test]
fn a_stop_handle_before_start_refuses_the_start_and_fires_the_terminal() {
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let stop = owner.stop_handle();
    stop.stop_request();
    assert_eq!(
        owner.start(),
        Err(StartError::AdmissionClosed),
        "a pre-start handle stop refuses any later start"
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested],
        "the pre-start terminal fired once"
    );
    assert_eq!(
        owner.observe_within(HANG_GUARD),
        Completion::NoThread(NoThread::NeverStarted)
    );
}

#[test]
fn a_stop_handle_racing_a_reserved_start_still_ends_the_loop_at_its_boundary() {
    let causes = causes_recorder();
    let mut owner = LoopOwner::with_interval(
        drain_counting(Counter::new()),
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let stop = owner.stop_handle();
    // The reservation wins the race in this interleaving: the handle is
    // still retained, and the loop observes the closure at its first
    // boundary instead of running forever.
    owner
        .start()
        .expect("the reserved start kept its retained handle");
    stop.stop_request();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean),
        "the loop ended through the normal boundary, not a second algorithm"
    );
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
}

#[test]
fn a_stop_captured_inside_a_drain_closes_admission_exactly_once() {
    let causes = causes_recorder();
    let stops = Arc::new(AtomicUsize::new(0));
    let drain_stops = Arc::clone(&stops);
    let stop_cell: Arc<OnceLock<TrayStop>> = Arc::new(OnceLock::new());
    let cell_for_owner = Arc::clone(&stop_cell);
    let mut owner = LoopOwner::with_interval(
        move || {
            if let Some(stop) = cell_for_owner.get() {
                drain_stops.fetch_add(1, Ordering::SeqCst);
                stop.stop_request();
            }
            DrainControl::Continue
        },
        terminal_recording(causes.clone()),
        IDLE_INTERVAL,
    );
    let stop = owner.stop_handle();
    stop_cell
        .set(stop.clone())
        .expect("one stop handle into the capture cell");
    let wake = owner.wake_handle();
    owner.start().expect("start");
    wake.wake();
    assert_eq!(
        observe_until_joined(&mut owner),
        Completion::Joined(ThreadEnd::Clean)
    );
    assert_eq!(
        owner.phase(),
        Phase::Closed(TerminalCause::StopRequested),
        "the captured handle closed the same authoritative leaf"
    );
    assert_eq!(stops.load(Ordering::SeqCst), 1, "the drain stopped once");
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested],
        "the terminal fired once despite owner, handle and captured-handle stops"
    );
    owner.stop_request();
    stop.stop_request();
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::StopRequested]
    );
}

#[test]
fn a_stop_handle_outliving_the_owner_degrades_to_the_leaf_closure_alone() {
    let drops = Arc::new(AtomicUsize::new(0));
    let causes = causes_recorder();
    let weak_callbacks: Arc<OnceLock<std::sync::Weak<super::Callbacks>>> =
        Arc::new(OnceLock::new());
    let callbacks_cell = Arc::clone(&weak_callbacks);
    let mut owner = LoopOwner::with_interval(
        {
            let sentinel = Sentinel(Arc::clone(&drops));
            move || {
                let _ = &sentinel;
                DrainControl::Continue
            }
        },
        sentinel_terminal(causes.clone(), Arc::clone(&drops)),
        IDLE_INTERVAL,
    );
    let stop = owner.stop_handle();
    let leaf_for_weak = Arc::downgrade(&owner.leaf);
    owner.start().expect("start");
    // Hand the fixture the callbacks' weakness AFTER they exist (the owner
    // built them at construction; the thread holds them while it runs).
    callbacks_cell
        .set(Arc::downgrade(&owner.callbacks))
        .expect("one callbacks weakness into the cell");
    // Owner drop runs the terminal cleanup itself; the thread then ends and
    // releases the callbacks. Bounded poll: a timeout is a failure.
    drop(owner);
    let deadline = Instant::now() + HANG_GUARD;
    while drops.load(Ordering::SeqCst) < 2 {
        assert!(
            Instant::now() < deadline,
            "the owner's own teardown never reclaimed the callbacks"
        );
        thread::sleep(POLL_STEP);
    }
    assert!(
        callbacks_cell
            .get()
            .is_some_and(|weak| weak.upgrade().is_none()),
        "the callbacks are gone while the handle's leaf edge lives on"
    );
    // The degraded stop: the leaf closure stands (first cause OwnerDropped),
    // the weak upgrade fails, and no second terminal algorithm runs.
    stop.stop_request();
    assert_eq!(
        causes.lock().expect("causes").as_slice(),
        &[TerminalCause::OwnerDropped],
        "the handle never re-fires or rewrites the first cause"
    );
    assert!(
        leaf_for_weak.upgrade().is_some(),
        "the handle holds the leaf"
    );
    drop(stop);
    assert!(
        leaf_for_weak.upgrade().is_none(),
        "the leaf went with the handle"
    );
}
