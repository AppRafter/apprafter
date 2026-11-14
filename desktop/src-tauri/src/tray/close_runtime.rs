// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The dormant close coordinator runtime (WI-950): a cold
//! [`CloseCoordinator`] handle over the delivered [`CloseCore`] policy
//! and one explicitly started, one-shot, serialized executor thread. The
//! constructor starts nothing; [`CloseCoordinator::start`] reserves the
//! executor's lifetime BEFORE the thread spawn and a failed or uncertain
//! stop never respawns. One proof lane and one bounded, coalesced
//! request mailbox serve every close — never a task per close.
//!
//! The executor drives the landed policy exactly: Proof1's absolute
//! two-second budget starts at ask admission (queue, setup and the
//! proof future included), `begin_sample` runs BEFORE any foreign
//! classification and `commit_sample` AFTER it, Continue reserves
//! synchronously before any blocking job is scheduled, the single
//! persistence job does the real settings write off the main thread
//! with no leaf, handle or root guard held across it, and the sealed
//! R7 [`queue_job`]/[`MainJob`]/[`MainParking`] handoff keeps exactly
//! one outstanding physical main job across invalidations, deadlines,
//! stalled dispatches and stop. A current refusal, expiry, disabled or
//! non-primary gate requests the EXISTING app quit through the real
//! [`QuitGrant`]; stale, superseded, cancelled or missing work never
//! quits and never hides.
//!
//! Everything native arrives through the [`CloseEffects`] adapter: the
//! production one (`crate::native_close`) holds only a
//! `Weak<NativeUiRoot>` plus the retained notifier tray owner, and the
//! owned fixtures script it. No IPC registration, no close-requested
//! interception, no automatic startup happens here — the future WI-898
//! handlers are these Rust methods, and each returns a truthful
//! receipt so the UI can keep Cancel and Quit reachable.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use crate::native_ui::{MainDispatchRefused, MainThreadJob};
use crate::settings::TrayCloseSettings;
use crate::tray::close_core::{CloseCore, NoticeToken, OpHandle, PersistReservation};
use crate::tray::policy::{Permit, ProofFact};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};

use super::main::{MainDecision, MainSamples};
use super::park::{queue_job, try_return, MainJob, MainParking, QueueJob, ReturnSend};
use super::persist::{ContinueDecision, WriteAdmission, WriteDecision, WriteResult};
use super::sampling::{
    ExpiryDecision, OperationWatch, ProofAssessment, ProofDecision, ReadyProof, SampleStart,
};
use super::{AskOutcome, QuitGrant, Stage};

/// Proof1's absolute budget, stamped once at ask admission; queue,
/// setup and the whole proof future run inside it. Proof2 receives its
/// own fresh budget from the landed persistence policy.
const ASK_BUDGET: Duration = Duration::from_secs(2);

/// The bounded request mailbox. With one proof lane and one persistence
/// slot the honest steady state is one queued ask and one queued
/// persistence job; the bound only refuses runaway growth, and a newer
/// ask replaces an older queued one (the leaf supersedes it anyway).
const MAILBOX_BOUND: usize = 16;

/// The real slice one bounded future wait parks between deadline
/// re-observations. The park is only a wait: the deadline VERDICT is
/// always the injected clock's, never a second clock authority.
const WAIT_SLICE: Duration = Duration::from_millis(20);

/// The exact pairing a proof keeps: the [`CloseCheck`] the seam
/// settled and the VERY seam `Arc` that settled it, so the later hide
/// admission validates the permit against the same seam — never
/// against whatever is installed by then, and never against a cached
/// capability word.
pub(crate) struct PairedCheck {
    /// The settled check (fact, permit, site-assigned origin).
    pub(crate) check: CloseCheck,
    /// The exact seam the check came from.
    pub(crate) seam: Arc<dyn NativeSeam>,
}

/// One bounded proof future: resolves to the paired check, or `None`
/// when the seam could not produce one.
pub(crate) type ProofFuture = Pin<Box<dyn Future<Output = Option<PairedCheck>> + Send>>;

/// The adapter seam between the executor and everything native: fresh
/// facts, the paired proof future, the main-thread dispatch, the
/// guarded hide, the recovery demand over the real WI-949 handle, the
/// blocking settings acknowledgement and the app's existing quit. The
/// production adapter is `crate::native_close`; the owned fixtures
/// script this trait. Every method must be safe to call from the
/// executor thread or the dispatched main-thread job and none may hold
/// a coordinator guard.
pub(crate) trait CloseEffects: Send + Sync + 'static {
    /// The cache-only settings projection — never the store's writer
    /// mutex, never a file read.
    fn settings(&self) -> TrayCloseSettings;

    /// The retained notifier tray owner's live fact — never a Primary
    /// sample and never a service-ok shorthand.
    fn owner_live(&self) -> bool;

    /// The shell's quitting fact.
    fn shell_quitting(&self) -> bool;

    /// The recovery actor's pending fact (episode, occupied job or
    /// retained demand) from the real WI-949 handle's producer.
    fn recovery_pending(&self) -> bool;

    /// One bounded fresh-close check from the installed seam, paired
    /// with that exact seam `Arc`. `None` when no seam can produce one.
    fn fresh_close_check(&self, budget: Duration) -> Option<ProofFuture>;

    /// The main-thread dispatch for the one queued main job.
    fn dispatch_main(&self, job: MainThreadJob) -> Result<(), MainDispatchRefused>;

    /// The guarded window hide. `Err` carries the honest refusal; a
    /// failed or refused hide must keep recovery reachable.
    fn hide(&self) -> Result<(), String>;

    /// Arms the recovery demand over the actual WI-949 handle.
    fn request_recovery(&self);

    /// Arms the coalesced recovery wake: the adapter binds this
    /// sender-shaped hook to the REAL recovery handle, so the executor
    /// revalidates a parked main job when the recovery pending fact
    /// changes (a completion, a new demand, the terminal signal). The
    /// hook holds only this sender capability — never an Arc back into
    /// the coordinator — so no cycle and no second occupancy authority
    /// exists.
    fn arm_recovery_wake(&self, wake: Arc<dyn Fn() + Send + Sync>);

    /// The real blocking settings acknowledgement, run off the main
    /// thread with no leaf, handle or root guard held across it.
    fn acknowledge_notice(&self) -> WriteResult;

    /// Consumes the one-shot quit grant through the app's existing
    /// quit flow. Dropping a grant would be silently losing the quit.
    fn quit(&self, grant: QuitGrant);

    /// The payloadless tray invalidation for a Notice lifecycle change
    /// this runtime itself drove (WI-951): a notice now awaiting its
    /// answer, consumed into the hide path, retried after a failed
    /// write, or gone. Implementations fire outside every guard and
    /// hold only weak, non-owning handles. The default is silent, so
    /// fixtures that script no tray facts keep their exact behavior.
    fn tray_changed(&self) {}
}

/// One executor signal. `Ask` and `Persist` carry the leaf-admitted
/// work (the persistence one carries the physical reservation guard);
/// `Stop` is the one-shot shutdown. No `Debug`: the guards have none.
enum Signal {
    Ask {
        handle: OpHandle,
        deadline: Instant,
    },
    Persist {
        reservation: PersistReservation,
        handle: OpHandle,
    },
    Stop,
}

