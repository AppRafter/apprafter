// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The controller worker's serialized IO driver and control scheduling
//! (WI-915, ADR 0073). One thread, one writer: every native ask of the
//! accepted [`Face`] runs here, raced whole against its budget in fixed
//! liveness slices ([`bounded_watch`]) so a silently dead watch — or the
//! owner's stop or revocation — is observed DURING busy IO with a
//! defined bound, not only when the queue is idle. Work arrives as
//! coalesced one-bit wakeups over owned latest-state slots; the run
//! itself schedules one bounded, eligibility-checked initialization, so
//! explicit start plus confirmed Primary plus a presentation IS the
//! startup — and a later presentation enables a still-unstarted one.
//! Every loop turn re-checks the control gate, and EVERY awaited setup
//! is re-gated before the next operation: queued work behind a stop or
//! revocation performs no native asks, a revocation after activation
//! cleans the existing service up bounded, and the one spent attempt
//! never respawns. A close request carries its creation-stamped
//! ABSOLUTE deadline: the worker races only its REMAINING budget — the
//! queue wait and setup are inside, not outside, the caller's bound —
//!

use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::linux_core::{
    Core, Mailbox, Shared, WorkerTerminal, CHECK_CAP, CONNECT_BUDGET, LIVENESS_SLICE,
    MONITOR_STOP_BOUND, RETRY_BASE, RETRY_CAP, TICK, WAKE_CHECK, WAKE_CLOSE, WAKE_STOP,
    WAKE_UPDATE, WORDS_CANCELLED, WORDS_CHECK_TIMEOUT, WORDS_ITEM_MOVED,
};
use crate::tray::contract::LossSink;
use crate::tray::linux_core::{CloseCheck, CloseSlot};
use crate::tray::linux_native::{bounded_watch, Face, Timed, WORDS_NO_BUS};
use crate::tray::monitor::{Demand, EventSink};
use crate::tray::native_io::{
    ProofOutcome, SpawnOutcome, UpdateOutcome, SHUTDOWN_BUDGET, SPAWN_BUDGET, UPDATE_BUDGET,
};
use crate::tray::policy::{
    Ownership, PreflightFact, ProofFact, ProofReply, Spawn, SpawnPermit, Ticket,
};
use crate::tray::policy_seam::CheckOrigin;
use crate::tray::probe::PROBE_TIMEOUT;

/// The serialized worker's own provenance word for an applied
/// settlement: an accepted answer IS the check's settlement (`Current`),
/// while a whole-rejected one — superseded ticket, replayed sequence,
/// era moved — describes a request the policy no longer owns
/// (`Superseded`). This rule is scoped to these apply_proof settlement
/// posts; the controller's own gate, dead-worker, timeout and terminal
/// settlements in [`super::linux`] and [`serve`](fn@serve) keep their
/// own site words and are never routed through here.
pub(crate) fn settlement_origin(answer: &ProofReply) -> CheckOrigin {
    if answer.accepted {
        CheckOrigin::Current
    } else {
        CheckOrigin::Superseded
    }
}

/// Post-spawn re-proof retry cadence after a watcher appearance or replacement
/// when `ksni` has not finished re-registering yet (never respawns `ksni`).
pub(crate) const REPROOF_BASE: Duration = Duration::from_millis(100);
pub(crate) const REPROOF_MAX_ROUNDS: u32 = 6;

/// The worker's state over the shared core and mailbox; the face is
/// borrowed for each sweep so a panic cannot strand it. The fixtures
/// construct and drive the same steps the thread runs.
pub(crate) struct RunState {
    pub(crate) core: Arc<Core>,
    pub(crate) mailbox: Arc<Mailbox>,
    pub(crate) retry: Option<(Instant, u32)>,
    /// Bounded post-spawn re-proof backoff `(next_due, rounds_used)`.
    /// When `next_due` is `None`, no retry is armed, while `rounds_used`
    /// remembers progress until a proof succeeds or a fresh monitor event lands.
    pub(crate) reproof_retry: Option<(Option<Instant>, u32)>,
    /// The initialization sweep: explicit start schedules exactly one
    /// eligibility-checked check, so confirmed Primary plus a
    /// presentation starts the lifecycle without any external wake.
    pub(crate) initialized: bool,
}

impl RunState {
    /// The control gate: the immediate stop truth and the Primary
    /// ownership, re-checked at every boundary and after every await.
    pub(crate) fn guarded(&self) -> bool {
        !self.core.halted() && self.core.ownership() == Ownership::Primary
    }

