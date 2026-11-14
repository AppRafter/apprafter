// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's hidden-window recovery (WI-920 M2 R4/R5, installed by
//! WI-949): one pure leaf, one serialized actor and the portable window
//! contract the effect drives — no tauri, no bus, no clock of its own.
//!
//! The leaf holds the whole truth: the retained demand bit, the episode
//! (its identity, its non-resetting start, its physical attempt count and
//! the next attempt's due instant), the ONE physically owning job
//! reservation and the terminal fact. Pending identity is complete:
//! every queued job carries its episode and job numbers, every completion
//! is checked against the current reservation, and a late result changes
//! nothing — it never frees the newer job's slot, never erases a newer
//! demand and never shows or hides after the terminal fact. Demands that
//! arrive while a job occupies the reservation persist: coalescing is one
//! bit, never a dropped loss. A successful result is consumed only
//! together with an empty demand bit.
//!
//! The actor is serialized: one started-once thread, woken by a condition
//! and driven by monotonic instants the caller injects. Timing is R4's:
//! attempt 1 immediately, retries after 250 ms then 750 ms from the
//! previous attempt's end, at most three physical attempts per episode,
//! each automated observation bounded at 2 s, and a 10 s absolute episode
//! cap that repeated demands never push later. Reaching the cap requests
//! quit — a QuitRequested fact the injected callback carries to the app's
//! existing flow — instead of pretending a cancelled slot freed capacity.
//! A stuck job keeps its reservation until real completion or disposal:
//! an observation timeout schedules the next attempt but never replaces
//! the occupying job. A dispatch refusal queues nothing, consumes no
//! physical attempt and retains the demand; after
//! [`MAX_DISPATCH_FAILURES`] consecutive refusals recovery goes
//! truthfully terminal rather than retrying invisibly forever.
//!
//! The effect itself is a bounded main-thread attempt
//! ([`run_attempt`]): the unminimize ask runs separately and is recorded
//! even when the reveal then refuses (R5), the reveal's `Ok` is the
//! truthful publication fact, the visibility query counts a failure as
//! hidden, and the minimized query is asked only where it is trusted —
//! visible-with-unsupported-query carries explicit minimization
//! uncertainty and is never certified focused. No wait lives here: the
//! callbacks return promptly, and the actor does all the waiting.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Attempt delays from the previous attempt's end (R4): attempt 1
/// immediately, then 250 ms, then 750 ms — the delays plus three 2 s
/// observation budgets total 7 s.
pub const ATTEMPT_DELAYS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(250),
    Duration::from_millis(750),
];

/// Each automated observation budget (R4): how long the actor waits for a
/// dispatched job's completion before scheduling the next attempt. An
/// observation bound never cancels the job itself — a delayed job owns
/// its reservation until real run or drop.
pub const OBSERVATION_BUDGET: Duration = Duration::from_secs(2);

/// The episode's absolute cap (R4), from the episode's opening instant.
/// Repeated demands never reset it; reaching it requests quit.
pub const EPISODE_CAP: Duration = Duration::from_secs(10);

/// Physical attempts per episode (R4). A dispatch refusal queues nothing
/// and consumes none of these.
pub const ATTEMPTS_PER_EPISODE: usize = 3;

/// Consecutive dispatch refusals after which recovery stops retrying
/// invisibly and goes truthfully terminal (v3 §3). The demand is retained
/// as the honest record of the last loss.
pub const MAX_DISPATCH_FAILURES: usize = 3;

/// The park backstop for a state that has nothing due: every state change
/// notifies, and this bound only catches an injected clock that moved
/// without its promised notification. Real time never reaches it in a
/// live app (the cap or a notify always lands first).
const PARK_BACKSTOP: Duration = Duration::from_secs(3600);

/// The window asks one recovery effect drives (WI-920 M2 R5). Production
/// asks the main window over the real `AppHandle`; fixtures record.
pub trait WindowOps: Send + Sync {
    /// The unminimize ask: a separate recorded operation, attempted even
    /// though the reveal follows regardless (R5).
    fn unminimize(&self) -> Result<(), String>;

    /// The reveal ask (show, the visibility publication and the focus).
    /// `Ok` is the truthful publication fact; `Err` is the job's named
    /// failure and never erased.
    fn reveal(&self) -> Result<(), String>;