/// The doorbell is a PLAIN unit wake: the semantic facts it may stand
/// for — a recovery pending-fact change and a completed disposal — are
/// carried DURABLY in the two wake flags the actor re-reads on every
/// pass, so a hint dropped by coalescing (capacity one, try_send fail)
/// can never lose eligibility or a release notification (supervisor
/// correction v2; GOTCHA-759). What each fact may DO stays separated:
/// a recovery fact change may re-dispatch a held job; a completion
/// fact may only retry a retained Busy proof.

/// The mailbox the executor owns one end of and every handler the
/// other: the bounded signal queue plus the capacity-one doorbell whose
/// full try-send IS the coalescing.
struct CoordinatorMailbox {
    queue: Arc<Mutex<VecDeque<Signal>>>,
    doorbell: mpsc::SyncSender<()>,
    /// False once the executor thread has ended — by stop, disconnect
    /// or unwind; a handler that sees false answers truthfully and the
    /// lifetime latch is never re-armed.
    alive: Arc<AtomicBool>,
}

/// Why [`CloseCoordinator::start`] refused: the one-shot lifetime was
/// already reserved (never respawned), or the thread could not spawn
/// (the reservation is still spent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoordinatorStartRefusal {
    AlreadyStarted,
    SpawnFailed,
    /// The one-shot start was refused because the close leaf was
    /// already terminal (the quit's own retirement, or a minted grant):
    /// the latch stays spent — no mailbox is published, no actor spawns
    /// and no recovery wake hook is armed — so a quit that landed
    /// between the binder's bind and its start can never revive an
    /// executor over a dead leaf (WI-954).
    TerminalStopped,
}

/// The truthful [`CloseCoordinator::ask`] receipt: what the leaf
/// admitted and what the executor will (or definitively will not) do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AskReceipt {
    /// Admitted; the serialized executor runs the proof against the
    /// absolute budget.
    Submitted,
    /// The leaf refused: no proof will run.
    Dead,
    /// This ask consumed the one-shot quit grant; the app quit was
    /// requested through the adapter.
    Quit,
    /// The executor is not running (never started, stopped, or ended).
    NotRunning,
    /// Admitted, then the executor could not take it (it ended between
    /// the liveness check and the submit). The pipeline stays
    /// cancellable; nothing will run this proof.
    Lost,
}

/// The truthful [`CloseCoordinator::continue_notice`] receipt: the
/// synchronous reservation outcome and what was (or was not) submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContinueReceipt {
    /// Reserved synchronously; the single physical persistence job was
    /// submitted with the owning guard moved into it.
    Reserved,
    /// This token was already acknowledged once; nothing submitted.
    AlreadyAccepted,
    /// The one persistence job is occupied; nothing submitted
    /// (retryable — Busy preserves the Notice and any occupied job).
    Busy,
    /// Unknown, stale, cancelled or terminal token; nothing submitted.
    Dead,
    /// The executor is not running; nothing was reserved into a job.
    NotRunning,
    /// Caused exhaustion granted the quit; the app quit was requested
    /// through the adapter.
    Quit,
    /// Reserved, then the executor could not take it: the reservation
    /// was dropped (the physical slot released), the write did not
    /// happen, and the pipeline stays retryable.
    Lost,
}

/// The truthful admission of a wire reply's Continue (WI-951): either an
/// observation of the admitted write's actual completion — for the first
/// Reserved reply and for any duplicate (AlreadyAccepted) reply alike,
/// which observe the SAME slot — or the receipt that says nothing was or
/// will be submitted.
#[derive(Clone)]
pub(crate) enum ReplyAdmission {
    /// Reserved: the write was admitted and submitted; observe its outcome.
    Admitted(Arc<WriteSlot>),
    /// AlreadyAccepted: the write for this request was admitted once
    /// already; the duplicate observes the same outstanding outcome.
    Duplicate(Arc<WriteSlot>),
    /// Nothing was or will be submitted for this request; the receipt is
    /// the whole truth (Dead, Busy, Lost, NotRunning, Quit, or an
    /// AlreadyAccepted whose slot is already gone).
    Refused(ContinueReceipt),
}

/// The outcome one admitted write settled with, as its waiting reply
/// observes it (WI-951). Data only: the physical truth of the ONE
/// acknowledged write, or the honest absence of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteOutcome {
    /// The acknowledged settings write succeeded.
    Succeeded,
    /// The acknowledged settings write failed; the same-token Notice is
    /// retryable and the reply says so.
    Failed,
    /// This reply's request was no longer current at the job's disposal
    /// (cancelled, invalidated or terminal): nothing is claimed — no
    /// rollback of an admitted write, no success.
    Superseded,
    /// The coordinator stopped (or the submission was lost) before the
    /// job could settle: the waiter is detached honestly.
    Detached,
}

/// One admitted write's completion slot (WI-951): the narrow, bounded
/// per-admitted-reply completion observation. Capacity one — the single
/// physical persistence job guarantees at most one admitted write in
/// flight — so the whole completion registry is one `Option` of this Arc,
/// never a waiter map. A waiting reply holds the Arc alone and parks on
/// this condvar guard-free: no leaf, coordinator or mailbox lock is held
/// across a wait, so Cancel, settings loss and Quit stay reachable while
/// it waits, and no UI or main thread ever blocks.
pub(crate) struct WriteSlot {
    /// The admitted operation's number: what `complete_write` matches.
    op: u64,
    /// The request id the reply knows: what `reply_slot` matches.
    request_id: u32,
    /// The one settle, absent until the job's disposal or a detach.
    settled: Mutex<Option<WriteOutcome>>,
    signal: Condvar,
}

impl WriteSlot {
    /// The request id this slot's admitted write belongs to.
    pub(crate) fn request_id(&self) -> u32 {
        self.request_id
    }

    /// Whether this slot belongs to exactly that admitted operation:
    /// the disposal record matches by the reservation's op number, so a
    /// stale completion can never settle a newer slot.
    fn op_matches(&self, op: u64) -> bool {
        self.op == op
    }

