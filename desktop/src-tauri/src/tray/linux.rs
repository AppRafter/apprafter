// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Shell-facing serialized KSNI controller (WI-915, ADR 0073):
//! [`LinuxController`], the concrete `Arc<dyn NativeSeam>` the Shell
//! injects with no Shell generics, over the shared state in
//! [`super::linux_core`], the serialized worker in
//! [`super::linux_worker`] and the accepted-siblings bridge in
//! [`super::linux_native`].
//!
//! The Shell-visible shape is the supervisor-corrected one.
//! Construction is PURE — no thread, no bus, no probe, no service — and
//! [`LinuxController::start`] is the explicit one-shot activation with a
//! one-start guard that schedules one bounded, eligibility-checked
//! initialization on the worker: under confirmed Primary with a
//! presentation the startup runs by itself, while `PrimaryPending` and
//! `SecondInstance` still put nothing on the bus. A later presentation
//! deposit enables a still-unstarted startup. Every close request
//! carries an ABSOLUTE deadline stamped at creation: the caller's wait
//! and the worker's queue wait, setup and proof all share that one
//! instant, and a future that reaches it marks its slot cancelled — an
//! expired, cancelled or superseded result can never promote
//! capability, and a newer unrelated proof is never damaged by an old
//! cancellation. The cancellation guard is owned from FUTURE CREATION,
//! not first poll: dropping the returned future before or after any
//! poll cancels the already-enqueued request. Immediate validation
//! (`admits`) re-checks the worker's and the watch's liveness under one
//! lock at a time; the worker's own terminal record invalidates the
//! cached capability and settles pending asks autonomously, before any
//! Shell query and before the slow bounded cleanup.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use apprafter_desktop_ipc::TrayCapability;
use futures_lite::future::poll_fn;

use crate::tray::contract::{ActionSink, LossSink, Presentation};
use crate::tray::policy::{NativeSeam, Ownership, Permit, ProofFact};
use crate::tray::policy_seam::CheckOrigin;

#[cfg(test)]
pub(crate) use crate::tray::linux_core::{
    refused_fact, CONNECT_BUDGET, LIVENESS_SLICE, MONITOR_STOP_BOUND, RETRY_BASE, RETRY_CAP, TICK,
    WORDS_ITEM_MOVED,
};
pub(crate) use crate::tray::linux_core::{
    CloseCheck, CloseRequest, CloseSlot, Core, Mailbox, Shared, WorkerCell, WorkerState,
    WorkerTerminal, CHECK_CAP, WAKE_CHECK, WAKE_CLOSE, WAKE_STOP, WAKE_UPDATE, WORDS_CHECK_TIMEOUT,
    WORDS_SUPERSEDED, WORDS_WORKER_GONE,
};
pub(crate) use crate::tray::linux_native::NativeFace;
#[cfg(test)]
pub(crate) use crate::tray::linux_native::Observer;
#[cfg(test)]
pub(crate) use crate::tray::linux_native::{bounded_watch, Face, Timed};
pub(crate) use crate::tray::linux_worker::serve;
#[cfg(test)]
pub(crate) use crate::tray::probe::PROBE_TIMEOUT;
/// The Shell-facing serialized controller: one `Arc<dyn NativeSeam>` for
/// the Shell, one explicit one-shot start, one worker thread for every
/// native ask.
pub struct LinuxController {
    pub(crate) shared: Arc<Shared>,
}

impl LinuxController {
    /// Builds the controller over its explicit inputs — the confirmed
    /// (or pending) ownership, the optional first owned presentation,
    /// the tray menu's send-and-return sink and the hidden-window reveal
    /// hook. PURE: no thread, no bus, no probe, no service. Native work
    /// waits for [`LinuxController::start`] and the Primary gate.
    pub fn new(
        ownership: Ownership,
        initial: Option<Presentation>,
        sink: ActionSink,
        reveal: Option<LossSink>,
    ) -> Arc<Self> {
        Self::new_with_external_loss(ownership, initial, sink, reveal, None)
    }