    /// The current visibility; a failed query counts as hidden
    /// (`window.rs`'s own `still_hidden` semantics).
    fn visible(&self) -> bool;

    /// Whether the minimized query is trusted here
    /// ([`window_visibility::Support`][crate::window_visibility::Support]):
    /// `false` leaves minimization explicitly uncertain, never certified.
    fn minimized_supported(&self) -> bool;

    /// The current minimized fact; asked only when `minimized_supported`.
    fn minimized(&self) -> bool;
}

/// One bounded effect attempt's honest outcome (WI-920 M2 R5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptOutcome {
    /// The window answered visible after the asks. `minimized_confirmed`
    /// is true only where the minimized query is trusted; with an
    /// unsupported query the window is visible but explicitly uncertain —
    /// never certified non-minimized, never certified focused.
    Visible { minimized_confirmed: bool },
    /// The asks ran without refusal and the window still answered hidden.
    HiddenAfterEffect,
    /// The reveal ask refused. `unminimize_refused` records whether the
    /// separate unminimize ask refused too; both facts stay named.
    RevealRefused { unminimize_refused: bool },
}

impl AttemptOutcome {
    /// Whether this outcome counts as a recovered observation.
    pub fn recovered(&self) -> bool {
        matches!(self, AttemptOutcome::Visible { .. })
    }
}

/// Runs one bounded effect attempt over `ops` (R5's order): unminimize as
/// a separate recorded ask, then the reveal, then the visibility fact; the
/// minimized query is asked only where trusted. No wait lives here — the
/// caller's main-thread job returns promptly.
pub fn run_attempt(ops: &dyn WindowOps) -> AttemptOutcome {
    let unminimize_refused = ops.unminimize().is_err();
    if ops.reveal().is_err() {
        return AttemptOutcome::RevealRefused { unminimize_refused };
    }
    if ops.visible() {
        let minimized_confirmed = ops.minimized_supported() && !ops.minimized();
        AttemptOutcome::Visible {
            minimized_confirmed,
        }
    } else {
        AttemptOutcome::HiddenAfterEffect
    }
}

/// One queued recovery effect: the actor hands it to the dispatch seam and
/// never waits for it — the main thread runs it, promptly.
pub type Job = Box<dyn FnOnce() + Send>;

/// The serialized actor's dispatch seam: enqueue one job or refuse. The
/// call returns promptly; running the job is the main thread's.
pub trait JobDispatch: Send + Sync {
    fn dispatch(&self, job: Job) -> Result<(), DispatchRefused>;
}

/// Why a dispatch seam refused: it queued nothing, so no job exists to
/// complete, cancel or replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchRefused;

/// Why the actor refused to start: one actor, started once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRefusal {
    /// An actor is already running for these leaf handles.
    AlreadyStarted,
    /// Its one thread could not be spawned; no actor exists.
    SpawnFailed,
}

/// The leaf's phase: idle, an open episode, or terminal forever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Episode {
        id: u64,
        started: Instant,
        attempts: usize,
        next_due: Option<Instant>,
    },
    Terminal,
}

/// The ONE physically owning reservation: queued or running, retained
/// until real completion or disposal, never replaced by a logical
/// timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Occupied {
    episode: u64,
    job: u64,
    dispatched: Instant,
    /// The demand epoch this job was dispatched under: a success consumes
    /// the demand only when no newer demand has been armed since.
    demand_seq: u64,
    /// Set by the first observation timeout, so the actor does not spin on
    /// the same expired budget; the reservation itself stays occupied.
    timed_out: bool,
}

/// The pure leaf's whole state. Every transition runs under the actor's
/// one mutex; no callback, clock read or native ask runs under it.
#[derive(Debug)]
struct Leaf {
    phase: Phase,
    /// The retained latest recovery demand. Cleared only by a consumed
    /// successful result; a dispatch failure never clears it. The epoch
    /// counts armings, so a success consumes exactly the demand its job
    /// was dispatched under and a mid-job demand persists.
    demand: bool,
    demand_seq: u64,
    job: Option<Occupied>,
    episode_seq: u64,
    job_seq: u64,
    /// Set once the cap requested quit (the QuitRequested fact).
    quit_requested: bool,
    /// Consecutive dispatch refusals, reset by any accepted dispatch.
    dispatch_failures: usize,
}

