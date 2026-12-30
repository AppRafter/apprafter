// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The controller's shared core (WI-915, ADR 0073): everything both the
//! Shell-facing paths and the serialized worker touch — the portable
//! [`policy`] as the only generation/permit/sequence truth, the
//! latest-wins presentation slot, the watch slot, the immediate stop and
//! activation truths, the coalesced one-bit [`Mailbox`] (one pending
//! update ask, one pending check ask, at most ONE pending close request
//! with an ABSOLUTE deadline stamped at creation), the close answer
//! slot, and the worker's own sink-free terminal cell. Lock discipline
//! is the supervisor-corrected one: every method takes ONE lock at a
//! time, never a nested helper, never a callback, waker or native
//! operation under a held lock — Shell calls and the real loss
//! callbacks are therefore always immediate, and external/reentrant
//! code (a waker's `wake`, the reveal hook) runs with every lock
//! dropped. The Shell-facing controller lives in [`super::linux`]; the
//! worker driver in [`super::linux_worker`]; the accepted-siblings
//! bridge in [`super::linux_native`].

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use apprafter_desktop_ipc::TrayCapability;
use std::task::Waker;

use crate::tray::contract::{ActionSink, LossSink, Presentation};
use crate::tray::policy::{
    Ownership, Permit, Policy, PreflightFact, ProofFact, ProofReply, Spawn, SpawnPermit, Ticket,
};
pub(crate) use crate::tray::policy_seam::CloseCheck;

pub(crate) use crate::tray::linux_native::Observer;

/// How long the idle worker waits between control sweeps: the defined
/// bounded latency for idle-time observation and clock work.
pub(crate) const TICK: Duration = Duration::from_millis(500);
/// The liveness slice every native await is raced in: silent observer
/// death (or our own stop) is observed DURING busy IO within this bound.
pub(crate) const LIVENESS_SLICE: Duration = Duration::from_millis(500);
/// The whole-connect bound for the one owned session-bus connection.
pub(crate) const CONNECT_BUDGET: Duration = Duration::from_secs(5);
/// The whole close-check bound: a hide must never wait past this.
pub(crate) const CHECK_CAP: Duration = Duration::from_secs(2);
/// The monitor stop bound, honored on the worker thread only.
pub(crate) const MONITOR_STOP_BOUND: Duration = Duration::from_secs(2);
/// The pre-spawn retry cadence's base: doubling from here, capped.
pub(crate) const RETRY_BASE: Duration = Duration::from_secs(1);
/// The pre-spawn retry cadence's cap: the re-arm series stays bounded.
pub(crate) const RETRY_CAP: Duration = Duration::from_secs(30);

/// Fixed honest words: this process's own item proved on a DIFFERENT
/// item identity than the first proved one — fail closed, never proved.
pub(crate) const WORDS_ITEM_MOVED: &str = "the tray item moved to another registration identity";
/// Fixed honest words: the bounded close check did not finish in time.
pub(crate) const WORDS_CHECK_TIMEOUT: &str = "the tray check did not finish in its time";
/// Fixed honest words: the caller cancelled or dropped this close check.
pub(crate) const WORDS_CANCELLED: &str = "the tray check was cancelled by the caller";
/// Fixed honest words: a newer close check replaced this one.
pub(crate) const WORDS_SUPERSEDED: &str = "a newer tray check replaced this one";
/// Fixed honest words: the controller worker is not running.
pub(crate) const WORDS_WORKER_GONE: &str = "the tray controller is not running in this session";

/// Coalesced one-bit wakeups: setting an already-set bit costs nothing,
/// so stale asks cannot pile up native IO. The worker drains each bit
/// into at most one serialized operation per sweep.
pub(crate) const WAKE_UPDATE: u8 = 1;
pub(crate) const WAKE_CHECK: u8 = 2;
pub(crate) const WAKE_CLOSE: u8 = 4;
pub(crate) const WAKE_STOP: u8 = 8;

/// The fixed honest words a refused close check names: the policy's own
/// gate, never an invented observation.
pub(crate) fn refused_fact(policy: &Policy) -> ProofFact {
    let reason = match (policy.ownership(), policy.spawn()) {
        (Ownership::SecondInstance, _) => "another instance owns the tray",
        (Ownership::PrimaryPending, _) => "sole ownership of the tray is not confirmed yet",
        (Ownership::Primary, Spawn::NotAttempted) => "the tray has not started in this session",
        // The only remaining ineligible shape: Primary, attempt spent,
        // stopped — the words the stop itself publishes.
        (Ownership::Primary, Spawn::AttemptSpent) => "the tray was stopped",
    };
    ProofFact::Unknown { reason }
}