    /// Waits, guard-free and without a deadline, for the write's actual
    /// outcome. A real blocking settings write carries no invented
    /// wall-time promise, so there is no poll loop and no arbitrary write
    /// deadline; every settle and detach notifies this condvar.
    pub(crate) fn wait(&self) -> WriteOutcome {
        let mut settled = self.settled.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = *settled {
                return outcome;
            }
            settled = self
                .signal
                .wait(settled)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Records the one settle: first write wins, then every waiter wakes.
    /// Called by the persist job at its disposal boundary and by the
    /// detach paths, never under any leaf guard.
    fn settle(&self, outcome: WriteOutcome) {
        let mut settled = self.settled.lock().unwrap_or_else(PoisonError::into_inner);
        if settled.is_some() {
            return;
        }
        *settled = Some(outcome);
        drop(settled);
        self.signal.notify_all();
    }
}

/// Marks the executor thread's end — by ordinary return, stop,
/// disconnect or unwind — so handlers answer truthfully after it.
struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Settles the completion registry at the executor thread's actual end —
/// ordinary return, stop, disconnect or unwind (WI-951 correction v2).
/// An actor death means queued persistence jobs will never run: their
/// waiters detach here, honestly, as `Detached` — never a fabricated
/// outcome. A job already settled keeps its outcome (first write wins),
/// and a job still running settled its own shared slot at its disposal
/// scope, so this finds nothing unsettled on the ordinary paths. The
/// settle is condvar state only: no callback runs under any guard, and it
/// cannot panic, so the guard cannot double-panic.
struct ExecutorEndGuard(Arc<CloseCoordinator>);

impl Drop for ExecutorEndGuard {
    fn drop(&mut self) {
        self.0.detach_writes();
    }
}

/// The cold coordinator handle over the delivered close core and one
/// effects adapter. The constructor starts nothing.
pub(crate) struct CloseCoordinator {
    core: Arc<CloseCore>,
    effects: Arc<dyn CloseEffects>,
    /// The one monotonic clock the whole executor judges deadlines by —
    /// the leaf's stamped instants and every revalidation read it; no
    /// second clock authority exists.
    now: Arc<dyn Fn() -> Instant + Send + Sync>,
    /// `Some` while the executor runs: the mailbox its handlers submit
    /// through. Taken by the one-shot stop; dropping the last sender
    /// disconnects the executor.
    inner: Mutex<Option<CoordinatorMailbox>>,
    /// The one admitted write's completion slot (WI-951): `Some` from the
    /// synchronous reservation until its job settles (or a detach), then
    /// kept settled until the next reservation replaces it. Capacity one
    /// by construction — the single persistence slot admits one job at a
    /// time — so this is the whole completion registry, never a map.
    writes: Mutex<Option<Arc<WriteSlot>>>,
    /// The DURABLE wake facts (supervisor correction v2): set by the
    /// recovery hook and by every disposal's notification, swapped
    /// false by the actor's pass top — a prompt wake coalesced away by
    /// a full doorbell can never lose either fact.
    recovery_wake_pending: Arc<AtomicBool>,
    completion_wake_pending: Arc<AtomicBool>,
    /// cfg(test) causal barrier: when armed, the actor BLOCKS here —
    /// before its drain and fact snapshot — until the fixture releases
    /// it, so doorbell fills and disposals can be ordered
    /// deterministically. No production authority.
    #[cfg(test)]
    test_barrier: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// cfg(test) causal counters: the retained-Busy assignments and the
    /// returned-ownership parks actually performed by the actor.
    #[cfg(test)]
    busy_retained: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    parked_returned: std::sync::atomic::AtomicUsize,
    /// The one-shot lifetime latch, spent by `start` BEFORE the spawn:
    /// a refused start, a failed spawn or a stop never respawns.
    started: AtomicBool,
}

impl CloseCoordinator {
    /// The cold handle: the delivered core, the effects adapter and the
    /// one injected clock. No thread, no activation, no IPC.
    pub(crate) fn new(
        core: Arc<CloseCore>,
        effects: Arc<dyn CloseEffects>,
        now: Arc<dyn Fn() -> Instant + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            core,
            effects,
            now,
            inner: Mutex::new(None),
            writes: Mutex::new(None),
            recovery_wake_pending: Arc::new(AtomicBool::new(false)),
            completion_wake_pending: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            test_barrier: Mutex::new(None),
            #[cfg(test)]
            busy_retained: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            parked_returned: std::sync::atomic::AtomicUsize::new(0),
            started: AtomicBool::new(false),
        })
    }

    /// The explicit one-shot start: the lifetime latch is spent first,
    /// then ONE serialized executor thread spawns owning the request
    /// mailbox, the proof lane, the single persistence job and the R7
    /// main-job parking. A failed spawn keeps the latch spent — no
    /// respawn, ever.
    ///
    /// The serialized start/stop boundary (WI-954): `terminal_stop`
    /// sets the leaf terminal BEFORE taking the mailbox, and both this
    /// start's publication and that take hold the inner guard, so they
    /// are totally ordered — a leaf already terminal refuses the start
    /// with the latch spent (no mailbox, no actor, no recovery hook
    /// armed), and a mailbox published over an open leaf is
    /// subsequently stoppable, its queued `Stop` observable by a late
    /// actor. No lock inversion: no path takes the inner guard while
    /// holding the leaf, and no callback runs under either.
    pub(crate) fn start(self: &Arc<Self>) -> Result<(), CoordinatorStartRefusal> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Err(CoordinatorStartRefusal::AlreadyStarted);
        }
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let (doorbell, doorbell_rx) = mpsc::sync_channel::<()>(1);
        // The wake hook's sender is cloned BEFORE the doorbell moves into
        // the mailbox; the hook itself is armed ONLY after the publication
        // below succeeds — a start refused on an already-terminal leaf
        // arms nothing (the real handle binds the hook once; a refusal
        // must not spend it as a late permanent side effect). The durable
        // flag makes the ordering loss-free: the hook records the pending
        // fact FIRST and only then makes a best-effort prompt wake, and
        // the actor re-reads the flag on every pass.
        let wake_flag = Arc::clone(&self.recovery_wake_pending);
        let wake_doorbell = doorbell.clone();
        {
            let mut inner = self.lock_inner();
            if self.core.lock().terminal {
                return Err(CoordinatorStartRefusal::TerminalStopped);
            }
            *inner = Some(CoordinatorMailbox {
                queue: Arc::clone(&queue),
                doorbell,
                alive: Arc::clone(&alive),
            });
        }
        // Publication succeeded: a terminal_stop racing from here on
        // stops a REAL actor, so arming the hook now is honest.
        self.effects.arm_recovery_wake(Arc::new(move || {
            wake_flag.store(true, Ordering::Release);
            let _ = wake_doorbell.try_send(());
        }));
        let this = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("close-coordinator".into())
            .spawn(move || {
                let _alive = AliveGuard(alive);
                // The thread's actual end — stop, disconnect or unwind —
                // settles the completion registry (WI-951 correction v2):
                // queued persistence jobs a dead actor will never run
                // detach their waiters here.
                let _executor_end = ExecutorEndGuard(Arc::clone(&this));
                this.serve(queue, doorbell_rx);
            });
        match spawned {
            Ok(_) => Ok(()),
            Err(_) => {
                // The lifetime was spent; the honest state is a cold,
                // never-respawning handle whose handlers answer
                // NotRunning. The inner mailbox goes with it.
                *self.lock_inner() = None;
                Err(CoordinatorStartRefusal::SpawnFailed)
            }
        }
    }

    /// The cache-only current notice read: the leaf's own authority,
    /// one guard, no foreign call. A token is visible only while the
    /// leaf still holds the Notice stage and the retained token — an
    /// external invalidation, a cancel or a terminal latch makes it
    /// absent before any actor wakes.
    pub(crate) fn current_notice(&self) -> Option<NoticeToken> {
        let leaf = self.core.lock();
        if leaf.terminal || !matches!(leaf.stage, Stage::Notice) {
            return None;
        }
        leaf.current_token.map(|token| NoticeToken { token })
    }

    /// The native ask handler: admits the ask at the leaf (Proof1's
    /// absolute budget starts HERE, at admission) and submits the
    /// proof to the serialized executor. Every outcome is truthful —
    /// `Lost` means admitted but unrunnable, so the UI keeps Cancel
    /// and Quit reachable.
    pub(crate) fn ask(&self) -> AskReceipt {
        let now = (self.now)();
        if !self.executor_running() {
            return AskReceipt::NotRunning;
        }
        match self.core.begin_close_ask(ASK_BUDGET, now) {
            AskOutcome::Asked {
                handle, deadline, ..
            } => {
                if self.submit(Signal::Ask { handle, deadline }) {
                    AskReceipt::Submitted
                } else {
                    AskReceipt::Lost
                }
            }
            AskOutcome::Quit(grant) => {
                self.effects.quit(grant);
                AskReceipt::Quit
            }
            AskOutcome::Dead => AskReceipt::Dead,
        }
    }

    /// The Continue handler: the REAL synchronous reservation happens
    /// HERE, before any blocking job is scheduled — only
    /// [`ContinueReceipt::Reserved`] moves the owning guard plus the
    /// stamped handle into the ONE physical persistence job. Duplicate
    /// and Busy submit nothing; stale tokens change nothing.
    pub(crate) fn continue_notice(&self, token: NoticeToken) -> ContinueReceipt {
        if !self.executor_running() {
            return ContinueReceipt::NotRunning;
        }
        match CloseCore::continue_reserve(&self.core, token) {
            ContinueDecision::Reserved {
                reservation,
                handle,
            } => {
                // The completion slot is registered BEFORE the submission,
                // from the reservation's exact identity (WI-951): the reply
                // that observes it can never miss its write. A lost
                // submission detaches its own slot below — the write will
                // not happen and no waiter waits for it in vain.
                let slot = self.register_write_slot(handle.operation(), handle.notice_request());
                if self.submit(Signal::Persist {
                    reservation,
                    handle,
                }) {
                    ContinueReceipt::Reserved
                } else {
                    // Dropping the reservation releases the slot; the
                    // write did not happen and the pipeline stays
                    // retryable.
                    slot.settle(WriteOutcome::Detached);
                    ContinueReceipt::Lost
                }
            }
            ContinueDecision::AlreadyAccepted => ContinueReceipt::AlreadyAccepted,
            ContinueDecision::Busy => ContinueReceipt::Busy,
            ContinueDecision::Quit(grant) => {
                self.effects.quit(grant);
                ContinueReceipt::Quit
            }
            ContinueDecision::Dead => ContinueReceipt::Dead,
        }
    }

    /// The Cancel handler: logical cancellation at the leaf. Before
    /// write admission it prevents the write; after admission it
    /// cannot and must not promise a rollback — the admitted job keeps
    /// its physical guard until its actual disposal, and its
    /// completion is identity-checked `Dead` against the newer state.
    pub(crate) fn cancel(&self, token: NoticeToken) -> bool {
        self.core.cancel_notice(token)
    }

    /// The tray read's cached pending request id (WI-951): the
    /// Notice-stage current token as the wire carries it, `None` when no
    /// notice is pending. Cache only — one guard, no foreign call.
    pub(crate) fn pending_request(&self) -> Option<u32> {
        self.current_notice().map(|token| token.request_id())
    }

    /// The reply surface's nonforgeable conversion (WI-951): a raw wire
    /// request id becomes a token only while the leaf currently retains
    /// it, so a Cancel stays callable for the retained current/expected
    /// token during Persisting — where the stage-gated cached read is
    /// absent — and a stale or foreign id converts to nothing.
    pub(crate) fn notice_for_request(&self, request_id: u32) -> Option<NoticeToken> {
        self.core.retained_notice(request_id)
    }

    /// The reply surface's Continue admission (WI-951): the synchronous
    /// reservation happens exactly as [`Self::continue_notice`] runs it —
    /// before any IO is scheduled — and on `Reserved` the admitted
    /// write's completion slot is already registered, so the reply can
    /// observe the write's actual outcome guard-free. A duplicate
    /// (AlreadyAccepted) observes the SAME outstanding slot; every other
    /// receipt is refused as it stands, with no IO and no wait.
    pub(crate) fn continue_reply(&self, request_id: u32) -> ReplyAdmission {
        let Some(token) = self.notice_for_request(request_id) else {
            return ReplyAdmission::Refused(ContinueReceipt::Dead);
        };
        match self.continue_notice(token) {
            ContinueReceipt::Reserved => match self.reply_slot(request_id) {
                Some(slot) => ReplyAdmission::Admitted(slot),
                // The registration precedes the submission; this arm is
                // unreachable and answers honestly regardless.
                None => ReplyAdmission::Refused(ContinueReceipt::Lost),
            },
            ContinueReceipt::AlreadyAccepted => match self.reply_slot(request_id) {
                Some(slot) => ReplyAdmission::Duplicate(slot),
                None => ReplyAdmission::Refused(ContinueReceipt::AlreadyAccepted),
            },
            other => ReplyAdmission::Refused(other),
        }
    }

    /// The registered completion slot for `request_id`, while its write
    /// is outstanding or its settled outcome is still the registry's
    /// newest entry.
    pub(crate) fn reply_slot(&self, request_id: u32) -> Option<Arc<WriteSlot>> {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|slot| slot.request_id() == request_id)
    }

    /// Registers the admitted write's completion slot as THE registry
    /// entry, from the reservation's exact identity, BEFORE the job is
    /// submitted. An unsettled predecessor cannot exist here (the single
    /// persistence slot is occupied for its whole job), but a detached
    /// or settled one may; settling it first loses nothing.
    fn register_write_slot(&self, op: u64, request_id: Option<u32>) -> Arc<WriteSlot> {
        // A persist reservation always carries its pipeline's minted
        // token; `None` is unreachable here, and the never-minted zero is
        // the honest sentinel that cannot collide with a real request.
        let request_id = request_id.unwrap_or(0);
        let slot = Arc::new(WriteSlot {
            op,
            request_id,
            settled: Mutex::new(None),
            signal: Condvar::new(),
        });
        let mut entry = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = entry.as_ref() {
            previous.settle(WriteOutcome::Detached);
        }
        *entry = Some(Arc::clone(&slot));
        slot
    }

    /// The persist job's disposal record (WI-951): settles THE matching
    /// slot with the write's actual outcome — the physical truth of the
    /// ONE acknowledged write, or the honest `Superseded` when the job's
    /// logical completion was refused. Called outside every leaf guard,
    /// after `finish_write` and before any follow-on proof runs, so a
    /// waiting reply never waits on the hide.
    fn complete_write(&self, handle: &OpHandle, outcome: WriteOutcome) {
        let entry = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = entry.as_ref() {
            if slot.op_matches(handle.operation()) {
                slot.settle(outcome);
            }
        }
    }

    /// Detaches every unsettled completion wait honestly (WI-951): the
    /// one-shot stop, a lost submission or a dropped coordinator means no
    /// outcome is coming from this runtime. A job already settled keeps
    /// its outcome; a job still running keeps its shared slot and still
    /// settles it — first write wins, and a waiter released here has the
    /// truthful `Detached` either way.
    fn detach_writes(&self) {
        let entry = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = entry.as_ref() {
            slot.settle(WriteOutcome::Detached);
        }
    }

    /// The ordinary external-settings invalidation: the same leaf
    /// authority the WI-948 producers use, synchronous, no wake
    /// needed — the cached token is ineligible the instant this
    /// returns.
    pub(crate) fn invalidate_external(&self) -> bool {
        self.core.invalidate_external()
    }

    /// The terminal stop: close admission TERMINALLY (never the
    /// ordinary loss route) and take the executor's mailbox — the
    /// one-shot shutdown. The actor drops any actually owned jobs
    /// guard-free; a queued-but-stuck callback stays physically
    /// occupied; nothing waits and nothing respawns. The leaf is set
    /// terminal BEFORE the mailbox is taken, which is the first half of
    /// the serialized start/stop boundary (WI-954): a start observing
    /// the terminal leaf refuses before publishing; one that published
    /// first is stopped here for real.
    /// The binding seam's identity check (WI-953): whether this
    /// coordinator was built over EXACTLY the given close leaf — pointer
    /// identity, not value equality. The shell's binding refuses a
    /// coordinator over any other core before its binding changes, so a
    /// second close leaf can never be bound silently.
    pub(crate) fn shares_core(&self, leaf: &Arc<CloseCore>) -> bool {
        Arc::ptr_eq(&self.core, leaf)
    }

    pub(crate) fn terminal_stop(&self) {
        self.core.invalidate_terminal_entry();
        // Queued persist jobs will never run: their waiters detach here,
        // honestly (WI-951). A job still running keeps its shared slot
        // and still settles it; a settled one is untouched.
        self.detach_writes();
        let inner = self.lock_inner().take();
        if let Some(mailbox) = inner {
            mailbox
                .queue
                .lock()
                .expect("the signal queue")
                .push_back(Signal::Stop);
            let _ = mailbox.doorbell.try_send(());
        }
    }

    /// The coalesced wake hint, fixture-only: fake-clock tests wake
    /// the SAME clock's executor after advancing it — the real wait is
    /// never a second clock authority. The hint is the Recovery kind:
    /// it revalidates deadlines AND is the held job's legitimate
    /// re-dispatch trigger, exactly like the real recovery hook.
    #[cfg(test)]
    pub(crate) fn test_wake(&self) {
        let inner = self.lock_inner();
        if let Some(mailbox) = inner.as_ref() {
            let _ = mailbox.doorbell.try_send(());
        }
    }

    /// The fixture-only COMPLETION hint was removed with the elapsed
    /// quiet-window proof it supported (five-part correction,
    /// requirement 1: causal service orderings only).

    fn lock_inner(&self) -> MutexGuard<'_, Option<CoordinatorMailbox>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the executor is actually serving: the one-shot lifetime
    /// was started AND its thread has not ended (stop, disconnect or
    /// unwind). A dead executor answers NotRunning truthfully — never a
    /// Lost admission that nothing will ever run.
    fn executor_running(&self) -> bool {
        if !self.started.load(Ordering::Acquire) {
            return false;
        }
        self.lock_inner()
            .as_ref()
            .is_some_and(|mailbox| mailbox.alive.load(Ordering::Acquire))
    }

    /// The bounded submit: push to the queue, ring the doorbell; a
    /// full doorbell is the coalescing (the actor drains the whole
    /// queue on any ring). A newer ask replaces an older queued one —
    /// the leaf has superseded it already. `false` is the truthful
    /// cannot-submit answer.
    fn submit(&self, signal: Signal) -> bool {
        let inner = self.lock_inner();
        let Some(mailbox) = inner.as_ref() else {
            return false;
        };
        if !mailbox.alive.load(Ordering::Acquire) {
            return false;
        }
        {
            let mut queue = mailbox.queue.lock().expect("the signal queue");
            if matches!(signal, Signal::Ask { .. }) {
                queue.retain(|queued| !matches!(queued, Signal::Ask { .. }));
            }
            if queue.len() >= MAILBOX_BOUND {
                return false;
            }
            queue.push_back(signal);
        }
        let _ = mailbox.doorbell.try_send(());
        true
    }

    /// The doorbell sender cloned BEFORE a dispatch, so the dispatched
    /// job never locks the coordinator's inner mutex.
    fn doorbell_sender(&self) -> Option<mpsc::SyncSender<()>> {
        self.lock_inner()
            .as_ref()
            .map(|mailbox| mailbox.doorbell.clone())
    }

    /// The durable completion flag handle for this pass's disposals.
    fn completion_flag_sender(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.completion_wake_pending)
    }

    /// Arms the cfg(test) causal barrier: the actor BLOCKS at its next
    /// pass top — before its drain and fact snapshot — until the
    /// barrier closure returns. Fixture-owned causality only.
    #[cfg(test)]
    pub(crate) fn arm_test_barrier(&self, barrier: Arc<dyn Fn() + Send + Sync>) {
        *self
            .test_barrier
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(barrier);
    }

    /// The observed retained-Busy assignments (cfg(test) causal count).
    #[cfg(test)]
    pub(crate) fn busy_retained(&self) -> usize {
        self.busy_retained.load(Ordering::SeqCst)
    }

    /// The observed returned-ownership parks (cfg(test) causal count).
    #[cfg(test)]
    pub(crate) fn parked_returned(&self) -> usize {
        self.parked_returned.load(Ordering::SeqCst)
    }

    /// Runs the armed cfg(test) barrier, if any: the closure BLOCKS
    /// the actor thread until the fixture releases it.
    #[cfg(test)]
    fn test_barrier_wait(&self) {
        let barrier = self
            .test_barrier
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(barrier) = barrier {
            barrier();
        }
    }

    /// The serialized executor: one loop owning the mailbox, the proof
    /// lane, the single persistence job and the R7 main-job parking.
    /// It parks on the doorbell between deadlines — never a busy spin,
    /// never a UI wait loop, never a duplicate job.
    fn serve(
        self: Arc<Self>,
        queue: Arc<Mutex<VecDeque<Signal>>>,
        doorbell_rx: mpsc::Receiver<()>,
    ) {
        let mut parking = MainParking::new();
        let mut in_flight: Option<OperationWatch> = None;
        let mut busy: Option<(ReadyProof, MainPayload)> = None;
        let mut parked_deadline: Option<Instant> = None;
        // The two wake facts are consumed separately (supervisor
        // correction v1, requirement 1): a Completion fact retries a
        // retained Busy proof; ONLY a Recovery fact change — or the
        // parked job's own stored deadline — may re-dispatch a held
        // job. Neither persists past its consumer, and both are
        // re-read from their durable flags at every pass top.
        let mut wake_completion = false;
        let mut wake_recovery = false;
        'serve: loop {
            let now = (self.now)();
            // Deadline revalidation for the dispatched main job the
            // actor does NOT own: a non-owning observation only — the
            // core's expire admits the one current quit once; logical
            // expiry never claims native completion.
            if let Some(watch) = in_flight {
                let (_, deadline) = watch.parts();
                if now >= deadline {
                    match self.core.expire(watch, now) {
                        ExpiryDecision::Quit(grant) => self.effects.quit(grant),
                        _ => {}
                    }
                    in_flight = None;
                }
            }
            // DRAIN BEFORE THE FACT SNAPSHOT (supervisor correction
            // v4): every queued prompt is consumed here, BEFORE the
            // durable flags are snapshotted — a prompt drained after
            // the snapshot but before blocking could eat the only wake
            // for a fact the snapshot had not yet read. The doorbell is
            // ONLY a prompt; the flags below are authoritative.
            //
            // cfg(test) causal barrier FIRST, at the ACTUAL Busy-
            // retention / pre-drain boundary: when armed, the actor
            // BLOCKS here — after the previous pass retained the Busy
            // proof and before this pass's drain and snapshot — so a
            // fixture can fill the doorbell and dispose queued work
            // while the actor provably cannot consume either.
            #[cfg(test)]
            self.test_barrier_wait();
            while doorbell_rx.try_recv().is_ok() {}
            // THE FACT SNAPSHOT: read AFTER the drain, BEFORE parking.
            // The facts are DURABLE: the recovery hook and every
            // disposal record their fact first and only then ring a
            // prompt, so every interleaving is loss-free: a producer
            // that stored-and-rang before this snapshot is read here;
            // a producer arriving after it either queues a prompt (the
            // wake reaches recv and the next pass re-reads the flags)
            // or its prompt is dropped while the flag stays set — and
            // the parked/next pass re-reads it. No prompt can be eaten
            // after this snapshot without its fact being re-read before
            // the actor can block.
            if self.recovery_wake_pending.swap(false, Ordering::AcqRel) {
                wake_recovery = true;
            }
            if self.completion_wake_pending.swap(false, Ordering::AcqRel) {
                wake_completion = true;
            }
            // A Held job returned through the capacity-one channel:
            // park the SAME job and track its stored deadline — the
            // ownership moved callback → channel → actor, and the
            // parked deadline is the actor's own revalidation bound.
            if let Some(job) = parking.take_returned() {
                parked_deadline = Some(job.deadline());
                parking.give(job);
                #[cfg(test)]
                self.parked_returned.fetch_add(1, Ordering::SeqCst);
            }
            // The parked main job re-dispatches on a wake or on its
            // own stored deadline — same guard, same op, same absolute
            // deadline, never a second copy.
            let held = parking.take_held();
            if let Some(job) = held {
                parked_deadline = None;
                let due = now >= job.deadline();
                if wake_recovery || due {
                    wake_recovery = false;
                    Actor {
                        coord: &self,
                        parking: &mut parking,
                        in_flight: &mut in_flight,
                        busy: &mut busy,
                    }
                    .dispatch_main(job);
                } else {
                    parked_deadline = Some(job.deadline());
                    parking.give(job);
                }
            }
            // A retained Busy proof retries only on a Completion
            // hint: the old job's completion rang the doorbell, and
            // the physical slot authority decides — never a duplicate.
            if wake_completion {
                wake_completion = false;
                if let Some((proof, payload)) = busy.take() {
                    match queue_job(&self.core, proof, payload, (self.now)()) {
                        QueueJob::Queued(job) => Actor {
                            coord: &self,
                            parking: &mut parking,
                            in_flight: &mut in_flight,
                            busy: &mut busy,
                        }
                        .dispatch_main(job),
                        QueueJob::Busy(proof, payload) => busy = Some((proof, payload)),
                        QueueJob::Dead(payload) => drop(payload),
                        QueueJob::Quit(grant, payload) => {
                            drop(payload);
                            self.effects.quit(grant);
                        }
                    }
                }
            }
            // One mailbox signal per pass: the lane is serialized by
            // construction. A queued request is durable in the queue —
            // unlike the hints it never needs a flag.
            let signal = queue.lock().expect("the signal queue").pop_front();
            match signal {
                Some(Signal::Stop) => break 'serve,
                Some(Signal::Ask { handle, deadline }) => {
                    Actor {
                        coord: &self,
                        parking: &mut parking,
                        in_flight: &mut in_flight,
                        busy: &mut busy,
                    }
                    .run_proof(handle, deadline);
                    continue 'serve;
                }
                Some(Signal::Persist {
                    reservation,
                    handle,
                }) => {
                    Actor {
                        coord: &self,
                        parking: &mut parking,
                        in_flight: &mut in_flight,
                        busy: &mut busy,
                    }
                    .run_persist(reservation, handle);
                    continue 'serve;
                }
                None => {}
            }
            // Park until the earliest deadline or the next hint. The
            // wait duration is only a wait; every verdict reads the
            // injected clock. No deadline at all parks blockingly —
            // a human Notice or a blocked persistence carries no
            // wall-time deadline.
            match self.earliest_wait(parked_deadline, &in_flight, &queue, now) {
                Some(wait) => match doorbell_rx.recv_timeout(wait) {
                    // A bare wake: the durable flags read at the pass
                    // top carry whatever fact it stood for.
                    Ok(()) => {}
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break 'serve,
                },
                None => match doorbell_rx.recv() {
                    // The only recv error is the disconnect: every
                    // sender is gone (the one-shot stop or the whole
                    // coordinator dropped).
                    Ok(()) => {}
                    Err(_) => break 'serve,
                },
            }
        }
        // Stop, disconnect or unwind: actually owned jobs drop here,
        // guard-free — each disposal runs the identity-scoped abandon
        // and releases its physical slot. A queued-but-stuck callback
        // keeps its own occupancy; nothing waits for it.
        drop(parking);
        drop(queue);
    }

    /// The real wait until the earliest of: the in-flight watch's
    /// deadline, a parked job's stored deadline, or a queued ask's
    /// deadline — `None` waits indefinitely (a human Notice or a
    /// blocked persistence carries no wall-time deadline).
    fn earliest_wait(
        &self,
        parked_deadline: Option<Instant>,
        in_flight: &Option<OperationWatch>,
        queue: &Mutex<VecDeque<Signal>>,
        now: Instant,
    ) -> Option<Duration> {
        let mut earliest: Option<Instant> = None;
        let mut consider = |deadline: Instant| {
            earliest = Some(match earliest {
                Some(current) if current <= deadline => current,
                _ => deadline,
            });
        };
        if let Some(deadline) = parked_deadline {
            consider(deadline);
        }
        if let Some(watch) = in_flight {
            consider(watch.parts().1);
        }
        if let Ok(queue) = queue.try_lock() {
            for signal in queue.iter() {
                if let Signal::Ask { deadline, .. } = signal {
                    consider(*deadline);
                }
            }
        }
        // An already-overdue deadline is ZERO: the wait returns at
        // once and the loop top revalidates — never a blocking recv on
        // expired work (NOTE-2516 finding 2).
        match earliest {
            Some(deadline) => Some(
                deadline
                    .checked_duration_since(now)
                    .unwrap_or(Duration::ZERO),
            ),
            None => None,
        }
    }
}