impl Leaf {
    fn fresh() -> Self {
        Self {
            phase: Phase::Idle,
            demand: false,
            demand_seq: 0,
            job: None,
            episode_seq: 0,
            job_seq: 0,
            quit_requested: false,
            dispatch_failures: 0,
        }
    }

    /// Arms the demand and, from idle, opens the episode. `false` when
    /// terminal: no demand matters after it. Every arming bumps the
    /// demand epoch — a success consumes the demand only when no newer
    /// epoch was armed while the job owned the reservation.
    fn request(&mut self, now: Instant) -> bool {
        if self.phase == Phase::Terminal {
            return false;
        }
        self.demand = true;
        self.demand_seq += 1;
        if self.phase == Phase::Idle {
            self.episode_seq += 1;
            self.phase = Phase::Episode {
                id: self.episode_seq,
                started: now,
                attempts: 0,
                next_due: Some(now),
            };
        }
        true
    }

    /// Whether a dispatch is due now, and its identity: the reservation is
    /// free, the episode has attempts left and the due instant passed.
    /// Occupies the reservation; the physical attempt is counted only when
    /// the dispatch seam accepts.
    fn begin(&mut self, now: Instant) -> Option<(u64, u64)> {
        if self.job.is_some() {
            return None;
        }
        let Phase::Episode {
            id,
            attempts,
            next_due,
            ..
        } = &mut self.phase
        else {
            return None;
        };
        if *attempts >= ATTEMPTS_PER_EPISODE {
            return None;
        }
        let due = (*next_due)?;
        if now < due {
            return None;
        }
        self.job_seq += 1;
        self.job = Some(Occupied {
            episode: *id,
            job: self.job_seq,
            dispatched: now,
            demand_seq: self.demand_seq,
            timed_out: false,
        });
        *next_due = None;
        Some((*id, self.job_seq))
    }

    /// The dispatch seam accepted: the physical attempt now counts.
    fn marked(&mut self, episode: u64, job: u64) {
        if self
            .job
            .as_ref()
            .is_some_and(|o| o.episode == episode && o.job == job)
        {
            if let Phase::Episode { attempts, .. } = &mut self.phase {
                *attempts += 1;
            }
            self.dispatch_failures = 0;
        }
    }

    /// The dispatch seam refused: free the reservation (nothing was
    /// queued), count the consecutive refusal, keep the demand, and
    /// schedule the next gate. Three consecutive refusals go terminal.
    fn dispatch_refused(&mut self, now: Instant) {
        self.job = None;
        self.dispatch_failures += 1;
        if self.dispatch_failures >= MAX_DISPATCH_FAILURES {
            self.phase = Phase::Terminal;
            return;
        }
        let attempts = match &self.phase {
            Phase::Episode { attempts, .. } => *attempts,
            _ => 0,
        };
        if let Phase::Episode { next_due, .. } = &mut self.phase {
            *next_due = Some(now + ATTEMPT_DELAYS[attempts.min(ATTEMPT_DELAYS.len() - 1)]);
        }
    }

    /// The observation budget for the current reservation expired:
    /// schedule the next gate, mark the budget spent and KEEP the
    /// reservation — no replacement from a logical timeout (R4).
    fn observe_timeout(&mut self, now: Instant) {
        let Some(occupied) = self.job.as_mut() else {
            return;
        };
        if occupied.timed_out {
            return;
        }
        let attempts = match &self.phase {
            Phase::Episode { attempts, .. } => *attempts,
            _ => 0,
        };
        occupied.timed_out = true;
        if let Phase::Episode { next_due, .. } = &mut self.phase {
            *next_due = Some(now + ATTEMPT_DELAYS[attempts.min(ATTEMPT_DELAYS.len() - 1)]);
        }
    }