/// The controller's shared pure core. Lock discipline: every method
/// takes ONE lock at a time, never a nested helper, never a callback or
/// waker under a held lock — the reveal drain and the waker wake happen
/// strictly after the locks they needed have dropped.
pub(crate) struct Core {
    policy: Mutex<Policy>,
    latest: Mutex<Option<Presentation>>,
    observer: Mutex<Option<Arc<dyn Observer>>>,
    halted: AtomicBool,
    ever_active: AtomicBool,
    sink: ActionSink,
    reveal: Option<LossSink>,
    /// The construction-time external-loss hook (WI-948 B1), distinct
    /// from the recovery-reveal sink: the one callee the native loss
    /// and terminal producers drive into the close admission leaf.
    /// `None` keeps today's behavior exactly.
    external_loss: Option<LossSink>,
    /// The worker-terminal producer's once latch (WI-948 B3): the FIRST
    /// terminal fact (worker exit or a post-publication failed start)
    /// marks it before any reentrant callback; repeated getters observe
    /// the recorded state and mint no new loss.
    terminal_notified: AtomicBool,
    /// The stop producer's once latch (WI-948 B3), marked by
    /// [`super::linux::LinuxController::stop_request`] before its
    /// callback, exactly once per core.
    stop_notified: AtomicBool,
}

impl Core {
    /// Assembles the core over explicit inputs; nothing happens yet.
    #[allow(dead_code)]
    pub(crate) fn new(
        ownership: Ownership,
        initial: Option<Presentation>,
        sink: ActionSink,
        reveal: Option<LossSink>,
    ) -> Self {
        Self::new_with_external_loss(ownership, initial, sink, reveal, None)
    }

    /// The same assembly with the construction-time external-loss hook
    /// (WI-948 B1): installed BEFORE publication/start, never rebound
    /// afterwards. Nothing happens yet.
    pub(crate) fn new_with_external_loss(
        ownership: Ownership,
        initial: Option<Presentation>,
        sink: ActionSink,
        reveal: Option<LossSink>,
        external_loss: Option<LossSink>,
    ) -> Self {
        let mut policy = Policy::new();
        policy.set_ownership(ownership);
        Self {
            policy: Mutex::new(policy),
            latest: Mutex::new(initial),
            observer: Mutex::new(None),
            halted: AtomicBool::new(false),
            ever_active: AtomicBool::new(false),
            sink,
            reveal,
            external_loss,
            terminal_notified: AtomicBool::new(false),
            stop_notified: AtomicBool::new(false),
        }
    }

    /// The immediate stop truth: honored at every worker operation
    /// boundary and inside every busy-IO liveness slice.
    pub(crate) fn halt(&self) {
        self.halted.store(true, Ordering::Release);
    }

    pub(crate) fn halted(&self) -> bool {
        self.halted.load(Ordering::Acquire)
    }

    /// The activation truth: the first retained connection stood, so a
    /// later non-Primary ownership is a revocation with cleanup, while a
    /// never-activated controller simply keeps waiting under its gate.
    pub(crate) fn mark_active(&self) {
        self.ever_active.store(true, Ordering::Release);
    }

    pub(crate) fn is_active(&self) -> bool {
        self.ever_active.load(Ordering::Acquire)
    }

    pub(crate) fn ownership(&self) -> Ownership {
        self.policy.lock().unwrap().ownership()
    }

    pub(crate) fn spawn_state(&self) -> Spawn {
        self.policy.lock().unwrap().spawn()
    }

    /// A relevant loss: invalidate the era now. The reveal drain is the
    /// CALLER's next step, after this lock has dropped.
    pub(crate) fn invalidate(&self) {
        self.policy.lock().unwrap().loss();
    }

    pub(crate) fn request_refresh(&self) {
        self.policy.lock().unwrap().refresh_requested();
    }

    pub(crate) fn has_refresh_pending(&self) -> bool {
        self.policy.lock().unwrap().has_refresh_pending()
    }

