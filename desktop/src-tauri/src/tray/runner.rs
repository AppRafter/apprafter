// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's owned coalesced wake loop (WI-925 Slice A, NOTE-2336
//! implementation authority as corrected by the supervisor's
//! review-corrections after NOTE-2340): one non-`Clone` [`LoopOwner`],
//! one spawned thread, one coalesced ask bit and one fixed monotonic
//! backstop — the runner the later delivery slice (B) and the Shell
//! wiring (WI-926) hang off, with no Shell, no native backend and no
//! delivery here.
//!
//! Ownership is a tree, never a cycle. The owner exclusively retains the
//! [`JoinHandle`]; the spawned thread's closure owns (Arcs to) the leaf
//! AND the shared callbacks; a clonable [`TrayWake`] owns ONLY the
//! predicate/phase/admission leaf — never callbacks, delivery or the
//! owner — and is available before Shell or LockMachine exist. The
//! injected callbacks live in [`Callbacks`], a separate owner/thread-
//! shared object that holds no leaf handle and is unreachable from
//! [`TrayWake`], so a stored callback that captures a wake forms NO
//! `Leaf → callback → TrayWake → Leaf` cycle (the NOTE-2340/GOTCHA-696
//! defect this shape replaces): every strong path to the leaf ends at
//! the owner, the thread or an external wake holder, and dropping those
//! reclaims the leaf and every captured object (proven by the
//! reclamation fixtures). There are exactly TWO locks — the leaf's
//! state mutex and the callbacks' slot mutex — with a declared graph:
//! each is acquired ALONE, never nested, never held across a call; both
//! boxes move out before their guard drops, so callback destructors and
//! the final `Arc` drop run under no guard. Start reservation, asks,
//! drain admission, the backstop, stop and the phase snapshot serialize
//! on the leaf.
//!
//! Terminal honesty: stop, drain stop, loop panic, spawn failure,
//! pre-start stop and owner drop all close the same admission gate once
//! (first cause wins) and fire the terminal callback exactly once — the
//! boxed callback in its slot IS the once-guard, claimed under the leaf
//! and invoked outside every lock, with its panic caught and recorded
//! as [`TerminalState::Failed`] instead of a clean teardown. A callback
//! in progress is [`TerminalState::Running`], not a completed callback.
//! Loop end, terminal completion, closure end and actual OS thread
//! completion are separate facts: [`LoopOwner::observe_within`] observes
//! the loop-end signal with a bounded condvar wait and NEVER joins or
//! takes the handle — a finished closure answers
//! [`Completion::ClosureFinished`] with the handle retained, because
//! `is_finished()` reports only the closure's end and the thread's TLS
//! destructors may still be running (or stalling) beyond it. The actual
//! joined thread is observed only through the explicit, deliberately
//! unbounded [`LoopOwner::join_blocking`] opt-in. A successful spawn
//! whose stop raced ahead
//! still retains its handle; `Drop` never joins — a retained unfinished
//! handle detaches, honestly unverified. The exact Shell slot wiring
//! belongs to WI-926: it takes the owner out of its slot before any
//! start/observe/drop callback runs.

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, WaitTimeoutResult, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The production backstop: a fixed 5-second monotonic period. Public
/// callers cannot disable or lengthen it; only the crate's test module
/// constructs a shorter positive interval.
const BACKSTOP: Duration = Duration::from_secs(5);

/// The spawned loop thread's name, in the tray's naming series.
const THREAD_NAME: &str = "tray-runner";

/// What one admitted drain answers. [`DrainControl::Stop`] closes
/// admission and ends the loop — the future delivery's SourceGone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainControl {
    /// Keep the loop alive and wait for the next ask or backstop.
    Continue,
    /// The source is gone: close admission and end the loop.
    Stop,
}

/// Why a [`LoopOwner::start`] refused or failed, typed for the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The start was already reserved once for this owner.
    AlreadyStarted,
    /// Admission is closed (a stop, failure or drop came first); no
    /// later start is ever admitted.
    AdmissionClosed,
    /// The OS thread spawn itself failed; no thread exists.
    SpawnFailed,
}