    /// The same construction with the construction-time external-loss
    /// hook (WI-948 B1): the one callee every native loss and terminal
    /// producer drives into the close admission leaf, distinct from the
    /// recovery-reveal sink. The hook is installed HERE — before
    /// publication and before [`LinuxController::start`] — and is never
    /// rebound afterwards; no post-start rebinding and no native
    /// factory activation exist. PURE: no thread, no bus, no probe, no
    /// service.
    pub(crate) fn new_with_external_loss(
        ownership: Ownership,
        initial: Option<Presentation>,
        sink: ActionSink,
        reveal: Option<LossSink>,
        external_loss: Option<LossSink>,
    ) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new(Shared {
                core: Arc::new(Core::new_with_external_loss(
                    ownership,
                    initial,
                    sink,
                    reveal,
                    external_loss,
                )),
                mailbox: Arc::new(Mailbox::new()),
                worker: WorkerCell::default(),
            }),
        })
    }

    /// The explicit one-shot activation: spawns the serialized worker
    /// AND schedules one bounded, eligibility-checked initialization on
    /// it — under confirmed Primary with a presentation the startup runs
    /// by itself; `PrimaryPending`/`SecondInstance` still ask for
    /// nothing. A second call is refused; a stopped controller cannot
    /// start; a failed spawn is reported through [`WorkerState`].
    pub fn start(&self) -> Result<(), &'static str> {
        if !self.shared.worker.claim_start() {
            return Err("the tray controller was already started");
        }
        if self.shared.core.halted() {
            return Err("the tray controller was stopped");
        }
        let shared = Arc::clone(&self.shared);
        let thread = thread::Builder::new()
            .name("tray-controller".into())
            .spawn(move || serve(shared, NativeFace::new()))
            .map_err(|failure| {
                let _ = failure;
                self.record_failed_start();
                "the tray controller's worker could not start"
            })?;
        self.shared.worker.set_thread(thread);
        Ok(())
    }

    /// The post-publication failed-start terminal producer (WI-948 B4):
    /// records the worker cell's honest failed-start state, invalidates
    /// native availability and notifies the external loss exactly once
    /// (the terminal latch deduplicates), with no worker execution —
    /// the one start stays spent and nothing respawns.
    pub(crate) fn record_failed_start(&self) {
        self.shared.worker.record_failed_start();
        self.shared.core.notify_terminal_loss();
    }

    /// The worker's own terminal state — reported, never inferred from
    /// capability words. A dead worker invalidates capability and every
    /// permit at the next Shell read (the worker's terminal path already
    /// invalidated autonomously).
    pub fn worker_state(&self) -> WorkerState {
        self.shared.worker.state()
    }

    /// Confirms (or revokes) the ownership. Any change invalidates the
    /// era; the Primary gate decides whether the worker ever asks the
    /// bus for anything, and a post-activation revocation makes the
    /// worker clean the existing service up bounded — never spawn
    /// again. A genuine ownership loss (was Primary, no longer) is a
    /// native loss producer (WI-948): the close admission is
    /// invalidated synchronously through the external hook BEFORE the
    /// recovery re-check is queued, outside every guard.
    pub fn set_ownership(&self, ownership: Ownership) {
        let was = self.shared.core.ownership();
        {
            let mut policy = self.shared.core.policy_lock();
            policy.set_ownership(ownership);
        }
        if was == Ownership::Primary && ownership != Ownership::Primary {
            self.shared.core.notify_external_loss();
        }
        self.shared.mailbox.wake(WAKE_CHECK);
    }

    /// The worker liveness gate: an unexpectedly dead worker
    /// invalidates the cached capability and every permit right here —
    /// latched (WI-948 B3): the FIRST discovery of the terminal state
    /// invalidates availability and notifies the external loss once,
    /// every later gate observes the recorded state and mints nothing.
    /// Quick locks only — never a native await.
    fn worker_gate(&self) -> bool {
        if self.shared.worker.state() == WorkerState::Ended(WorkerTerminal::UnexpectedExit) {
            self.shared.core.notify_terminal_loss();
            self.shared.core.drain_reveal();
            return false;
        }
        true
    }

    /// One non-blocking nudge into the coalesced mailbox.
    fn wake(&self, bits: u8) {
        self.shared.mailbox.wake(bits);
    }
}