    pub(crate) fn take_refresh_ticket(&self) -> Option<Ticket> {
        self.policy.lock().unwrap().take_refresh()
    }

    /// The one ticket a fresh requested close check earns, or the fixed
    /// honest words the policy's own gate answers with.
    pub(crate) fn mint_close(&self) -> Result<Ticket, ProofFact> {
        let mut policy = self.policy.lock().unwrap();
        policy
            .close_check_requested()
            .ok_or_else(|| refused_fact(&policy))
    }

    /// Folds a proof answer through the policy: the only ticket/era/
    /// permit truth there is.
    pub(crate) fn apply_proof(&self, ticket: Ticket, fact: ProofFact) -> ProofReply {
        self.policy.lock().unwrap().proof(ticket, fact)
    }

    /// The policy's spawn decision over a preflight fact.
    pub(crate) fn admit(&self, fact: &PreflightFact) -> SpawnPermit {
        self.policy.lock().unwrap().admit_spawn(fact)
    }

    pub(crate) fn capability(&self) -> TrayCapability {
        self.policy.lock().unwrap().capability().clone()
    }

    /// The terminal stop: invalidates the era and publishes its words.
    pub(crate) fn stop(&self) {
        self.policy.lock().unwrap().stop_requested();
    }

    /// The one external-loss delivery (WI-948 B1/B3): runs the
    /// construction-time hook with every guard already dropped — the
    /// caller's duty, enforced at every producer site — and catches a
    /// panicking hook so the caller's required native cleanup still
    /// runs. Without a bound hook this is a no-op.
    pub(crate) fn notify_external_loss(&self) {
        if let Some(hook) = self.external_loss.as_ref() {
            let hook = Arc::clone(hook);
            let _ = panic::catch_unwind(AssertUnwindSafe(move || hook()));
        }
    }

    /// The worker-terminal producer's latched notification (WI-948 B3):
    /// the FIRST terminal fact for this core marks the latch, then
    /// invalidates native availability and delivers the external loss
    /// once — mark before invoke, the policy lock released before the
    /// hook runs, hook panic caught. `false` means the latch already
    /// held: the getter or producer observed the already-recorded
    /// terminal state and minted nothing. Owned by the actual terminal
    /// producers — the worker's exit in [`super::linux_worker::serve`],
    /// and a post-publication failed start.
    pub(crate) fn notify_terminal_loss(&self) -> bool {
        if self.terminal_notified.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.invalidate();
        self.notify_external_loss();
        true
    }

    /// The stop producer's latched notification (WI-948 B3): the FIRST
    /// stop request marks the latch and delivers the external loss once
    /// — mark before invoke, guard-free, hook panic caught. The stop's
    /// own availability invalidation already happened in
    /// [`Policy::stop_requested`]; the latch only deduplicates the
    /// repeated requests and getters.
    pub(crate) fn notify_stop_loss(&self) -> bool {
        if self.stop_notified.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.notify_external_loss();
        true
    }

    pub(crate) fn refused_fact(&self) -> ProofFact {
        refused_fact(&self.policy.lock().unwrap())
    }

    /// Deposits the owned latest presentation — many hands, one face.
    pub(crate) fn deposit(&self, presentation: Presentation) {
        *self.latest.lock().unwrap() = Some(presentation);
    }

    /// Takes the latest presentation for the one update or the spawn.
    pub(crate) fn take_latest(&self) -> Option<Presentation> {
        self.latest.lock().unwrap().take()
    }

    /// Whether the slot is empty (a no-presentation startup spends
    /// nothing: readiness is confirmed before the attempt permit).
    pub(crate) fn latest_is_none(&self) -> bool {
        self.latest.lock().unwrap().is_none()
    }

    /// Whether an installed watch still observes. The Arc is cloned
    /// under the slot guard and the liveness ask runs guard-free — a
    /// foreign or reentrant liveness never runs under a shared lock.
    pub(crate) fn observer_live(&self) -> bool {
        let snapshot = self.observer.lock().unwrap().as_ref().map(Arc::clone);
        snapshot.is_some_and(|observer| observer.observation_live())
    }

    /// Whether a watch is installed but no longer observes: the silent
    /// observation loss no event may have announced. The liveness ask
    /// runs guard-free, exactly like [`Core::observer_live`].
    pub(crate) fn observer_installed_and_dead(&self) -> bool {
        let snapshot = self.observer.lock().unwrap().as_ref().map(Arc::clone);
        snapshot.is_some_and(|observer| !observer.observation_live())
    }

