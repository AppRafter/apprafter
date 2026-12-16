// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The R7 dormant main-job parking handoff (WI-947), a `pub(crate)`
//! policy child: sealed [`queue_job`] assembles the move-only
//! [`MainJob`] from one genuine `queue_hide` call; disposal runs
//! identity-scoped `abandon_main` before the payload, releasing the
//! slot only at the reservation's `Drop`; [`MainParking`] moves the
//! SAME unique job actor → closure → channel → actor, nonblocking
//! only. No thread, clock or native dispatch. `Full` is excluded by
//! the normal per-core one-parking protocol; `Disconnected` is real.

use std::sync::{mpsc, Arc};
use std::time::Instant;

use super::main::HideQueueDecision;
use super::sampling::ReadyProof;
use super::{QuitGrant, Stage};
use crate::tray::close_core::{CloseCore, ClosePhase, MainReservation, OpHandle, SlotKind};

/// One wake hint: non-owning, coalesced, carries NO job/guard/identity.
/// `Gone` = actor shut down. Hints are ACTOR-LOCAL: no exported
/// capability, no external post-shutdown producer claimed.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HintSend {
    Signalled,
    Coalesced,
    Gone,
}

/// Disposition of one capacity-one return send. No `Debug` derive: the
/// payload variants own a `MainJob`, which owns a `MainReservation`
/// that lands with no derives and must gain none (persist 49–58).
pub(crate) enum ReturnSend<P> {
    /// The job is in the channel; the actor parks or disposes it.
    Returned,
    /// Unreachable when ONE parking serves ONE core's job stream
    /// correctly: the ACTUAL job is handed back for guard-free disposal
    /// or recovery; never silently dropped as success.
    Full(MainJob<P>),
    /// Actor side gone (shutdown): the actual job is handed back to the
    /// still-live sender capability.
    Disconnected(MainJob<P>),
}

/// One genuine queue attempt through the SEALED producer: `Queued`
/// carries the job from THIS call's genuine triple; every other arm
/// preserves the landed R6 outcome and hands the payload back
/// guard-free — Busy keeps the SOLE proof for a legitimate retry, Dead
/// changes nothing, Quit carries the one causal grant. No `Debug` derive.
pub(crate) enum QueueJob<P> {
    Queued(MainJob<P>),
    Busy(ReadyProof, P),
    Dead(P),
    Quit(QuitGrant, P),
}

/// The unique queued main job: ONE genuine `MainReservation`, its
/// paired full `OpHandle`, the ORIGINAL absolute deadline from the
/// genuine `queue_hide` call, and the payload P. Move-only — no
/// `Clone`/`Copy`/`Default`, no public fields; the ONLY production
/// constructor is the sealed [`queue_job`] → `Queued` arm via the
/// module-private `assemble`. No `Debug` derive.
pub(crate) struct MainJob<P> {
    /// Declared BEFORE the reservation: fields drop in declaration
    /// order, so payload destruction runs while the owner is retained
    /// and the reservation's Drop — the disposal point — releases last.
    payload: P,
    handle: OpHandle,
    deadline: Instant,
    reservation: MainReservation,
}

/// Module-private assembly, called ONLY by [`queue_job`]'s genuine
/// `Queued` arm. `OpIdentity` has no core id (core 65–71), so this seal
/// plus trusted internal code — not an identity test — keeps cross-core
/// pairing out of the path.
fn assemble<P>(
    reservation: MainReservation,
    handle: OpHandle,
    deadline: Instant,
    payload: P,
) -> MainJob<P> {
    MainJob {
        payload,
        handle,
        deadline,
        reservation,
    }
}

/// The SEALED normal construction boundary: accepts the actual core, the
/// move-only accepted proof, the caller's payload and a supplied
/// instant; calls the landed `queue_hide` RIGHT HERE and assembles in
/// the `Queued` arm. Every non-Queued arm preserves the landed outcome
/// guard-free.
pub(super) fn queue_job<P>(
    core: &Arc<CloseCore>,
    proof: ReadyProof,
    payload: P,
    now: Instant,
) -> QueueJob<P> {
    match CloseCore::queue_hide(core, proof, now) {
        HideQueueDecision::Queued {
            reservation,
            handle,
            deadline,
        } => {
            let job = assemble(reservation, handle, deadline, payload);
            QueueJob::Queued(job)
        }
        HideQueueDecision::Busy(proof) => QueueJob::Busy(proof, payload),
        HideQueueDecision::Dead => QueueJob::Dead(payload),
        HideQueueDecision::Quit(grant) => QueueJob::Quit(grant, payload),
    }
}

impl<P> MainJob<P> {
    /// The full stamped handle, read-only; no authority copy.
    pub(super) fn handle(&self) -> &OpHandle {
        &self.handle
    }

    /// The ORIGINAL absolute deadline, never reset or recomputed.
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The paired foreign payload for the guard-free callback.
    pub(super) fn payload(&self) -> &P {
        &self.payload
    }
}

impl<P> Drop for MainJob<P> {
    fn drop(&mut self) {
        // 1. Identity-scoped abandon FIRST: TRUE consumes the still-live
        //    MainQueued record — including LIVE HELD; FALSE no-op after
        //    Hide/Settled/cancel/supersession/terminal. The bool here is
        //    NOT observable to any caller.
        self.reservation.core.abandon_main(&self.handle);
        // 2. Fields drop in order: payload (reentrant, guard-free), then
        //    data, then the reservation releasing the slot (110–114).
    }
}