    /// One sweep of the coalesced work: at most one update, one check
    /// and one close per drain, each bounded, each behind the gate.
    pub(crate) fn run(&mut self, face: &mut impl Face) -> WorkerTerminal {
        loop {
            if self.core.halted() {
                return WorkerTerminal::Stopped;
            }
            if self.core.ownership() != Ownership::Primary && self.core.is_active() {
                // A revocation AFTER activation ends the run: the bounded
                // cleanup of the existing service follows in `serve`, and
                // the one spent attempt never spawns again.
                return WorkerTerminal::Revoked;
            }
            // A never-activated controller under `PrimaryPending` (or a
            // pre-activation `SecondInstance`) simply keeps waiting: the
            // gate keeps every native ask off, and a later confirmation
            // of Primary may still activate it.
            if !self.initialized {
                self.initialized = true;
                // Explicit start schedules exactly ONE bounded,
                // eligibility-checked initialization.
                self.check(face);
            }
            self.observe(face);
            let flags = self.mailbox.take_flags();
            if flags & WAKE_UPDATE != 0 {
                self.update_face(face);
            }
            if flags & WAKE_CHECK != 0 {
                if self.core.has_refresh_pending() {
                    // A fresh monitor event (e.g. watcher replacement) gets a full retry budget.
                    self.reproof_retry = None;
                }
                self.check(face);
            }
            if flags & WAKE_CLOSE != 0 {
                self.close(face);
            }
            if flags & WAKE_STOP != 0 {
                return WorkerTerminal::Stopped;
            }
            // The idle bound: a coalesced wakeup, the next re-proof deadline, or the control tick.
            let wait_bound = match self.reproof_retry {
                Some((Some(due), _)) => due.saturating_duration_since(Instant::now()).min(TICK),
                _ => TICK,
            };
            self.mailbox.wait(wait_bound);
        }
    }

    /// Idle-time observation: a watch that silently died is taken BY
    /// IDENTITY at observation (the removed watch destroyed outside
    /// every guard), the era invalidated, the external close admission
    /// notified guard-free, the recheck armed, the reveal delivered,
    /// and the pre-spawn retry clock runs its bounded course. Only the
    /// actual take reports the silent death; the close admission is
    /// invalidated synchronously BEFORE the recovery refresh is armed.
    pub(crate) fn observe(&mut self, face: &mut impl Face) {
        if let Some(dead) = self.core.take_dead_observer() {
            self.core.invalidate();
            drop(dead);
            self.core.notify_external_loss();
            self.core.request_refresh();
        }
        self.core.drain_reveal();
        if self.retry_due() {
            self.check(face);
        }
        if self.reproof_retry_due() {
            self.core.request_refresh();
            self.check(face);
        }
    }

    /// The coalesced availability ask: presentation readiness first (a
    /// no-presentation startup spends nothing), then connect, then the
    /// gate AFTER the awaited connect, then the watch — installed before
    /// ANY verdict is trusted, and re-gated after its install — then the
    /// one startup attempt, then at most one fresh proof.
    pub(crate) fn check(&mut self, face: &mut impl Face) {
        if !self.guarded() {
            return;
        }
        if self.core.spawn_state() == Spawn::NotAttempted && self.core.latest_is_none() {
            self.arm_retry();
            return;
        }
        if !self.ensure_connected(face) {
            self.honest_preflight(WORDS_NO_BUS);
            self.arm_retry();
            return;
        }
        // The connect was awaited: re-gate before anything else starts.
        if !self.guarded() {
            return;
        }
        self.core.mark_active();
        if self.ensure_observer(face).is_some() {
            self.arm_retry();
            return;
        }
        // The watch install was awaited: re-gate before the startup.
        if !self.guarded() {
            return;
        }
        let spawning = self.core.spawn_state() == Spawn::NotAttempted;
        if spawning {
            self.startup(face);
        }
        if let Some(ticket) = self.core.take_refresh_ticket() {
            self.prove(face, ticket, None, PROBE_TIMEOUT);
        }
        self.core.drain_reveal();
    }