/// The first cause that closed admission. Exactly one variant wins for
/// the owner's whole life and is reported to the terminal callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalCause {
    /// [`LoopOwner::stop_request`] closed admission first — before the
    /// start or while the loop ran.
    StopRequested,
    /// The drain answered [`DrainControl::Stop`] (SourceGone).
    DrainStop,
    /// The whole loop unwound; admission stays closed.
    LoopPanic,
    /// The OS spawn failed after reservation; no thread exists.
    SpawnFailed,
    /// [`LoopOwner`] was dropped; it never joins.
    OwnerDropped,
}

/// The terminal callback's honest lifecycle. `Running` is a callback in
/// progress — explicitly not a completed callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalState {
    /// No terminal closure has claimed the callback yet.
    Pending,
    /// The callback was claimed and is executing outside guards.
    Running,
    /// The callback returned.
    Done,
    /// The callback panicked; recorded here instead of a clean claim.
    Failed,
}

/// A phase snapshot read through the shared leaf. `Closed` is the
/// admission truth even while one already-admitted drain may still be
/// finishing late outside the guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Pure construction: nothing reserved, admission open.
    Idle,
    /// Reserved; the OS spawn has not succeeded yet.
    Starting,
    /// The one thread runs, parked or between drains.
    Running,
    /// An admitted drain callback is executing outside guards.
    Draining,
    /// Admission is closed; the cause is the first one recorded.
    Closed(TerminalCause),
}

/// Why no thread exists. Both answers are immediate: there is nothing
/// to wait for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoThread {
    /// `start` was never called (or was refused before any reservation).
    NeverStarted,
    /// The start reserved and the spawn failed.
    SpawnFailed,
}

/// The actual joined thread's end, distinguished from a mere exit flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadEnd {
    /// The thread finished without unwinding.
    Clean,
    /// The thread's closure unwound past the loop's own catch; the join
    /// observed that panic.
    Panicked,
}

/// The bounded completion outcome of [`LoopOwner::observe_within`].
/// Each variant proves only the fields it actually observed — no
/// variant claims native teardown, and the observer NEVER joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// No thread exists; the reason is immediate.
    NoThread(NoThread),
    /// The recorded result of an actual explicit [`LoopOwner::
    /// join_blocking`] (or a thread whose join already happened in
    /// this owner). Bounded observation alone can never produce this.
    Joined(ThreadEnd),
    /// The loop end is visible but the loop's closure has not finished
    /// yet (its own post-end tail — terminal completion — may still
    /// run); retry observe later.
    ThreadPending,
    /// The loop end AND the loop closure's end were observed. This
    /// proves ONLY the closure ended: the thread's TLS-destructor phase
    /// and its actual termination remain UNOBSERVED, and the retained
    /// handle is still held. It is explicitly not
    /// [`Completion::Joined`] and not a clean shutdown claim; only the
    /// deliberate [`LoopOwner::join_blocking`] can produce a Joined
    /// answer.
    ClosureFinished,
    /// The budget elapsed without observing the loop end — an observed
    /// incomplete outcome, never a teardown claim.
    TimedOut,
}

type DrainCb = Box<dyn FnMut() -> DrainControl + Send>;
type TerminalCb = Box<dyn FnOnce(TerminalCause) + Send>;

/// The leaf's serialized state: reservation, asks, admission, backstop
/// and phase — one mutex for all of it, and NO callback storage: the
/// NOTE-2340/GOTCHA-696 cycle (`Leaf → stored drain → TrayWake → Leaf`)
/// is structurally impossible from this type.
struct LeafState {
    reserved: bool,
    spawn_failed: bool,
    stopped: bool,
    cause: Option<TerminalCause>,
    ask: bool,
    loop_ended: bool,
    next_backstop: Option<Instant>,
    phase: Phase,
    terminal_state: TerminalState,
}