impl CloseCore {
    /// Disposal-side abandon for one dropped [`MainJob`]: under ONE
    /// guard, if the leaf still holds exactly THIS job's genuine
    /// MainQueued record — open leaf, full current stamp, stage exactly
    /// `MainQueued`, expected identity equal, required `Some(Main)`,
    /// Main slot owned by this op — consume it (`expected = None` +
    /// `reset_continuation()`) and answer true. TRUE includes the LIVE
    /// HELD case. FALSE — ZERO mutation — for mismatched, superseded,
    /// cancelled, already-consumed (Hide/Settled) or terminal records:
    /// never clears newer state, never manufactures Hide/Quit, no
    /// grant, no slot change (the reservation's Drop releases it).
    pub(crate) fn abandon_main(&self, handle: &OpHandle) -> bool {
        let identity = &handle.identity;
        let mut leaf = self.lock();
        if leaf.terminal
            || leaf.current_epoch != Some(identity.epoch)
            || leaf.current_token != identity.token
            || !matches!(leaf.stage, Stage::MainQueued)
        {
            return false;
        }
        let matched = leaf.expected.as_ref().is_some_and(|expected| {
            expected.identity == *identity
                && expected.identity.phase == ClosePhase::MainQueued
                && expected.required == Some(SlotKind::Main)
                && leaf.slot(SlotKind::Main) == Some(expected.identity.op)
        });
        if !matched {
            return false;
        }
        leaf.expected = None;
        leaf.reset_continuation();
        true
    }
}

/// Nonblocking send through ANY sender capability — `send_back`
/// delegates to it; a dispatched closure calls it on the capability
/// acquired before dispatch. `try_send` only; no blocking send.
pub(super) fn try_return<P>(tx: &mpsc::SyncSender<MainJob<P>>, job: MainJob<P>) -> ReturnSend<P> {
    match tx.try_send(job) {
        Ok(()) => ReturnSend::Returned,
        Err(mpsc::TrySendError::Full(job)) => ReturnSend::Full(job),
        Err(mpsc::TrySendError::Disconnected(job)) => ReturnSend::Disconnected(job),
    }
}

/// One serial actor's ownership storage for the unique parked job,
/// OUTSIDE the leaf: no second mutex, no occupancy authority — `held`
/// is WHERE the unique job lives. Starts NO thread; hints ACTOR-LOCAL.
pub(crate) struct MainParking<P> {
    held: Option<MainJob<P>>,
    return_tx: mpsc::SyncSender<MainJob<P>>,
    return_rx: mpsc::Receiver<MainJob<P>>,
    #[allow(dead_code)]
    wake_tx: mpsc::SyncSender<()>,
    #[allow(dead_code)]
    wake_rx: mpsc::Receiver<()>,
}

impl<P> MainParking<P> {
    /// Creates both capacity-one channels; infallible, starts nothing.
    pub(super) fn new() -> Self {
        let (return_tx, return_rx) = mpsc::sync_channel(1);
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        Self {
            held: None,
            return_tx,
            return_rx,
            wake_tx,
            wake_rx,
        }
    }

    /// SENDER-ONLY capability, acquired BEFORE dispatch: holds NO
    /// receiver, parked job or reservation, and stays usable after the
    /// ENTIRE parking (receiver included) is dropped — the shutdown
    /// path where `try_return` answers `Disconnected(actual job)`.
    /// Clone once per dispatch; never Arc-capture the parking (an Arc
    /// retains the receiver and hides shutdown).
    pub(super) fn return_sender(&self) -> mpsc::SyncSender<MainJob<P>> {
        self.return_tx.clone()
    }

    /// Actor-side parking; a `held` violation drops the prior job — actual
    /// disposal, never duplicate authority.
    pub(super) fn give(&mut self, job: MainJob<P>) {
        debug_assert!(
            self.held.is_none(),
            "the per-core protocol parks at most one job at a time"
        );
        self.held = Some(job);
    }

    /// Actor-side move-out for re-dispatch or guard-free disposal.
    pub(super) fn take_held(&mut self) -> Option<MainJob<P>> {
        self.held.take()
    }

    /// Held transfer: moves the SAME job into the channel; nonblocking.
    #[allow(dead_code)]
    pub(super) fn send_back(&self, job: MainJob<P>) -> ReturnSend<P> {
        try_return(&self.return_tx, job)
    }

    /// Actor-side nonblocking drain of the returned job, if any.
    pub(super) fn take_returned(&mut self) -> Option<MainJob<P>> {
        self.return_rx.try_recv().ok()
    }

    /// ACTOR-LOCAL hint: fresh, merged (coalesced), or gone. No job at
    /// the hint site: repeated hints cannot submit a copy.
    #[allow(dead_code)]
    pub(super) fn hint(&self) -> HintSend {
        match self.wake_tx.try_send(()) {
            Ok(()) => HintSend::Signalled,
            Err(mpsc::TrySendError::Full(())) => HintSend::Coalesced,
            Err(mpsc::TrySendError::Disconnected(())) => HintSend::Gone,
        }
    }

    /// Actor-side nonblocking hint drain (blocking `recv` is adapter scope).
    #[allow(dead_code)]
    pub(super) fn take_hint(&self) -> bool {
        self.wake_rx.try_recv().is_ok()
    }
}

#[cfg(test)]
#[path = "close_policy_park_tests.rs"]
mod tests;