    /// The one startup: its own guard, bounded preflight, the policy's
    /// spawn decision, then the ONE spawn ask with the slot's
    /// presentation TAKEN — newer deposits during the spawn survive in
    /// the slot and are applied by the next coalesced update. A
    /// non-Spawned outcome never respawns: the attempt is spent, truth
    /// stays with the proofs and the watch.
    pub(crate) fn startup(&mut self, face: &mut impl Face) {
        if !self.guarded() {
            return;
        }
        let core = Arc::clone(&self.core);
        let fact = match async_io::block_on(bounded_watch(
            PROBE_TIMEOUT,
            LIVENESS_SLICE,
            face.preflight(PROBE_TIMEOUT),
            &mut || core.guard_tick(),
        )) {
            Timed::Reply(fact) => fact,
            Timed::TimedOut => PreflightFact::Unknown {
                reason: WORDS_CHECK_TIMEOUT,
            },
        };
        // The awaited preflight is over: re-gate before spending the
        // policy's actual spawn-attempt permit.
        if !self.guarded() {
            return;
        }
        let permit = self.core.admit(&fact);
        match permit {
            SpawnPermit::Granted => {
                // Readiness was confirmed before the permit was spent.
                let Some(presentation) = self.core.take_latest() else {
                    self.arm_retry();
                    return;
                };
                let on_loss = self.loss_forward();
                let core = Arc::clone(&self.core);
                let outcome = async_io::block_on(bounded_watch(
                    SPAWN_BUDGET,
                    LIVENESS_SLICE,
                    face.spawn(presentation, self.core.sink(), Some(on_loss), SPAWN_BUDGET),
                    &mut || core.guard_tick(),
                ));
                // The awaited spawn is over: the era decides what may
                // still be requested.
                if !self.guarded() {
                    return;
                }
                if matches!(outcome, Timed::Reply(SpawnOutcome::Spawned)) {
                    // The one attempt succeeded: prove the registration
                    // fresh before anything is called available.
                    self.core.request_refresh();
                    self.retry = None;
                }
            }
            SpawnPermit::Retry => self.arm_retry(),
            SpawnPermit::Denied => {}
        }
    }