/// The shared leaf: the ONE state mutex of this module with the condvar
/// every waiter (loop thread and bounded observer) sleeps on. No user
/// code ever runs under its guard, so a poison — possible only from a
/// bug in these critical sections themselves — is recovered by taking
/// the recorded state as-is; recovery never reopens work or busy-spins.
pub(crate) struct Leaf {
    state: Mutex<LeafState>,
    signal: Condvar,
}

impl Leaf {
    fn lock(&self) -> MutexGuard<'_, LeafState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_timeout<'a>(
        &self,
        guard: MutexGuard<'a, LeafState>,
        bound: Duration,
    ) -> (MutexGuard<'a, LeafState>, WaitTimeoutResult) {
        match self.signal.wait_timeout(guard, bound) {
            Ok(pair) => pair,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Closes admission with `cause` when it is still open (the FIRST
    /// recorded cause wins and stays) and optionally publishes the
    /// loop-end signal. State only: the terminal callback itself is
    /// claimed and fired separately by [`fire_terminal`].
    fn close(&self, cause: TerminalCause, end_loop: bool) {
        let mut st = self.lock();
        let first = *st.cause.get_or_insert(cause);
        if !st.stopped {
            st.stopped = true;
            st.phase = Phase::Closed(first);
        }
        if end_loop {
            st.loop_ended = true;
        }
        drop(st);
        self.signal.notify_all();
    }
}

/// The owner/thread-shared callback storage: an object UNREACHABLE from
/// [`TrayWake`] and holding NO leaf handle, so a stored callback that
/// captures a wake cannot pin the leaf — dropping the owner and the
/// thread (and external wake holders) reclaims every captured object.
/// Declared lock graph: this slot mutex and the leaf's state mutex are
/// each acquired ALONE — never nested, never held across a call — and
/// both boxes move OUT of their slots before any guard drops, so their
/// destructors (and the final `Arc` drop of this object) never run
/// under a lock.
pub(crate) struct Callbacks {
    drain: Mutex<Option<DrainCb>>,
    terminal: Mutex<Option<TerminalCb>>,
}

impl Callbacks {
    /// Takes the drain box out alone under the slot lock (poison
    /// recovery as in the leaf; the box itself is never held across a
    /// guard drop).
    fn take_drain(&self) -> Option<DrainCb> {
        self.drain
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Puts the drain box back alone under the slot lock.
    fn restore_drain(&self, drain: DrainCb) {
        *self.drain.lock().unwrap_or_else(PoisonError::into_inner) = Some(drain);
    }
}

/// Fires the pending terminal callback exactly once: the leaf claim is
/// exclusive (compare-and-set under the leaf lock), and the boxed
/// callback in its slot is the once-guard — exactly one caller can take
/// it. The call runs OUTSIDE every lock with the FIRST recorded cause;
/// its panic is caught and recorded honestly as `Failed`, never a clean
/// teardown. A claimed-but-missing box is structurally unreachable and
/// is recorded as `Failed` rather than silently clean.
fn fire_terminal(leaf: &Leaf, callbacks: &Callbacks) {
    let claimed = {
        let mut st = leaf.lock();
        if st.terminal_state == TerminalState::Pending {
            st.terminal_state = TerminalState::Running;
            Some(st.cause.unwrap_or(TerminalCause::StopRequested))
        } else {
            None
        }
    };
    let Some(cause) = claimed else { return };
    let Some(cb) = callbacks
        .terminal
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        let mut st = leaf.lock();
        st.terminal_state = TerminalState::Failed;
        return;
    };
    let outcome = catch_unwind(AssertUnwindSafe(move || cb(cause)));
    let mut st = leaf.lock();
    st.terminal_state = if outcome.is_ok() {
        TerminalState::Done
    } else {
        TerminalState::Failed
    };
    drop(st);
    leaf.signal.notify_all();
}

/// The clonable wake handle: owns ONLY the predicate/phase/admission
/// leaf — never callbacks, delivery or the owner — so injected
/// callbacks can hold one without a cycle, and it exists before Shell
/// or LockMachine do. Its reads serve holders that must not borrow the
/// mutable owner (WI-928's terminal capability check).
#[derive(Clone)]
pub struct TrayWake {
    leaf: Arc<Leaf>,
}

impl TrayWake {
    /// Sets the coalesced ask bit (one bit, latest wins) and wakes the
    /// loop's wait. Nonblocking and cooperative; a no-op once admission
    /// is closed — asks stay closed after every stop or failure.
    pub fn wake(&self) {
        let mut st = self.leaf.lock();
        if st.stopped {
            return;
        }
        st.ask = true;
        drop(st);
        self.leaf.signal.notify_all();
    }

    /// The phase snapshot through the shared leaf, owned.
    pub fn phase(&self) -> Phase {
        self.leaf.lock().phase
    }

    /// The terminal callback's honest state through the shared leaf.
    pub fn terminal_state(&self) -> TerminalState {
        self.leaf.lock().terminal_state
    }

    /// Whether new asks and start admission are still open.
    pub fn admission_open(&self) -> bool {
        !self.leaf.lock().stopped
    }
}

/// The quit-side stop handle (WI-926): a clonable handle over the SAME
/// authoritative leaf, holding only a WEAK reference to the shared
/// callbacks. The Shell keeps one beside the owner slot, so a quit closes
/// admission and stops the installed seam at once even while the mutable
/// owner is out of the slot for a start or an observation — the lost-stop
/// race the extract-restore rule alone cannot close. The weak edge cannot
/// retain callback storage: a handle that outlives the owner and the
/// thread finds the callbacks gone (their terminal cleanup already ran
/// under the owner's own teardown) and its [`TrayStop::stop_request`]
/// degrades honestly to the leaf closure alone, and a stop handle
/// captured inside a callback cannot pin the callbacks through itself.
/// First cause, the once-only claim and the
/// [`TerminalState::Running`]/`Done`/`Failed` outcomes are the existing
/// [`fire_terminal`]'s, unchanged; there is no new thread, callback
/// storage, terminal algorithm or lifetime owner here.
#[derive(Clone)]
pub struct TrayStop {
    leaf: Arc<Leaf>,
    callbacks: Weak<Callbacks>,
}

impl std::fmt::Debug for TrayStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayStop").finish_non_exhaustive()
    }
}

impl TrayStop {
    /// Closes the leaf with [`TerminalCause::StopRequested`] — new asks
    /// refuse, [`TrayWake::admission_open`] turns false and the
    /// delivery's capability answers terminal `Unknown` immediately —
    /// then fires the still-pending terminal callback outside every
    /// guard, exactly as [`LoopOwner::stop_request`] does, if the shared
    /// callbacks are still alive. Already-closed admission is a no-op:
    /// the first cause stands and the once-guard never re-fires.
    pub fn stop_request(&self) {
        self.leaf.close(TerminalCause::StopRequested, false);
        // Tried with no guard held; the upgraded Arc drops at this
        // function's scope end, outside every lock (GOTCHA-704): callback
        // storage is never retained or destroyed under one.
        if let Some(callbacks) = self.callbacks.upgrade() {
            fire_terminal(&self.leaf, &callbacks);
        }
    }
}

/// The single mutable owner of the tray wake loop. Not `Clone`: exactly
/// one leaf, one reservation, one shared-callbacks object and one
/// retained [`JoinHandle`] belong to it, and `&mut self` statically
/// serializes handle consumption.
pub struct LoopOwner {
    leaf: Arc<Leaf>,
    callbacks: Arc<Callbacks>,
    handle: Option<JoinHandle<()>>,
    joined: Option<ThreadEnd>,
    interval: Duration,
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    spawn_hook:
        Option<Box<dyn FnOnce(Arc<Leaf>, Arc<Callbacks>) -> io::Result<JoinHandle<()>> + Send>>,
}

impl LoopOwner {
    /// Builds the owner over the injected drain and terminal callbacks.
    /// PURE: no thread, no clock read, no native work — the loop exists
    /// only after an explicit [`LoopOwner::start`].
    pub fn new(
        drain: impl FnMut() -> DrainControl + Send + 'static,
        terminal: impl FnOnce(TerminalCause) + Send + 'static,
    ) -> Self {
        Self::build(drain, terminal, BACKSTOP)
    }