    /// A job's completion. Identity first: a mismatch (or terminal, or an
    /// already-freed reservation) is a late result and changes nothing. A
    /// successful result with no newer demand consumes the demand and
    /// closes the episode; otherwise the demand persists and the next
    /// attempt is scheduled while attempts remain — only the cap can end
    /// an exhausted episode.
    fn complete(&mut self, episode: u64, job: u64, outcome: AttemptOutcome, now: Instant) -> bool {
        if self.phase == Phase::Terminal {
            return false;
        }
        let Some(occupied) = self.job.as_ref() else {
            return false;
        };
        if occupied.episode != episode || occupied.job != job {
            return false;
        }
        // The demand epoch this job was dispatched under: a success
        // consumes the demand exactly when no newer demand was armed
        // while the job owned the reservation.
        let dispatched_demand_seq = occupied.demand_seq;
        self.job = None;
        self.dispatch_failures = 0;
        let Phase::Episode {
            attempts,
            next_due: _,
            ..
        } = self.phase
        else {
            return true;
        };
        if outcome.recovered() && self.demand_seq == dispatched_demand_seq {
            self.demand = false;
            self.phase = Phase::Idle;
            return true;
        }
        if attempts < ATTEMPTS_PER_EPISODE {
            let delay = ATTEMPT_DELAYS[attempts.min(ATTEMPT_DELAYS.len() - 1)];
            if let Phase::Episode { next_due, .. } = &mut self.phase {
                *next_due = Some(now + delay);
            }
        } else {
            if let Phase::Episode { next_due, .. } = &mut self.phase {
                *next_due = None;
            }
        }
        true
    }

    /// The episode cap reached: the QuitRequested fact is due.
    fn cap_reached(&self, now: Instant) -> bool {
        matches!(self.phase, Phase::Episode { started, .. } if now >= started + EPISODE_CAP)
    }

    /// Records the cap's quit request and goes terminal: no later demand,
    /// result or effect acts after it. The occupied reservation, if any,
    /// stays retained until its real completion or disposal.
    fn finish_cap(&mut self) {
        self.quit_requested = true;
        self.phase = Phase::Terminal;
    }

    /// The terminal fact from a producer (the owner's terminal delivery,
    /// the exit detach): no later demand, completion or effect acts.
    fn close_terminal(&mut self) {
        self.phase = Phase::Terminal;
    }