    /// The one fresh proof — refresh or close. The gate and the watch
    /// are re-validated immediately before granting AND after the
    /// awaited setup; the whole proof races the request's REMAINING
    /// deadline; a cancelled or expired slot folds its honest refusal
    /// BEFORE anything is applied, so a late, cancelled or expired
    /// result can never promote capability — and a superseded ticket is
    /// rejected whole by the policy, never damaging a newer proof.
    pub(crate) fn prove(
        &mut self,
        face: &mut impl Face,
        ticket: Ticket,
        slot: Option<Arc<CloseSlot>>,
        budget: Duration,
    ) {
        let fallback = self.core.refused_fact();
        if !self.guarded() {
            let answer = self.core.apply_proof(ticket, fallback);
            // M2 R1 routing is UNIVERSAL at the prove producer (supervisor
            // correction 85550b9b): every ACCEPTED background non-Proved
            // answer with NO close slot — including this early-refusal
            // fallback — drives the external close admission hook, before
            // any recovery queueing. A present slot keeps the answer as
            // that request's own settlement, never a self-invalidation.
            if slot.is_none() && answer.accepted && !matches!(fallback, ProofFact::Proved) {
                self.core.notify_external_loss();
            }
            if let Some(ref slot) = slot {
                let origin = settlement_origin(&answer);
                slot.post(CloseCheck {
                    fact: fallback,
                    permit: answer.permit,
                    origin,
                });
            }
            return;
        }
        if let Some(reason) = self.ensure_observer(face) {
            let fact = ProofFact::Unknown { reason };
            let answer = self.core.apply_proof(ticket, fact);
            // The same universal routing for the watch-install failure's
            // accepted Unknown: admission invalidated synchronously,
            // BEFORE the recovery drain below queues anything.
            if slot.is_none() && answer.accepted && !matches!(fact, ProofFact::Proved) {
                self.core.notify_external_loss();
            }
            if let Some(ref slot) = slot {
                let origin = settlement_origin(&answer);
                slot.post(CloseCheck {
                    fact,
                    permit: answer.permit,
                    origin,
                });
            }
            self.core.drain_reveal();
            return;
        }
        // The watch (re)install was awaited: re-gate before the native
        // proof starts.
        if !self.guarded() {
            let answer = self.core.apply_proof(ticket, fallback);
            // Same universal routing for this re-gate fallback.
            if slot.is_none() && answer.accepted && !matches!(fallback, ProofFact::Proved) {
                self.core.notify_external_loss();
            }
            if let Some(ref slot) = slot {
                let origin = settlement_origin(&answer);
                slot.post(CloseCheck {
                    fact: fallback,
                    permit: answer.permit,
                    origin,
                });
            }
            return;
        }
        let core = Arc::clone(&self.core);
        let fact = match async_io::block_on(bounded_watch(
            budget,
            LIVENESS_SLICE,
            face.own_item_proof(budget),
            &mut || core.guard_tick(),
        )) {
            Timed::Reply(ProofOutcome::Anchored(fact)) => fact,
            // A proof on a different item identity fails closed: the
            // observed registration is never flattened into Proved.
            Timed::Reply(ProofOutcome::IdentityChanged { .. }) => ProofFact::Unknown {
                reason: WORDS_ITEM_MOVED,
            },
            Timed::TimedOut => ProofFact::Unknown {
                reason: WORDS_CHECK_TIMEOUT,
            },
        };
        // A cancelled or expired request NEVER applies its observed
        // answer: the honest refusal consumes the ticket exactly once
        // without promoting capability, and the policy's own era/super-
        // seded rejection keeps a newer unrelated proof untouched.
        let cancelled = slot.as_ref().is_some_and(|slot| slot.is_cancelled());
        let (fact, answer) = if cancelled {
            let refusal = ProofFact::Unknown {
                reason: WORDS_CANCELLED,
            };
            let answer = self.core.apply_proof(ticket, refusal);
            (refusal, answer)
        } else {
            let answer = self.core.apply_proof(ticket, fact);
            (fact, answer)
        };
        // M2 R1 background routing, decided HERE at the prove producer
        // with the slot in hand: an ACCEPTED non-Proved answer (Unknown
        // included) with NO close slot is a genuine background loss —
        // the external close admission is invalidated synchronously,
        // BEFORE the recovery drain queues anything. The current close
        // request's own negative is THAT request's Current settlement
        // and never self-invalidates its pipeline; a rejected
        // (era-moved, superseded or foreign) answer routes nothing; a
        // cancelled or dropped slot is never background merely because
        // nothing was posted — slot presence is the discriminant.
        if slot.is_none() && answer.accepted && !matches!(fact, ProofFact::Proved) {
            self.core.notify_external_loss();
        }
        if let Some(ref slot) = slot {
            if !slot.is_cancelled() {
                let origin = settlement_origin(&answer);
                slot.post(CloseCheck {
                    fact,
                    permit: answer.permit,
                    origin,
                });
            }
        }
        if slot.is_none() && answer.accepted && self.core.spawn_state() == Spawn::AttemptSpent {
            match fact {
                ProofFact::Proved | ProofFact::NoWatcher | ProofFact::NoHost => {
                    self.reproof_retry = None;
                }
                ProofFact::ItemMissing => {
                    if self.guarded() && self.core.observer_live() {
                        self.arm_reproof_retry();
                    }
                }
                ProofFact::Unknown { reason }
                    if reason != WORDS_ITEM_MOVED && reason != WORDS_CANCELLED =>
                {
                    if self.guarded() && self.core.observer_live() {
                        self.arm_reproof_retry();
                    }
                }
                ProofFact::Unknown { .. } => {
                    self.reproof_retry = None;
                }
            }
        }
        self.core.drain_reveal();
    }

