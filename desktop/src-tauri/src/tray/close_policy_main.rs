// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The R6 main admission and final hide policy (WI-946): the
//! ReadyProof-gated genuine MainQueued reservation and the strict final
//! decision order, a `pub(crate)` child of the close policy beside the
//! same leaf. Every entry takes exactly one lexical leaf guard, reads
//! watch data only through the sampling `parts()` accessor, calls only
//! lock-held [`LeafState`] helpers under that guard, and builds the owning
//! `MainReservation` outside the guard block from the exact stamp with no
//! fallible step in between. Outcomes are owned in-memory data; `Dead`
//! always means unchanged logical authority; the physical job alone
//! releases its slot by actual disposal. No native hide/focus/exit
//! completion is claimed here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::sampling::{OperationWatch, ReadyProof};
use super::{QuitGrant, Stage};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, LeafState, MainReservation, OpHandle, OpIdentity,
    Pipeline, SlotKind,
};

/// Fixed by the accepted boundary: the fresh automated budget stamped once
/// for the genuine queued main job, never read from a clock.
const MAIN_BUDGET: Duration = Duration::from_secs(2);

/// Guard-free sample facts for ONE main_commit call: supplied data only —
/// not a producer implementation and never an atomic external snapshot.
/// Fresh samples are required for every retry; prior sampled admits/gates
/// authorize nothing later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MainSamples {
    pub(crate) admits: bool,
    pub(crate) enabled: bool,
    pub(crate) live: bool,
    pub(crate) quitting: bool,
    pub(crate) recovery_pending: bool,
}

/// One queue_hide attempt. No `Debug` derive: the `Queued` variant owns a
/// `MainReservation`, which lands with no derives and must gain none here —
/// same rationale as `ContinueDecision`.
pub(crate) enum HideQueueDecision {
    /// The genuine reservation: the sole owning guard, the full stamped
    /// handle and the actual stored checked two-second deadline.
    Queued {
        reservation: MainReservation,
        handle: OpHandle,
        deadline: Instant,
    },
    /// The only legitimate-later-retry path: the leaf kept the matching
    /// `Stage::Ready` record unchanged and the sole move-only proof is
    /// handed back.
    Busy(ReadyProof),
    /// Stale/cancelled/mismatched proof or terminal leaf: NOTHING changes
    /// and nothing is granted. The consumed proof value is dropped; no
    /// retry for that identity can ever succeed again (epoch monotonicity /
    /// terminal latch), so nothing legitimate is lost.
    Dead,
    /// Only from deadline/op exhaustion CAUSED by this validating
    /// transition. Never from a generic pre-existing Closed or a stale
    /// proof.
    Quit(QuitGrant),
}

/// One final main_commit outcome. `Dead` matched nothing and changes
/// nothing; `Settled` is the explicit matched failed-seam admission
/// consumption with no hide/quit; `Held` holds with zero mutation and is
/// NOT a settlement — the record and its watch stay live; `Hide` settles
/// the matched logical work once (the physical slot stays until the
/// actual `MainReservation` drop).
#[derive(Debug)]
pub(crate) enum MainDecision {
    Hide,
    Held,
    Settled,
    Quit(QuitGrant),
    Dead,
}

/// The genuine MainQueued record a watch addresses, validated exactly: an
/// open leaf whose full stamp (current epoch AND token) equals the record
/// identity, the stage exactly `MainQueued`, the expected operation
/// exactly the reserved main one under its real slot with its stamped
/// deadline, the watch identity equal, and the watch deadline EQUAL to the
/// stored original (never recalculated or extended). Watch data is read
/// ONLY through the sampling `parts()` accessor — this module is a SIBLING
/// of sampling and cannot see its private fields. Leaf-side checks mirror
/// landed `reserved_in_flight` + `fullstamp` + `expire`'s equality check,
/// restated locally under the caller's own guard.
fn main_queued_record(leaf: &LeafState, watch: &OperationWatch) -> Option<Instant> {
    let (watch_identity, watch_deadline) = watch.parts();
    if leaf.terminal
        || leaf.current_epoch != Some(watch_identity.epoch)
        || leaf.current_token != watch_identity.token
    {
        return None;
    }
    if !matches!(leaf.stage, Stage::MainQueued) {
        return None;
    }
    let expected = leaf.expected.as_ref()?;
    if expected.identity != watch_identity
        || expected.identity.phase != ClosePhase::MainQueued
        || expected.required != Some(SlotKind::Main)
        || leaf.slot(SlotKind::Main) != Some(expected.identity.op)
        || expected.deadline != Some(watch_deadline)
    {
        return None;
    }
    Some(watch_deadline)
}