    /// Test-only constructor with a shorter POSITIVE interval; the
    /// production 5-second backstop cannot be disabled or lengthened.
    #[cfg(test)]
    pub(crate) fn with_interval(
        drain: impl FnMut() -> DrainControl + Send + 'static,
        terminal: impl FnOnce(TerminalCause) + Send + 'static,
        interval: Duration,
    ) -> Self {
        assert!(
            interval > Duration::ZERO,
            "the test backstop must be positive"
        );
        Self::build(drain, terminal, interval)
    }

    fn build(
        drain: impl FnMut() -> DrainControl + Send + 'static,
        terminal: impl FnOnce(TerminalCause) + Send + 'static,
        interval: Duration,
    ) -> Self {
        Self {
            leaf: Arc::new(Leaf {
                state: Mutex::new(LeafState {
                    reserved: false,
                    spawn_failed: false,
                    stopped: false,
                    cause: None,
                    ask: false,
                    loop_ended: false,
                    next_backstop: None,
                    phase: Phase::Idle,
                    terminal_state: TerminalState::Pending,
                }),
                signal: Condvar::new(),
            }),
            callbacks: Arc::new(Callbacks {
                drain: Mutex::new(Some(Box::new(drain))),
                terminal: Mutex::new(Some(Box::new(terminal))),
            }),
            handle: None,
            joined: None,
            interval,
            #[cfg(test)]
            spawn_hook: None,
        }
    }