    /// The one pending close request, if any: latest wins, the gate and
    /// the watch re-validated before granting, the answer posted once.
    /// The request's ABSOLUTE deadline — stamped when the caller created
    /// it — bounds the whole operation: an already-expired request is
    /// refused without any native ask, and the proof races only the
    /// REMAINING budget, so queue wait and setup live INSIDE the bound.
    pub(crate) fn close(&mut self, face: &mut impl Face) {
        let Some(request) = self.mailbox.take_close() else {
            return;
        };
        let remaining = request
            .deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::ZERO);
        if remaining.is_zero() || !self.guarded() {
            // Expired before its turn (queue wait ate the budget) or the
            // gate refuses: consume the ticket honestly, ask nothing.
            let fact = ProofFact::Unknown {
                reason: WORDS_CHECK_TIMEOUT,
            };
            let answer = self.core.apply_proof(request.ticket, fact);
            if !request.slot.is_cancelled() {
                let origin = settlement_origin(&answer);
                request.slot.post(CloseCheck {
                    fact,
                    permit: answer.permit,
                    origin,
                });
            }
            return;
        }
        let budget = remaining.min(CHECK_CAP);
        self.prove(
            face,
            request.ticket,
            Some(Arc::clone(&request.slot)),
            budget,
        );
    }

    /// At most one in-flight bounded update, latest presentation wins;
    /// presentations deposited during it coalesce in the slot. Every
    /// unusable outcome fails closed (G655/parent): the acknowledgement
    /// proves nothing, and a service gone, an uncertain mutation or a
    /// missing handle each kill the standing proof, notify the external
    /// close admission, and demand reveal.
    pub(crate) fn update_face(&mut self, face: &mut impl Face) {
        if !self.guarded() || !face.presenting() {
            return;
        }
        let Some(presentation) = self.core.take_latest() else {
            return;
        };
        let core = Arc::clone(&self.core);
        let outcome = async_io::block_on(bounded_watch(
            UPDATE_BUDGET,
            LIVENESS_SLICE,
            face.update(presentation, UPDATE_BUDGET),
            &mut || core.guard_tick(),
        ));
        match outcome {
            Timed::Reply(UpdateOutcome::Acked) => {}
            Timed::Reply(_) | Timed::TimedOut => {
                self.core.invalidate();
                self.core.notify_external_loss();
            }
        }
        self.core.drain_reveal();
    }

    /// The retained connection: connected once, bounded, never replaced.
    pub(crate) fn ensure_connected(&mut self, face: &mut impl Face) -> bool {
        let core = Arc::clone(&self.core);
        matches!(
            async_io::block_on(bounded_watch(
                CONNECT_BUDGET,
                LIVENESS_SLICE,
                face.connect(CONNECT_BUDGET),
                &mut || core.guard_tick(),
            )),
            Timed::Reply(true)
        )
    }

    /// The watch, installed before any verdict is trusted and re-armed
    /// after every loss. `None` is a standing watch; the fixed words
    /// name a failed or timed-out install honestly, and the re-arm
    /// series stays bounded by the capped retry clock. A new watch never
    /// authorizes a replacement KSNI spawn: the one attempt stays spent.
    pub(crate) fn ensure_observer(&mut self, face: &mut impl Face) -> Option<&'static str> {
        if self.core.observer_live() {
            return None;
        }
        // The dead watch is taken BY IDENTITY, invalidated and armed
        // guard-free — the external close admission notified after the
        // removal and before the recovery refresh; the removed watch is
        // destroyed before the hook and the native install ask starts,
        // never under a guard.
        if let Some(dead) = self.core.take_dead_observer() {
            self.core.invalidate();
            drop(dead);
            self.core.notify_external_loss();
            self.core.request_refresh();
        }
        match face.install_observer(self.watch_sink()) {
            Ok(observer) => {
                self.core.set_observer(Some(observer));
                None
            }
            Err(reason) => {
                self.honest_preflight(reason);
                Some(reason)
            }
        }
    }

    /// Publishes an honest preflight-level unknown — before the spawn it
    /// updates the cached capability words without spending the attempt.
    pub(crate) fn honest_preflight(&self, reason: &'static str) {
        if self.core.spawn_state() == Spawn::NotAttempted {
            let _ = self.core.admit(&PreflightFact::Unknown { reason });
        }
    }

    /// The monitor's event sink: the REAL callback. The loss demand's
    /// invalidation happens AT RECEIPT — before the callback returns —
    /// with only quick, never-nested locks; the external close
    /// admission is invalidated synchronously before the recovery
    /// refresh is armed; only the serialized recovery IO is deferred to
    /// the worker sweep.
    pub(crate) fn watch_sink(&self) -> EventSink {
        let core = Arc::clone(&self.core);
        let mailbox = Arc::clone(&self.mailbox);
        Arc::new(move |event| {
            match event.demand() {
                Demand::Recheck => core.request_refresh(),
                Demand::InvalidateAndRecheck => {
                    core.invalidate();
                    core.notify_external_loss();
                    core.request_refresh();
                }
                Demand::InvalidateAndRestartMonitor => {
                    core.invalidate();
                    core.set_observer(None);
                    core.notify_external_loss();
                    core.request_refresh();
                }
            }
            core.drain_reveal();
            mailbox.wake(WAKE_CHECK);
        })
    }

    /// The ksni face's loss sink: the REAL callback, same receipt rule —
    /// the ksni face saw a watcher loss or a failed re-registration;
    /// the external close admission is invalidated synchronously before
    /// the recovery refresh is armed.
    pub(crate) fn loss_forward(&self) -> LossSink {
        let core = Arc::clone(&self.core);
        let mailbox = Arc::clone(&self.mailbox);
        Arc::new(move || {
            core.invalidate();
            core.notify_external_loss();
            core.request_refresh();
            core.drain_reveal();
            mailbox.wake(WAKE_CHECK);
        })
    }

    /// Arms the pre-spawn retry clock: doubling, capped, pre-spawn only.
    pub(crate) fn arm_retry(&mut self) {
        let round = self.retry.map_or(0, |(_, round)| (round + 1).min(5));
        let delay = RETRY_BASE.saturating_mul(1 << round).min(RETRY_CAP);
        self.retry = Some((Instant::now() + delay, round));
    }

    /// Whether a pre-spawn retry may run now (event-driven asks ignore
    /// the clock: they run on the world's word, not the timer's).
    pub(crate) fn retry_due(&mut self) -> bool {
        let Some((due, _)) = self.retry else {
            return false;
        };
        if Instant::now() >= due {
            self.retry = None;
            true
        } else {
            false
        }
    }

    /// Arms or advances the bounded post-spawn re-proof retry clock.
    pub(crate) fn arm_reproof_retry(&mut self) {
        let used = self.reproof_retry.map_or(0, |(_, used)| used);
        if used >= REPROOF_MAX_ROUNDS {
            self.reproof_retry = Some((None, used));
            return;
        }
        let delay = REPROOF_BASE.saturating_mul(1 << used);
        self.reproof_retry = Some((Some(Instant::now() + delay), used + 1));
    }

    /// Whether a post-spawn re-proof retry deadline has elapsed.
    pub(crate) fn reproof_retry_due(&mut self) -> bool {
        let Some((Some(due), used)) = self.reproof_retry else {
            return false;
        };
        if Instant::now() >= due {
            self.reproof_retry = Some((None, used));
            true
        } else {
            false
        }
    }
}