    /// Swaps the installed watch (install before trust; `None` drops).
    /// The replaced watch's Arc is released AFTER the slot guard — an
    /// Arc destruction never runs under a shared lock — and the swap
    /// semantics are unchanged: the new value is installed under the
    /// guard, nothing is stopped here.
    pub(crate) fn set_observer(&self, observer: Option<Arc<dyn Observer>>) {
        let replaced = {
            let mut slot = self.observer.lock().unwrap();
            std::mem::replace(&mut *slot, observer)
        };
        drop(replaced);
    }

    /// Removes a silently dead watch BY IDENTITY, without ever erasing
    /// a concurrent live replacement: the current Arc is sampled under
    /// the slot guard, the guard drops, the liveness ask runs on the
    /// snapshot guard-free, and a dead snapshot is taken only if it is
    /// STILL the installed one. Missing, live, or replaced in the
    /// meantime — `None`, and nothing is erased. The caller owns the
    /// removed Arc: drop or stop it only after every guard is released
    /// (the `stop_observer` take-then-stop-outside-the-guard rule).
    pub(crate) fn take_dead_observer(&self) -> Option<Arc<dyn Observer>> {
        let snapshot = self.observer.lock().unwrap().clone();
        let dead = snapshot
            .as_ref()
            .is_some_and(|observer| !observer.observation_live());
        if !dead {
            return None;
        }
        let mut slot = self.observer.lock().unwrap();
        let sampled = match (slot.as_ref(), snapshot.as_ref()) {
            (Some(current), Some(snapshot)) => Arc::ptr_eq(current, snapshot),
            _ => false,
        };
        if sampled {
            slot.take()
        } else {
            None
        }
    }

    /// Ends the installed watch bounded. The slot is released FIRST —
    /// the bounded stop never runs under a shared lock (the guard of a
    /// statement-`take` is dropped before `stop` is entered).
    pub(crate) fn stop_observer(&self, bound: Duration) {
        let observer = self.observer.lock().unwrap().take();
        if let Some(observer) = observer {
            observer.stop(bound);
        }
    }

    /// Delivers a pending reveal demand to the hook, send-and-return.
    /// The policy lock drops before the hook runs.
    pub(crate) fn drain_reveal(&self) {
        let demanded = { self.policy.lock().unwrap().take_reveal() };
        if demanded {
            if let Some(reveal) = self.reveal.as_ref() {
                reveal();
            }
        }
    }

    /// The busy-IO liveness guard, run inside every native await's
    /// slice: a watch that silently died is taken BY IDENTITY at
    /// observation, the era invalidated, the external close admission
    /// notified guard-free, the recheck armed, and the reveal demand
    /// delivered — all with one lock at a time, and the removed watch
    /// destroyed before the hook and only after every guard is
    /// released, so the serialized operation can keep running while the
    /// world is already told the truth. Only the actual take reports
    /// the death. The close admission is invalidated synchronously
    /// BEFORE the recovery refresh is armed.
    pub(crate) fn guard_tick(&self) {
        if let Some(dead) = self.take_dead_observer() {
            self.invalidate();
            drop(dead);
            self.notify_external_loss();
            self.request_refresh();
        }
        self.drain_reveal();
    }

    /// Immediate permit validation for the hide: the policy's own gate
    /// AND the watch's liveness. A silently dead watch is taken BY
    /// IDENTITY first — before the policy lock, the liveness ask
    /// guard-free — and a successful take invalidates the era, notifies
    /// the external close admission guard-free and arms the refresh
    /// (admission before recovery) even when the supplied permit is
    /// already stale, while this validation answers false; the removed
    /// watch is destroyed before the hook and after every lock is
    /// released. With nothing taken, the original fail-closed behavior
    /// stands: the policy gate refuses a stale permit, a live watch
    /// admits, and a missing or dying watch refuses with the loss.
    /// Never a nested lock, never a helper under a held lock.
    /// Non-blocking.
    pub(crate) fn admits(&self, permit: &Permit) -> bool {
        let dead = self.take_dead_observer();
        let live = self.observer_live();
        let refused = {
            let mut policy = self.policy.lock().unwrap();
            if dead.is_some() {
                // The dead slot moved the era (below); this validation
                // answers false whatever the permit's own era says.
                true
            } else if !policy.admits(permit) {
                true
            } else if live {
                false
            } else {
                policy.loss();
                true
            }
        };
        let had_dead = dead.is_some();
        if had_dead {
            self.invalidate();
        }
        drop(dead);
        if had_dead {
            self.notify_external_loss();
            self.request_refresh();
        }
        !refused
    }