impl CloseCore {
    /// Continues one genuine Ready proof toward the hide: reserves the
    /// real main slot and issues the genuine MainQueued operation under
    /// ONE guard, only after the Ready stage holds exactly this accepted
    /// identity with the leaf open and fully current. Stale/cancelled/
    /// mismatched proofs change nothing; Busy hands the sole proof back
    /// for a legitimate retry after the old job's actual drop; only
    /// deadline/op exhaustion CAUSED by this validating transition admits
    /// the one-shot quit. The raw reserve is plumbing — the genuine
    /// MainQueued stage is established in THIS SAME successful arm.
    pub(crate) fn queue_hide(
        core: &Arc<Self>,
        proof: ReadyProof,
        now: Instant,
    ) -> HideQueueDecision {
        let identity = proof.into_identity();
        let (stamp, handle, deadline) = {
            let mut leaf = core.lock();
            let Stage::Ready(stored) = &leaf.stage else {
                return HideQueueDecision::Dead;
            };
            if *stored != identity
                || leaf.terminal
                || leaf.current_epoch != Some(identity.epoch)
                || leaf.current_token != identity.token
            {
                return HideQueueDecision::Dead;
            }
            match leaf.reserve_main(
                &Pipeline {
                    epoch: identity.epoch,
                },
                MAIN_BUDGET,
                now,
            ) {
                Ok(ok) => {
                    leaf.stage = Stage::MainQueued;
                    ok
                }
                Err(CloseRefusal::Busy) => {
                    // Nothing mutated (the raw helper checks the slot
                    // before any mint); the production helper hands the
                    // ONLY proof back for a real retry after the old
                    // job's ACTUAL drop.
                    return HideQueueDecision::Busy(ReadyProof::from_identity(identity));
                }
                Err(CloseRefusal::Closed) => {
                    // Deadline or op overflow CAUSED inside this
                    // validating transition: admit the one-shot quit.
                    return match leaf.grant_quit() {
                        Some(grant) => HideQueueDecision::Quit(grant),
                        None => HideQueueDecision::Dead,
                    };
                }
                // Unreachable after the epoch/token check above; never
                // silently treated as success.
                Err(CloseRefusal::NoPipeline) => return HideQueueDecision::Dead,
            }
        };
        // Arc-owning guard built outside the lock block from the exact
        // stamp; Arc::clone is infallible — no fallible step between slot
        // acquisition and its unique owner.
        HideQueueDecision::Queued {
            reservation: MainReservation {
                core: Arc::clone(core),
                stamp,
            },
            handle,
            deadline,
        }
    }

    /// Commits one final main decision under a single leaf guard in the
    /// strict accepted order: (1) full identity/stage/kind/slot and
    /// stored-deadline equality, (2) the ACTUAL stored deadline expiry
    /// including equality, (3) failed paired admission settles the matched
    /// work without hide or quit, (4) definitive gate negatives admit the
    /// current causal quit, (5) recovery Pending holds everything
    /// unchanged, (6) otherwise the final hide settles exactly the
    /// matching logical work once. Dead mismatch changes nothing. Samples
    /// are per-call supplied data; every retry re-samples and re-commits.
    /// No clock, callback, IO, foreign sampling or payload destruction
    /// runs under the guard.
    pub(crate) fn main_commit(
        &self,
        watch: OperationWatch,
        samples: MainSamples,
        now: Instant,
    ) -> MainDecision {
        let mut leaf = self.lock();
        // 1. Full identity/stage/kind/slot and stored deadline FIRST:
        //    mismatch is Dead that changes nothing.
        let Some(deadline) = main_queued_record(&leaf, &watch) else {
            return MainDecision::Dead;
        };
        // 2. The actual stored deadline expiry (equality included) before
        //    any sample decision; the quit latch admits once.
        if now >= deadline {
            return match leaf.grant_quit() {
                Some(grant) => MainDecision::Quit(grant),
                None => MainDecision::Dead,
            };
        }
        // 3. Failed paired-seam admission settles the matched work once,
        //    with no hide and no quit; the raw admit_reserved wrapper is
        //    never called under this guard.
        if !samples.admits {
            leaf.expected = None;
            leaf.reset_continuation();
            return MainDecision::Settled;
        }
        // 4. Definitive gate negatives beat Pending: current causal quit.
        //    WI-953: the leaf's OWN readiness fact joins the negatives,
        //    read under this same guard — a hide without a ready Notice
        //    consumer fails closed through the existing causal quit.
        if !samples.enabled || !samples.live || samples.quitting || !leaf.consumer_ready() {
            return match leaf.grant_quit() {
                Some(grant) => MainDecision::Quit(grant),
                None => MainDecision::Dead,
            };
        }
        // 5. Recovery Pending: Held — authority, stamp and original
        //    deadline unchanged; the record and its watch stay live (not
        //    a settlement).
        if samples.recovery_pending {
            return MainDecision::Held;
        }
        // 6. Final hide: settle exactly the matching logical work once.
        //    Physical ownership is untouched — only the actual
        //    MainReservation owner's disposal, outside this leaf and
        //    every foreign guard, frees the slot.
        leaf.expected = None;
        leaf.reset_continuation();
        MainDecision::Hide
    }
}

#[cfg(test)]
#[path = "close_policy_main_tests.rs"]
mod tests;