    /// Test-only spawn injection through the SAME production start
    /// handling — a failing hook exercises the real failure path; there
    /// is no parallel fake scheduler.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub(crate) fn set_spawn_hook(
        &mut self,
        hook: Box<dyn FnOnce(Arc<Leaf>, Arc<Callbacks>) -> io::Result<JoinHandle<()>> + Send>,
    ) {
        self.spawn_hook = Some(hook);
    }

    /// Test-only sibling helper (WI-928 delivery fixtures): installs an
    /// always-failing spawn hook into the EXISTING production start
    /// handling, with a signature naming no private type. cfg(test)
    /// support only; no production lifecycle change.
    #[cfg(test)]
    pub(crate) fn fail_spawn_for_test(&mut self) {
        self.spawn_hook = Some(Box::new(|_leaf, _callbacks| {
            Err(io::Error::other("spawn refused by the fixture"))
        }));
    }

    /// Clones a leaf-only wake handle, available before Shell or
    /// LockMachine exist.
    pub fn wake_handle(&self) -> TrayWake {
        TrayWake {
            leaf: Arc::clone(&self.leaf),
        }
    }

    /// Clones the quit-side stop handle (WI-926): the same authoritative
    /// leaf with only a weak edge to the shared callbacks — see
    /// [`TrayStop`]. Pure; available from construction on, so the Shell
    /// can hold it independently of its owner slot.
    pub fn stop_handle(&self) -> TrayStop {
        TrayStop {
            leaf: Arc::clone(&self.leaf),
            callbacks: Arc::downgrade(&self.callbacks),
        }
    }

    /// The phase snapshot through the shared leaf.
    pub fn phase(&self) -> Phase {
        self.leaf.lock().phase
    }

    /// The terminal callback's honest state through the shared leaf.
    pub fn terminal_state(&self) -> TerminalState {
        self.leaf.lock().terminal_state
    }