impl NativeSeam for LinuxController {
    fn set_presentation(&self, presentation: Presentation) {
        self.shared.core.deposit(presentation);
        // A presentation may be the missing readiness for a still
        // unstarted startup: wake both the update ask and the
        // eligibility-checked check ask.
        self.shared.mailbox.wake(WAKE_UPDATE | WAKE_CHECK);
    }

    fn cached_capability(&self) -> TrayCapability {
        // Liveness before the cache's word: a silently dead watch is
        // invalidated and its recovery nudged; a dead worker's terminal
        // discovery is latched (WI-948 B3) — the first discovery
        // invalidates and notifies once, later getters only observe the
        // recorded state.
        if self.shared.worker.state() == WorkerState::Ended(WorkerTerminal::UnexpectedExit) {
            self.shared.core.notify_terminal_loss();
        } else if self.shared.core.observer_installed_and_dead() {
            self.shared.core.guard_tick();
            self.shared.mailbox.wake(WAKE_CHECK);
        }
        self.shared.core.drain_reveal();
        self.shared.core.capability()
    }

    fn fresh_close_check(
        &self,
        budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        // The ticket is minted first: the policy's own gate answers
        // ineligible requests with their fixed words at once.
        let ticket = match self.shared.core.mint_close() {
            Ok(ticket) => ticket,
            // The policy gate's own refusal, answered at once: this
            // check's current settlement.
            Err(fact) => {
                return Box::pin(std::future::ready(CloseCheck {
                    fact,
                    permit: None,
                    origin: CheckOrigin::Current,
                }))
            }
        };
        // A dead worker can never carry a minted ticket to the bus: the
        // ticket is consumed honestly and the refusal is final. The
        // terminal discovery is latched (WI-948 B3): the first
        // discoverer invalidates availability and notifies the external
        // loss once; this check's own negative NEVER self-invalidates
        // its close pipeline a second time.
        if self.shared.worker.state() == WorkerState::Ended(WorkerTerminal::UnexpectedExit) {
            self.shared.core.notify_terminal_loss();
            let answer = self.shared.core.apply_proof(
                ticket,
                ProofFact::Unknown {
                    reason: WORDS_WORKER_GONE,
                },
            );
            return Box::pin(std::future::ready(CloseCheck {
                fact: ProofFact::Unknown {
                    reason: WORDS_WORKER_GONE,
                },
                permit: answer.permit,
                // The dead worker's refusal is THIS check's settlement:
                // current even though the policy rejected the folded
                // ticket whole (the era moved first).
                origin: CheckOrigin::Current,
            }));
        }
        let slot = CloseSlot::new();
        // The ABSOLUTE deadline is stamped HERE, at request creation: the
        // queue wait, the setup and the proof share this one instant —
        // never a fresh duration measured from the worker's turn.
        let deadline = Instant::now() + budget.min(CHECK_CAP);
        // At most ONE pending close request: the older one is explicitly
        // superseded — its future resolves at once with the refusal, and
        // the policy refuses its ticket at the next fold.
        if let Some(old) = self.shared.mailbox.offer_close(CloseRequest {
            ticket,
            deadline,
            slot: Arc::clone(&slot),
        }) {
            old.slot.post(CloseCheck {
                fact: ProofFact::Unknown {
                    reason: WORDS_SUPERSEDED,
                },
                permit: None,
                // This answer settles the REPLACED request, not the
                // newer one now pending.
                origin: CheckOrigin::Superseded,
            });
        }
        self.wake(WAKE_CLOSE);
        let guard = CancelGuard {
            slot: Arc::clone(&slot),
            defused: false,
        };
        Box::pin(cancelable_close(guard, slot, deadline))
    }