    /// The tray menu's send-and-return sink, passed through to the face.
    pub(crate) fn sink(&self) -> ActionSink {
        Arc::clone(&self.sink)
    }

    /// The policy lock, for the few composed sequences that must not
    /// wrap a helper call inside it (callers drop it before any other
    /// lock, callback or native step).
    pub(crate) fn policy_lock(&self) -> std::sync::MutexGuard<'_, Policy> {
        self.policy.lock().unwrap()
    }
}

/// One pending close request: the policy's ticket, the ABSOLUTE deadline
/// stamped when the public request was created (queue wait, setup and
/// the proof all share its remaining budget — never a fresh duration
/// measured from the worker's turn), and the answer slot the future
/// polls. At most ONE is pending — a newer request explicitly supersedes
/// the older, whose future resolves at once with the refusal words.
pub(crate) struct CloseRequest {
    pub(crate) ticket: Ticket,
    pub(crate) deadline: Instant,
    pub(crate) slot: Arc<CloseSlot>,
}

/// The coalesced one-bit mailbox: wakeups collapse into flags over owned
/// latest-state slots, so stale asks cannot accumulate native IO and no
/// unbounded event backlog exists.
pub(crate) struct Mailbox {
    flags: AtomicU8,
    tick_lock: Mutex<()>,
    tick_wake: Condvar,
    close: Mutex<Option<CloseRequest>>,
}

impl Mailbox {
    pub(crate) fn new() -> Self {
        Self {
            flags: AtomicU8::new(0),
            tick_lock: Mutex::new(()),
            tick_wake: Condvar::new(),
            close: Mutex::new(None),
        }
    }

    /// Sets the coalesced bits and wakes the worker. Never blocks.
    pub(crate) fn wake(&self, bits: u8) {
        self.flags.fetch_or(bits, Ordering::Release);
        self.tick_wake.notify_all();
    }

    /// The worker's wait: a coalesced wakeup or the tick bound.
    pub(crate) fn wait(&self, bound: Duration) {
        if self.flags.load(Ordering::Acquire) != 0 {
            return;
        }
        let lock = self.tick_lock.lock().unwrap();
        if self.flags.load(Ordering::Acquire) == 0 {
            let _ = self.tick_wake.wait_timeout(lock, bound);
        }
    }

    /// Reads and clears the pending bits: one sweep, one drain.
    pub(crate) fn take_flags(&self) -> u8 {
        self.flags.swap(0, Ordering::AcqRel)
    }

    /// Offers the new close request; answers with the one it superseded.
    pub(crate) fn offer_close(&self, request: CloseRequest) -> Option<CloseRequest> {
        self.close.lock().unwrap().replace(request)
    }

    /// The worker takes the one pending close request.
    pub(crate) fn take_close(&self) -> Option<CloseRequest> {
        self.close.lock().unwrap().take()
    }
}

/// The one close answer's slot: the worker posts once; the future polls
/// nonblocking and registers its waker; cancellation (a dropped or
/// timed-out future) marks the slot, and a cancelled slot can never
/// promote capability — the worker folds its honest refusal instead.
pub(crate) struct CloseSlot {
    answer: Mutex<Option<CloseCheck>>,
    waker: Mutex<Option<Waker>>,
    cancelled: AtomicBool,
}