    /// Reserves the start once under the leaf mutex, anchors the fixed
    /// backstop there, and spawns the one thread OUTSIDE the guard. A
    /// concurrent stop may cancel the work even if the already-reserved
    /// spawn later succeeds — the handle is still retained and the
    /// thread observes the closure at its first boundary.
    pub fn start(&mut self) -> Result<(), StartError> {
        {
            let mut st = self.leaf.lock();
            if st.stopped {
                // Stopped before any reservation: refuse any later
                // start. The pending terminal callback (pre-start stop)
                // still fires, outside the guard.
                drop(st);
                self.leaf.close(TerminalCause::StopRequested, false);
                fire_terminal(&self.leaf, &self.callbacks);
                return Err(StartError::AdmissionClosed);
            }
            if st.reserved {
                return Err(StartError::AlreadyStarted);
            }
            st.reserved = true;
            st.phase = Phase::Starting;
            st.next_backstop = Some(Instant::now() + self.interval);
        }
        let spawned = self.spawn_thread();
        match spawned {
            Ok(handle) => {
                // Retained even when a racing stop already closed
                // admission: the thread owns its shared leaf and exits
                // through the normal loop end.
                self.handle = Some(handle);
                Ok(())
            }
            Err(_) => {
                {
                    let mut st = self.leaf.lock();
                    st.spawn_failed = true;
                    drop(st);
                }
                self.leaf.close(TerminalCause::SpawnFailed, false);
                fire_terminal(&self.leaf, &self.callbacks);
                Err(StartError::SpawnFailed)
            }
        }
    }

    fn spawn_thread(&mut self) -> io::Result<JoinHandle<()>> {
        #[cfg(test)]
        {
            if let Some(hook) = self.spawn_hook.take() {
                return hook(Arc::clone(&self.leaf), Arc::clone(&self.callbacks));
            }
        }
        spawn_loop(
            Arc::clone(&self.leaf),
            Arc::clone(&self.callbacks),
            self.interval,
        )
    }

    /// Nonblocking, cooperative stop: closes admission (first cause
    /// wins) and fires the still-pending terminal callback outside
    /// guards — including the pre-start stop. The loop thread, if any,
    /// wakes and ends at its next boundary; an already-admitted drain
    /// may still finish late, and that is at most one.
    pub fn stop_request(&self) {
        self.leaf.close(TerminalCause::StopRequested, false);
        fire_terminal(&self.leaf, &self.callbacks);
    }

    /// Bounded completion observation with a condvar wait — NEVER a
    /// join and NEVER a handle take, so this call is bounded by
    /// `budget` alone no matter what any destructor does. No-thread
    /// states answer immediately; a visible loop end with a still-
    /// running closure answers [`Completion::ThreadPending`] for a
    /// later retry; a visible loop end plus a finished closure answers
    /// [`Completion::ClosureFinished`] with the handle RETAINED — the
    /// thread's TLS-destructor phase and its actual termination remain
    /// unobserved. After a deliberate [`LoopOwner::join_blocking`],
    /// repeated observation returns the recorded
    /// [`Completion::Joined`]. The result never claims native teardown.
    pub fn observe_within(&mut self, budget: Duration) -> Completion {
        if let Some(end) = self.joined {
            return Completion::Joined(end);
        }
        if self.handle.is_none() {
            let st = self.leaf.lock();
            return Completion::NoThread(if st.spawn_failed {
                NoThread::SpawnFailed
            } else {
                NoThread::NeverStarted
            });
        }
        let deadline = Instant::now() + budget;
        let mut st = self.leaf.lock();
        while !st.loop_ended {
            let now = Instant::now();
            if now >= deadline {
                drop(st);
                return Completion::TimedOut;
            }
            let (woken, _) = self.leaf.wait_timeout(st, deadline - now);
            st = woken;
        }
        drop(st);
        if !self.handle.as_ref().is_some_and(JoinHandle::is_finished) {
            return Completion::ThreadPending;
        }
        // Only the closure's end is proven here; the destructor phase is
        // NOT awaited and the handle stays retained for the explicit,
        // caller-elected blocking join.
        Completion::ClosureFinished
    }

    /// The deliberate opt-in blocking completion: takes and joins the
    /// retained handle outside every guard, waits through the thread's
    /// TLS-destructor phase, records the actual result and returns it on
    /// repeat calls; `None` only when no handle was ever retained (no
    /// fabricated completion). This method is DELIBERATELY UNBOUNDED —
    /// `is_finished()` does not bound it, because the TLS destructors of
    /// any code that ran on the loop thread may still stall it
    /// indefinitely after the closure's end, and calling it before the
    /// closure's end blocks from the call itself. Production
    /// quit/UI/lock-machine paths must use bounded
    /// [`LoopOwner::observe_within`] instead and must never call this on
    /// a main thread or under any owner/machine/config guard.
    pub fn join_blocking(&mut self) -> Option<ThreadEnd> {
        if let Some(end) = self.joined {
            return Some(end);
        }
        let handle = self.handle.take()?;
        let end = match handle.join() {
            Ok(()) => ThreadEnd::Clean,
            Err(_) => ThreadEnd::Panicked,
        };
        self.joined = Some(end);
        Some(end)
    }
}