/// The worker's whole run: sweeps of coalesced work with bounded, slice-
/// watched native awaits, then the terminal record — written FIRST, so a
/// failing reveal hook cannot erase it — the autonomous fail-closed
/// actions (invalidate, settle pending close asks, reveal), and only
/// then the bounded best-effort cleanup. A panic is caught and recorded;
/// neither the cleanup nor the record certifies teardown, and nothing
/// respawns.
pub(crate) fn serve(shared: Arc<Shared>, face: impl Face) {
    let mut face = face;
    let mut state = RunState {
        core: Arc::clone(&shared.core),
        mailbox: Arc::clone(&shared.mailbox),
        retry: None,
        reproof_retry: None,
        initialized: false,
    };
    let result = panic::catch_unwind(AssertUnwindSafe(|| state.run(&mut face)));
    let terminal = match result {
        Ok(terminal) => terminal,
        Err(_) => WorkerTerminal::UnexpectedExit,
    };
    // 1. The terminal truth is recorded before anything slow or
    // fallible: no hook failure, no cleanup, no later Shell query can
    // erase it.
    shared.worker.record_terminal(terminal);
    // 2. Autonomous fail-closed actions — the hidden window's recovery
    // must not depend on anyone calling a Shell getter afterwards. The
    // worker's own terminal producer (WI-948 B3): the FIRST terminal
    // fact for this core invalidates availability and delivers the
    // external loss once — mark before invoke, guard-free, a panicking
    // hook caught so the cleanup below still runs; every later getter
    // observes the recorded terminal state and mints nothing.
    shared.core.notify_terminal_loss();
    // Any still-pending close ask is settled honestly (its era already
    // moved; its future must not wait out the whole deadline).
    while let Some(request) = shared.mailbox.take_close() {
        if !request.slot.is_cancelled() {
            request.slot.post(CloseCheck {
                fact: ProofFact::Unknown {
                    reason: WORDS_CHECK_TIMEOUT,
                },
                permit: None,
                // The terminal sweep settles the pending ask itself —
                // the worker's own honest answer, current for that ask
                // even though the era already moved.
                origin: CheckOrigin::Current,
            });
        }
    }
    {
        // A panicking reveal hook must not prevent the cleanup below.
        let core = Arc::clone(&shared.core);
        let _ = panic::catch_unwind(AssertUnwindSafe(move || core.drain_reveal()));
    }
    // 3. The bounded best-effort cleanup, whatever the exit looked like.
    let _ = async_io::block_on(bounded_watch(
        SHUTDOWN_BUDGET,
        LIVENESS_SLICE,
        face.shutdown(SHUTDOWN_BUDGET),
        &mut || {},
    ));
    shared.core.stop_observer(MONITOR_STOP_BOUND);
}