/// The payload the sealed R7 job carries: the exact seam-plus-permit
/// pairing the accepted proof earned, so the dispatched main-thread
/// job validates admission against THAT seam — never a re-fetched or
/// cached one. The watch is captured alongside, derived before the
/// dispatch from the job's actual handle.
pub(crate) struct MainPayload {
    pairing: Option<(Arc<dyn NativeSeam>, Permit)>,
}

/// The executor's per-slice working state: the coordinator it serves
/// plus the three single-slot ownership locations it moves work
/// through.
struct Actor<'a> {
    coord: &'a Arc<CloseCoordinator>,
    parking: &'a mut MainParking<MainPayload>,
    in_flight: &'a mut Option<OperationWatch>,
    busy: &'a mut Option<(ReadyProof, MainPayload)>,
}

impl<'a> Actor<'a> {
    /// One proof (Proof1 or the fresh Proof2): `begin_sample` BEFORE
    /// any foreign classification, the bounded proof future and the
    /// fresh fact samples OUTSIDE the guard, `commit_sample` AFTER —
    /// the core revalidates identity, token and the original deadline
    /// there. Notice leaves the token in the leaf; Ready queues the
    /// genuine main job through the sealed factory.
    fn run_proof(&mut self, handle: OpHandle, deadline: Instant) {
        let ticket = match self.coord.core.begin_sample(handle, (self.coord.now)()) {
            SampleStart::Ticket(ticket) => ticket,
            SampleStart::Quit(grant) => {
                self.coord.effects.quit(grant);
                return;
            }
            // Stale, superseded, cancelled or missing work: no reply,
            // no hide, no quit.
            SampleStart::Dead => return,
        };
        let (assessment, pairing) = self.assess(deadline);
        match self
            .coord
            .core
            .commit_sample(ticket, assessment, (self.coord.now)())
        {
            // The notice now awaits its answer: the page hears the
            // payloadless hint outside every guard (WI-951).
            ProofDecision::Notice(_) => self.coord.effects.tray_changed(),
            ProofDecision::Ready(proof) => {
                // The notice is consumed into the hide path: the page
                // hears it (WI-951) before the job queues.
                self.coord.effects.tray_changed();
                let now = (self.coord.now)();
                self.queue_ready(proof, MainPayload { pairing }, now);
            }
            ProofDecision::Quit(grant) => {
                self.coord.effects.tray_changed();
                self.coord.effects.quit(grant)
            }
            ProofDecision::Settled | ProofDecision::Dead => {}
        }
    }