impl CloseSlot {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(None),
            waker: Mutex::new(None),
            cancelled: AtomicBool::new(false),
        })
    }

    /// Posts the answer and wakes the waiting future, if any. The waker
    /// is extracted and its guard dropped BEFORE `wake` runs — a waker
    /// is external, reentrant code, and the slot's locks must be free
    /// when it fires.
    pub(crate) fn post(&self, check: CloseCheck) {
        *self.answer.lock().unwrap() = Some(check);
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Marks the slot cancelled: a timed-out or dropped future's late
    /// result is folded as an honest refusal, never as `Proved`.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Takes the answer, for the polling future and the fixtures.
    pub(crate) fn take_answer(&self) -> Option<CloseCheck> {
        self.answer.lock().unwrap().take()
    }

    /// Registers the polling future's waker.
    pub(crate) fn set_waker(&self, waker: Waker) {
        *self.waker.lock().unwrap() = Some(waker);
    }

    /// Fixture hook: installs a waker directly (the reentrant-waker
    /// regression drives `post` through it).
    #[cfg(test)]
    pub(crate) fn set_waker_for_tests(&self, waker: Waker) {
        self.set_waker(waker);
    }

    /// Fixture hooks: prove the slot's locks are FREE while `wake` runs.
    #[cfg(test)]
    pub(crate) fn answer_try_lock_for_tests(&self) -> Option<CloseCheck> {
        let mut answer = self.answer.try_lock().ok()?;
        answer.take()
    }

    #[cfg(test)]
    pub(crate) fn waker_try_lock_for_tests(&self) -> bool {
        self.waker.try_lock().is_ok()
    }
}

/// The worker's sink-free terminal outcome, recorded by the worker as it
/// left (panic caught) and read non-blocking by the Shell paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerTerminal {
    /// The owner's intentional stop took effect.
    Stopped,
    /// Ownership was revoked after activation; the existing service was
    /// cleaned up bounded and nothing respawns.
    Revoked,
    /// The worker exited unexpectedly (most plausibly a panic). The
    /// terminal path itself invalidates the cached capability, settles
    /// pending close asks and demands the reveal — before any Shell
    /// query and before the slow cleanup.
    UnexpectedExit,
}

/// The worker's observed state, as the Shell paths ask it. A claimed
/// start is never read back as never-started, and a finished thread
/// without a recorded terminal is the honest unexpected exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerState {
    /// `start` has not been called: nothing native can be running.
    NotStarted,
    /// `start` claimed the one shot but the thread is not stored yet.
    Starting,
    /// `start` was claimed and its spawn FAILED (the one shot is spent).
    FailedStart,
    /// The worker thread is alive and has not recorded a terminal.
    Running,
    /// The worker left with the recorded terminal outcome.
    Ended(WorkerTerminal),
}

/// The worker's cell: the one-start guard, the retained thread handle,
/// the spawn-failure flag and the terminal slot. Separate from the
/// monitor's terminal state — this is the CONTROLLER worker's own
/// handoff.
#[derive(Default)]
pub(crate) struct WorkerCell {
    started: AtomicBool,
    failed_start: AtomicBool,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
    terminal: Mutex<Option<WorkerTerminal>>,
}

impl WorkerCell {
    /// Claims the one start: `false` means already started (or claimed).
    pub(crate) fn claim_start(&self) -> bool {
        self.started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) fn set_thread(&self, thread: thread::JoinHandle<()>) {
        *self.thread.lock().unwrap() = Some(thread);
    }

    /// Records a failed spawn: the one shot is spent, the state is honest.
    pub(crate) fn record_failed_start(&self) {
        self.failed_start.store(true, Ordering::Release);
    }

    /// The worker records its own terminal as its last living act.
    pub(crate) fn record_terminal(&self, terminal: WorkerTerminal) {
        *self.terminal.lock().unwrap() = Some(terminal);
    }

    /// The observed state. A claimed start is never read back as
    /// never-started, and a FINISHED thread without a recorded terminal
    /// is the honest unexpected exit (the record is written before the
    /// thread can end, so only a lost race with a panicked worker can
    /// land here — and the safe reading is the true one).
    pub(crate) fn state(&self) -> WorkerState {
        if let Some(terminal) = *self.terminal.lock().unwrap() {
            return WorkerState::Ended(terminal);
        }
        if !self.started.load(Ordering::Acquire) {
            return WorkerState::NotStarted;
        }
        let thread = self.thread.lock().unwrap();
        match thread.as_ref() {
            None if self.failed_start.load(Ordering::Acquire) => WorkerState::FailedStart,
            None => WorkerState::Starting,
            Some(thread) if thread.is_finished() => {
                WorkerState::Ended(WorkerTerminal::UnexpectedExit)
            }
            Some(_) => WorkerState::Running,
        }
    }
}

/// What the Shell-facing paths and the worker share.
pub(crate) struct Shared {
    pub(crate) core: Arc<Core>,
    pub(crate) mailbox: Arc<Mailbox>,
    pub(crate) worker: WorkerCell,
}