    /// The actor's next move at `now`. Every park targets the EARLIEST
    /// instant that can change the answer — the current job's observation
    /// budget, the next attempt's due instant, or the episode cap — so
    /// each timed transition fires autonomously at its own deadline, and
    /// the notify paths only ever make it EARLIER.
    fn plan(&self, now: Instant) -> Plan {
        match self.phase {
            Phase::Terminal => Plan::Exit,
            Phase::Idle => Plan::Park(None),
            Phase::Episode {
                started,
                attempts,
                next_due,
                ..
            } => {
                let cap = started + EPISODE_CAP;
                if self.cap_reached(now) {
                    return Plan::Cap;
                }
                match self.job {
                    Some(occupied) => {
                        let deadline = occupied.dispatched + OBSERVATION_BUDGET;
                        if !occupied.timed_out && now >= deadline {
                            Plan::ObserveTimeout
                        } else if occupied.timed_out {
                            Plan::Park(Some(cap))
                        } else {
                            Plan::Park(Some(deadline.min(cap)))
                        }
                    }
                    None => {
                        if attempts < ATTEMPTS_PER_EPISODE && next_due.is_some_and(|due| now >= due)
                        {
                            Plan::Dispatch
                        } else {
                            match next_due {
                                Some(due) if attempts < ATTEMPTS_PER_EPISODE => {
                                    Plan::Park(Some(due.min(cap)))
                                }
                                _ => Plan::Park(Some(cap)),
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The actor's next move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// Dispatch the next physical attempt (the reservation is free).
    Dispatch,
    /// The current reservation's observation budget expired.
    ObserveTimeout,
    /// The episode cap reached: request quit, then go terminal.
    Cap,
    /// Nothing due: park until a notify, or until the cap's instant.
    Park(Option<Instant>),
    /// Terminal: the actor ends.
    Exit,
}

/// The actor's shared state: the leaf behind one mutex, the wake, the
/// injected window, dispatch, quit request and monotonic clock. The
/// injected clock's advance MUST notify THIS wake — the caller hands the
/// very condvar the clock notifies in, so a clock move can never be
/// lost ([`RecoveryActor::start`]).
struct Shared {
    state: Mutex<Leaf>,
    wake: Arc<Condvar>,
    ops: Arc<dyn WindowOps>,
    dispatch: Arc<dyn JobDispatch>,
    quit: Arc<dyn Fn() + Send + Sync>,
    now: Arc<dyn Fn() -> Instant + Send + Sync>,
    running: AtomicBool,
    /// The optional coalesced wake hook (WI-950 continuation): fired
    /// OUTSIDE the leaf guard whenever the pending fact may have
    /// changed, so a parked close-coordinator job can revalidate on the
    /// actual event. The hook capability is sender-shaped — the
    /// coordinator hands only a doorbell sender, never an Arc back into
    /// itself, so no cycle and no second occupancy authority exists.
    hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Shared {
    fn lock_leaf(&self) -> MutexGuard<'_, Leaf> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fires the wake hook, if bound, OUTSIDE every guard. A hook panic
    /// is caught — it must never take the actor down nor suppress the
    /// notify that already ran.
    fn fire_hook(&self) {
        let hook = self
            .hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hook()));
        }
    }

    fn instant(&self) -> Instant {
        (self.now)()
    }

    /// The terminal fact, for the effect's own guard.
    fn is_terminal(&self) -> bool {
        self.lock_leaf().phase == Phase::Terminal
    }

    /// Parks until a state change or the park's own instant, on the ONE
    /// injected monotonic clock: the bound is derived from that clock, a
    /// real-time expiry with an unmoved clock simply re-arms the same
    /// park, and only the clock reaching the deadline (or a notify) can
    /// change the plan. The leaf lock is never held across the wait, and
    /// the predicate is re-checked UNDER the lock on every wake — a state
    /// change that lands between a plan and the wait can never be lost.
    fn park(&self, until: Option<Instant>) {
        let mut leaf = self.lock_leaf();
        loop {
            let bound = until
                .map(|at| at.saturating_duration_since(self.instant()))
                .unwrap_or(PARK_BACKSTOP);
            let (next, _) = self
                .wake
                .wait_timeout_while(
                    leaf,
                    bound,
                    |leaf| matches!(leaf.plan(self.instant()), Plan::Park(park) if park == until),
                )
                .unwrap_or_else(PoisonError::into_inner);
            leaf = next;
            // The predicate still holds after a plain timeout: re-arm the
            // same park (the bound only guards an unnotified clock move).
            if !matches!(leaf.plan(self.instant()), Plan::Park(park) if park == until) {
                return;
            }
        }
    }

    /// The actor's whole loop: plan under the lock, act outside it.
    fn serve(self: &Arc<Self>) {
        loop {
            let action = self.lock_leaf().plan(self.instant());
            match action {
                Plan::Exit => return,
                Plan::Park(until) => self.park(until),
                Plan::Dispatch => self.dispatch_job(),
                Plan::ObserveTimeout => {
                    let mut leaf = self.lock_leaf();
                    leaf.observe_timeout(self.instant());
                    drop(leaf);
                    self.wake.notify_all();
                }
                Plan::Cap => {
                    // The QuitRequested fact leaves before the terminal
                    // latch, and no leaf lock is held across the callback.
                    (self.quit)();
                    let mut leaf = self.lock_leaf();
                    leaf.finish_cap();
                    drop(leaf);
                    self.wake.notify_all();
                    return;
                }
            }
        }
    }

    /// Reserves, enqueues and counts one physical attempt; a refusal
    /// frees the reservation and keeps the demand.
    fn dispatch_job(self: &Arc<Self>) {
        let (episode, job) = {
            let mut leaf = self.lock_leaf();
            match leaf.begin(self.instant()) {
                Some(ids) => ids,
                None => return,
            }
        };
        let payload_shared = Arc::clone(self);
        let payload: Job = Box::new(move || {
            // No effect after the terminal fact: a queued job that only
            // runs after it must not show, hide or even ask the window.
            if payload_shared.is_terminal() {
                return;
            }
            let outcome = run_attempt(payload_shared.ops.as_ref());
            payload_shared.complete(episode, job, outcome);
        });
        match self.dispatch.dispatch(payload) {
            Ok(()) => {
                let mut leaf = self.lock_leaf();
                leaf.marked(episode, job);
                drop(leaf);
                self.wake.notify_all();
            }
            Err(DispatchRefused) => {
                let mut leaf = self.lock_leaf();
                leaf.dispatch_refused(self.instant());
                drop(leaf);
                self.wake.notify_all();
            }
        }
    }

    /// The job's completion: identity-checked under the lock.
    fn complete(self: &Arc<Self>, episode: u64, job: u64, outcome: AttemptOutcome) {
        let mut leaf = self.lock_leaf();
        leaf.complete(episode, job, outcome, self.instant());
        drop(leaf);
        self.wake.notify_all();
        // The pending fact may have changed (a consumed demand, a freed
        // reservation): the wake hook fires here, outside the leaf.
        self.fire_hook();
    }
}

/// The recovery actor's leaf face: what the sinks and the terminal hooks
/// hold. Cloning retains the actor's shared state, not any window or
/// dispatch strength beyond the actor's own.
#[derive(Clone)]
pub struct RecoveryHandle {
    shared: Arc<Shared>,
}

/// Why a second wake hook was refused: one hook, bound once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeHookAlreadyBound;

impl RecoveryHandle {
    /// Arms the latest recovery demand and, from idle, opens the episode.
    /// `false` when terminal: the loss is honestly not recoverable here,
    /// and the caller may still log it — the demand never lies about
    /// being armed.
    pub fn request(&self) -> bool {
        let mut leaf = self.shared.lock_leaf();
        let armed = leaf.request(self.shared.instant());
        drop(leaf);
        self.shared.wake.notify_all();
        // A new demand is a pending-fact change: the wake hook fires
        // here, outside the leaf guard.
        if armed {
            self.shared.fire_hook();
        }
        armed
    }

    /// The read-only recovery-pending fact (WI-950 continuation): an
    /// open episode, an occupied physical job reservation, or a retained
    /// demand — all three read from ONE leaf snapshot under the actor's
    /// single mutex, so the answer is one coherent instant. Terminal is
    /// deliberately NOT consulted here (the caller checks it
    /// independently): retained occupancy and demand stay truthful even
    /// after a terminal signal, exactly as the leaf retains them. No
    /// scheduling, budget, attempt-count or reservation change; no wake
    /// and no callback.
    pub fn pending(&self) -> bool {
        let leaf = self.shared.lock_leaf();
        matches!(leaf.phase, Phase::Episode { .. }) || leaf.job.is_some() || leaf.demand
    }

    /// Binds the coalesced wake hook (WI-950 continuation), once: the
    /// actor fires it OUTSIDE the leaf guard whenever the pending fact
    /// may have changed (a completion, a new demand, the terminal
    /// signal), so an event-driven retry can revalidate without polling
    /// and without any second scheduling authority. The hook capability
    /// is the caller's own sender-shaped closure; the actor retains no
    /// identity of its own through it. A second bind is refused.
    pub fn set_wake_hook(
        &self,
        hook: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), WakeHookAlreadyBound> {
        let mut slot = self
            .shared
            .hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return Err(WakeHookAlreadyBound);
        }
        *slot = Some(hook);
        Ok(())
    }

    /// The terminal fact: no later demand, completion or effect acts. The
    /// actor's thread ends on its own; nobody joins it.
    pub fn terminal(&self) {
        let mut leaf = self.shared.lock_leaf();
        leaf.close_terminal();
        drop(leaf);
        self.shared.wake.notify_all();
        // Retained occupancy/demand is unchanged by the terminal fact
        // itself, but a waiter on the pending fact still revalidates.
        self.shared.fire_hook();
    }
}

/// The serialized recovery actor (WI-920 M2 R4/R5): one started-once
/// thread over the injected window, dispatch, quit request and monotonic
/// clock. Start it before anything that may arm a demand — in the app's
/// order, before any native controller runs.
pub struct RecoveryActor;

impl RecoveryActor {
    /// Starts the actor over its injected inputs. `wake` is the condvar
    /// the injected clock's advance notifies — the one wake both sides
    /// share, so a clock move always reaches the parked actor. A second
    /// start is refused; the thread is never joined by callers.
    pub fn start(
        ops: Arc<dyn WindowOps>,
        dispatch: Arc<dyn JobDispatch>,
        quit: Arc<dyn Fn() + Send + Sync>,
        now: Arc<dyn Fn() -> Instant + Send + Sync>,
        wake: Arc<Condvar>,
    ) -> Result<RecoveryHandle, StartRefusal> {
        let shared = Arc::new(Shared {
            state: Mutex::new(Leaf::fresh()),
            wake,
            ops,
            dispatch,
            quit,
            now,
            running: AtomicBool::new(false),
            hook: Mutex::new(None),
        });
        if shared
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(StartRefusal::AlreadyStarted);
        }
        let serve_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("tray-recovery".into())
            .spawn(move || serve_shared.serve())
            .map_err(|_| {
                shared.running.store(false, Ordering::Release);
                StartRefusal::SpawnFailed
            })?;
        Ok(RecoveryHandle { shared })
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