    /// The foreign classification between the two leaf guards: the
    /// bounded future waits inside Proof1's absolute budget, the
    /// site-assigned origin classifies the settlement, and a proved
    /// answer re-validates its permit on the VERY seam that minted it.
    /// Fresh fact samples ride the assessment; nothing is cached.
    fn assess(
        &self,
        deadline: Instant,
    ) -> (ProofAssessment, Option<(Arc<dyn NativeSeam>, Permit)>) {
        let now = (self.coord.now)();
        if now >= deadline {
            // The commit's own deadline rule admits the current quit
            // once; nothing was classified and nothing is fabricated.
            return (ProofAssessment::Superseded, None);
        }
        let Some(future) = self.coord.effects.fresh_close_check(deadline - now) else {
            // ABSENT CURRENT SEAM: no check could ever run for this
            // still-current ask. The ask's own current refusal is the
            // exact decision — commit_sample maps it through the
            // one-shot latch to the actual QuitGrant — and the stale
            // identity would still be `Dead` there with no effect. No
            // Superseded producer provenance is invented here: nothing
            // replaced this ask.
            return (ProofAssessment::CurrentRefusal, None);
        };
        let paired = match wait_bounded(future, deadline, self.coord.now.as_ref()) {
            Some(paired) => paired,
            None => {
                // The absolute budget passed before the future
                // resolved: the commit's own deadline rule admits the
                // current quit once; nothing was classified.
                return (ProofAssessment::Superseded, None);
            }
        };
        let Some(PairedCheck { check, seam }) = paired else {
            // The seam produced no check for this current ask: the same
            // current refusal as an absent seam — through the actual
            // QuitGrant — with no invented replacement provenance.
            return (ProofAssessment::CurrentRefusal, None);
        };
        let permit = check.permit;
        let assessment = match check.origin {
            CheckOrigin::Superseded => ProofAssessment::Superseded,
            CheckOrigin::Current => match (check.fact, &permit) {
                (ProofFact::Proved, Some(permit)) => ProofAssessment::Proved {
                    admits: seam.admits(permit),
                    enabled: self.coord.effects.settings().enabled,
                    live: self.coord.effects.owner_live(),
                    quitting: self.coord.effects.shell_quitting(),
                    notice_seen: self.coord.effects.settings().notice_seen,
                },
                // A current negative, unknown, or a proved answer that
                // delivered no permit: this check's own current
                // refusal.
                _ => ProofAssessment::CurrentRefusal,
            },
        };
        (assessment, permit.map(|permit| (seam, permit)))
    }