    fn admits(&self, permit: &Permit) -> bool {
        // Immediate validation, no native await: worker gate, then the
        // core's policy-and-watch gate (one lock at a time inside), then
        // the reveal drain and the re-arm nudge with every lock dropped.
        if !self.worker_gate() {
            return false;
        }
        let admitted = self.shared.core.admits(permit);
        if !admitted {
            self.shared.core.drain_reveal();
            self.shared.mailbox.wake(WAKE_CHECK);
        }
        admitted
    }

    fn stop_request(&self) {
        // The immediate stop truth first, then the terminal policy stop,
        // the latched stop notification (WI-948 B3: the FIRST stop
        // request drives the external close admission hook once, mark
        // before invoke, outside every guard), the reveal drain and the
        // coalesced cleanup ask. Returns at once; the bounded
        // best-effort cleanup runs on the worker and certifies nothing.
        self.shared.core.halt();
        self.shared.core.stop();
        self.shared.core.notify_stop_loss();
        self.shared.core.drain_reveal();
        self.wake(WAKE_STOP);
    }
}

impl Drop for LinuxController {
    fn drop(&mut self) {
        // Best effort: the same immediate-stop path, detached. Teardown
        // is never certified, nothing respawns.
        self.shared.core.halt();
        self.shared.mailbox.wake(WAKE_STOP);
    }
}

/// Owns the request's cancellation from FUTURE CREATION, not first
/// poll: the guard is constructed when the returned future is built and
/// moved into it, so dropping the future — unpolled or mid-wait —
/// cancels the already-enqueued request. Normal completion defuses it.
pub(crate) struct CancelGuard {
    slot: Arc<CloseSlot>,
    defused: bool,
}

impl CancelGuard {
    fn defuse(&mut self) {
        self.defused = true;
    }
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if !self.defused {
            self.slot.cancel();
        }
    }
}

/// The close future the Shell awaits: the wait ends exactly at the
/// request's absolute deadline; reaching it CANCELS the slot first, so
/// a result the worker produces afterwards is folded as an honest
/// refusal — a late or expired result can never restore availability or
/// surface a permit. The first poll never blocks.
pub(crate) async fn cancelable_close(
    mut guard: CancelGuard,
    slot: Arc<CloseSlot>,
    deadline: Instant,
) -> CloseCheck {
    // The guard is an ARGUMENT of the async fn: the future's state owns
    // it from creation, so an unpolled drop runs its Drop and cancels
    // the already-enqueued request.
    let wait = poll_fn(|context: &mut std::task::Context<'_>| {
        if let Some(check) = slot.take_answer() {
            return std::task::Poll::Ready(check);
        }
        slot.set_waker(context.waker().clone());
        // The answer may have raced the waker registration.
        if let Some(check) = slot.take_answer() {
            return std::task::Poll::Ready(check);
        }
        std::task::Poll::Pending
    });
    let timed_out = async {
        async_io::Timer::after(deadline.saturating_duration_since(Instant::now())).await;
        // The deadline reached: cancel FIRST, so any result the worker
        // still produces afterwards is refused, never applied as Proved.
        slot.cancel();
        CloseCheck {
            fact: ProofFact::Unknown {
                reason: WORDS_CHECK_TIMEOUT,
            },
            permit: None,
            // The deadline is this check's own settlement — a timeout,
            // not a caller cancellation, and current for that.
            origin: CheckOrigin::Current,
        }
    };
    let check = futures_lite::future::or(wait, timed_out).await;
    guard.defuse();
    check
}

#[cfg(test)]
#[path = "linux_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "linux_loss_tests.rs"]
mod loss_tests;