impl Drop for LoopOwner {
    fn drop(&mut self) {
        // Requests terminal closure and fires the pending terminal
        // callback outside guards; NEVER joins. A retained unfinished
        // handle detaches here — the thread finishes on its own and a
        // blocked external callback may outlive this drop, honestly
        // unverified. Every guard is released before the fields drop,
        // so the shared callbacks and any final leaf `Arc` are
        // reclaimed with no lock held.
        self.leaf.close(TerminalCause::OwnerDropped, false);
        fire_terminal(&self.leaf, &self.callbacks);
    }
}

/// The production spawn: one named OS thread owning the shared leaf AND
/// the shared callbacks — never the owner or its handle.
fn spawn_loop(
    leaf: Arc<Leaf>,
    callbacks: Arc<Callbacks>,
    interval: Duration,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name(THREAD_NAME.into())
        .spawn(move || run_loop(leaf, callbacks, interval))
}

/// The whole loop body, run once on the spawned thread. The entire loop
/// — waits, boundaries and drains — sits inside one `catch_unwind`, so
/// ANY unwinding closes admission terminally instead of leaving it
/// admissible.
fn run_loop(leaf: Arc<Leaf>, callbacks: Arc<Callbacks>, interval: Duration) {
    let result = catch_unwind(AssertUnwindSafe(|| -> TerminalCause {
        loop {
            let mut st = leaf.lock();
            if st.phase == Phase::Starting {
                st.phase = Phase::Running;
            }
            if st.stopped {
                break st.cause.unwrap_or(TerminalCause::StopRequested);
            }
            let due = st.next_backstop.is_some_and(|next| Instant::now() >= next);
            if !st.ask && !due {
                // Bounded wait: the predicate is stop | ask | deadline,
                // with the remaining timeout. An ask never moves the
                // deadline.
                while !st.stopped
                    && !st.ask
                    && !st.next_backstop.is_some_and(|next| Instant::now() >= next)
                {
                    let Some(next) = st.next_backstop else { break };
                    let now = Instant::now();
                    if now >= next {
                        break;
                    }
                    let (woken, _) = leaf.wait_timeout(st, next - now);
                    st = woken;
                }
                if st.stopped {
                    break st.cause.unwrap_or(TerminalCause::StopRequested);
                }
            }
            let ask = st.ask;
            st.ask = false;
            let due = st.next_backstop.is_some_and(|next| Instant::now() >= next);
            if due {
                // Advance the fixed backstop by its own interval; no ask
                // postpones it.
                st.next_backstop = Some(Instant::now() + interval);
            }
            if !ask && !due {
                // A spurious wake re-slices the wait; no busy-spin.
                continue;
            }
            // Admit exactly one drain: the box moves out alone under the
            // callbacks slot lock, and the call runs outside every
            // guard — it may be slow, re-enter `wake`, or panic.
            st.phase = Phase::Draining;
            drop(st);
            let mut drain = callbacks
                .take_drain()
                .expect("the drain is stored at build and restored after each call");
            let control = drain();
            // Restore before reacting, under the slot lock alone.
            callbacks.restore_drain(drain);
            let mut st = leaf.lock();
            if !st.stopped {
                st.phase = Phase::Running;
            }
            if control == DrainControl::Stop {
                break TerminalCause::DrainStop;
            }
        }
    }));
    let cause = match result {
        Ok(cause) => cause,
        Err(_) => TerminalCause::LoopPanic,
    };
    // The loop's own end: admission closes with the first cause, the
    // loop-end signal becomes observable, and the terminal callback —
    // when nobody claimed it first — fires outside every lock.
    leaf.close(cause, true);
    fire_terminal(&leaf, &callbacks);
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