    /// The single persistence job: `begin_write` admits at THIS
    /// commit, before the blocking IO; the real settings
    /// acknowledgement runs off the main thread with no leaf, handle
    /// or root guard held across it; `finish_write` maps the outcome —
    /// failure to the SAME-token Notice (retryable), success to a NEW
    /// fresh Proof2 budget. A logical cancellation committed meanwhile
    /// makes the completion an identity-checked `Dead` that claims no
    /// rollback and leaves newer state untouched. The owning guard
    /// releases only at this job's actual disposal.
    fn run_persist(&mut self, reservation: PersistReservation, handle: OpHandle) {
        // The reservation owns the physical slot for this whole job and
        // releases it exactly at this job's actual disposal — this
        // function's exit, unwind included. It is deliberately OUTSIDE
        // the unwind-tracked settle scope below: a panicking effect
        // unwinds through THIS frame, the guard drops, the slot releases,
        // and only the waiter's settlement is rescued from the unwind.
        let _job_guard = reservation;
        match self.coord.core.begin_write(&handle) {
            WriteAdmission::Admitted => {
                // Unwind-tracked settle scope (WI-951 correction v2): a
                // panic in the acknowledgement or the completion commit
                // can no longer skip the waiting reply's settlement. The
                // Err arm records the honest `Detached` — no outcome is
                // knowable, so nothing is claimed: not Failed, not
                // Succeeded, no rollback — and the panic then resumes
                // unmasked, ending the executor thread exactly as before
                // (no retrying writer, no revival, no second thread; the
                // thread's own end guard detaches every queued observer).
                let decided = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let result = self.coord.effects.acknowledge_notice();
                    self.coord
                        .core
                        .finish_write(&handle, result, (self.coord.now)())
                }));
                let decision = match decided {
                    Ok(decision) => decision,
                    Err(payload) => {
                        self.coord.complete_write(&handle, WriteOutcome::Detached);
                        std::panic::resume_unwind(payload);
                    }
                };
                // The write settled here, whatever the logical continuation:
                // the waiting reply observes the PHYSICAL truth first —
                // never the hide — and a completion the leaf refused
                // (cancelled, invalidated, terminal) settles as the honest
                // Superseded that claims no rollback and no success (WI-951).
                // The decision pins the physical result exactly: Proof2 and
                // the caused-exhaustion quit grow only from a Succeeded
                // write, the same-token Notice only from a Failed one.
                let outcome = match &decision {
                    WriteDecision::Proof2 { .. } | WriteDecision::Quit(_) => {
                        WriteOutcome::Succeeded
                    }
                    WriteDecision::Notice(_) => WriteOutcome::Failed,
                    WriteDecision::NotAdmitted | WriteDecision::Dead => WriteOutcome::Superseded,
                };
                self.coord.complete_write(&handle, outcome);
                match decision {
                    WriteDecision::Proof2 { handle, deadline } => {
                        self.run_proof(handle, deadline);
                    }
                    // The same-token Notice is retryable: the page hears
                    // the failed write twice — the reply's own error and
                    // the payloadless hint (WI-951).
                    WriteDecision::Notice(_) => self.coord.effects.tray_changed(),
                    WriteDecision::Quit(grant) => {
                        self.coord.effects.tray_changed();
                        self.coord.effects.quit(grant)
                    }
                    WriteDecision::NotAdmitted | WriteDecision::Dead => {}
                }
            }
            // Invalidated between the reservation and this commit: no
            // IO, the guard drops honestly with the job, and the waiting
            // reply learns the request was no longer current (WI-951).
            WriteAdmission::Duplicate | WriteAdmission::Dead => {
                self.coord.complete_write(&handle, WriteOutcome::Superseded);
            }
        }
    }

    /// The genuine Ready proof queues through the SEALED factory. Busy
    /// retains the sole proof plus payload for a wake-driven retry
    /// after the old job's actual drop; Dead drops the payload; Quit
    /// consumes the causal grant.
    fn queue_ready(&mut self, proof: ReadyProof, payload: MainPayload, now: Instant) {
        match queue_job(&self.coord.core, proof, payload, now) {
            QueueJob::Queued(job) => self.dispatch_main(job),
            QueueJob::Busy(proof, payload) => {
                *self.busy = Some((proof, payload));
                #[cfg(test)]
                self.coord.busy_retained.fetch_add(1, Ordering::SeqCst);
            }
            QueueJob::Dead(payload) => drop(payload),
            QueueJob::Quit(grant, payload) => {
                drop(payload);
                self.coord.effects.quit(grant);
            }
        }
    }

    /// Dispatches ONE main job: the watch derives from the job's
    /// actual handle BEFORE the dispatch; the callback owns the job,
    /// samples the fresh paired admission and facts guard-free,
    /// commits once, and on Held moves the SAME job into the
    /// capacity-one return channel and returns immediately. The
    /// completion hint follows DISPOSAL in every path — never the
    /// other way round (supervisor blocker bf289039/GOTCHA-758): a
    /// hint that rang before the owning drop could awaken a Busy
    /// successor while the physical reservation was still held, with
    /// no later release notification. A refused dispatch drops the
    /// unaccepted closure — the honest guard-free disposal — and its
    /// completion hint still rings, because that disposal too frees
    /// nothing but must let a successor retry.
    fn dispatch_main(&mut self, job: MainJob<MainPayload>) {
        let doorbell = self.coord.doorbell_sender();
        let completion_flag = self.coord.completion_flag_sender();
        let Some(watch) = self.coord.core.operation_watch(job.handle()) else {
            // The record vanished between the queue and here (a
            // concurrent invalidation/supersession): the honest
            // disposal FIRST — abandon, payload, reservation, slot —
            // then the DURABLE completion notification, so a retained
            // Busy successor learns the slot freed even if the prompt
            // wake is coalesced away.
            drop(job);
            completion_flag.store(true, Ordering::Release);
            ring(&doorbell);
            return;
        };
        let return_tx = self.parking.return_sender();
        let effects = Arc::clone(&self.coord.effects);
        let core = Arc::clone(&self.coord.core);
        let now = Arc::clone(&self.coord.now);
        let hint_doorbell = doorbell.clone();
        let completion_flag = self.coord.completion_flag_sender();
        let hint_flag = completion_flag.clone();
        let job_fn = move || {
            // The decision scope is unwind-tracked: a panicking effect
            // unwinds THROUGH the job's own drop (payload, the
            // identity-scoped abandon, the owning reservation — the
            // physical slot releases), the completion hint STILL
            // follows that disposal, and only then the panic resumes
            // honestly, unmasked. No disposal path — hide, quit,
            // settle, dead, held return, refusal or unwind — leaves a
            // retained Busy successor without a release notification
            // (requirement 2 of the five-part correction).
            let decision = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let pairing = job.payload().pairing.as_ref();
                let samples = MainSamples {
                    admits: pairing
                        .map(|(seam, permit)| seam.admits(permit))
                        .unwrap_or(false),
                    enabled: effects.settings().enabled,
                    live: effects.owner_live(),
                    quitting: effects.shell_quitting(),
                    recovery_pending: effects.recovery_pending(),
                };
                match core.main_commit(watch, samples, now()) {
                    MainDecision::Hide => {
                        // A failed hide keeps recovery reachable through
                        // the actual handle; the honest outcome stands.
                        if effects.hide().is_err() {
                            effects.request_recovery();
                        }
                    }
                    MainDecision::Quit(grant) => effects.quit(grant),
                    MainDecision::Held => match try_return(&return_tx, job) {
                        ReturnSend::Returned => {}
                        // The actor side is gone or already occupied: the
                        // actual job comes home for guard-free disposal.
                        ReturnSend::Full(job) | ReturnSend::Disconnected(job) => drop(job),
                    },
                    MainDecision::Settled | MainDecision::Dead => {}
                }
            }));
            // The scope above has ENDED — by completion, refusal or
            // unwind: for every disposal outcome the payload, the
            // abandon and the owning reservation have all dropped — the
            // physical slot is already released when this notification
            // records, so a Busy successor awakened by it can never
            // observe stale occupancy. For a Held return nothing was
            // disposed (the ownership moved into the channel) and this
            // notification only asks the actor to park the job — it
            // can never re-dispatch one. The fact is DURABLE: the flag
            // survives a doorbell coalesced away by an unconsumed
            // recovery hint (supervisor correction v2).
            hint_flag.store(true, Ordering::Release);
            ring(&hint_doorbell);
            if let Err(payload) = decision {
                std::panic::resume_unwind(payload);
            }
        };
        match self.coord.effects.dispatch_main(Box::new(job_fn)) {
            Ok(()) => *self.in_flight = Some(watch),
            // The closure — and the job it owns — dropped in the
            // caller frame: the refusal disposal happened, so the
            // DURABLE completion notification still follows it and a
            // retained Busy successor learns the slot freed even if
            // the prompt wake is coalesced away.
            Err(_) => {
                completion_flag.store(true, Ordering::Release);
                ring(&doorbell);
            }
        }
    }
}

/// Rings the doorbell wake, if the mailbox still exists.
fn ring(hint: &Option<mpsc::SyncSender<()>>) {
    let _ = hint.as_ref().map(|tx| tx.try_send(()));
}

/// Waits for one bounded future until the injected clock's deadline.
/// The parks are only waits — each wakes on the future's own waker or
/// after one bounded slice to re-observe the SAME injected clock. The
/// verdict (deadline passed) is the clock's alone; an unfinished
/// future is abandoned, never forced to completion.
fn wait_bounded<T>(
    mut future: Pin<Box<dyn Future<Output = T> + Send>>,
    deadline: Instant,
    now: &(dyn Fn() -> Instant + Send + Sync),
) -> Option<T> {
    struct ThreadWaker(thread::Thread);

    impl std::task::Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return Some(value);
        }
        let current = now();
        if current >= deadline {
            return None;
        }
        let remaining = deadline - current;
        thread::park_timeout(remaining.min(WAIT_SLICE));
    }
}

#[cfg(test)]
#[path = "close_runtime_tests.rs"]
mod tests;
