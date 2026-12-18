// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The R5 persistence policy child (WI-945): genuine Continue reservation
//! BEFORE any submission, admitted-once write entry, and full-authority
//! completion beside the same landed leaf. Every entry takes exactly one
//! lexical leaf guard, calls only lock-held [`LeafState`] helpers under it,
//! never a separately locking [`CloseCore`] wrapper, and builds the owning
//! [`PersistReservation`] outside the guard block from the returned stamp.
//! Outcomes are owned in-memory data; `Dead` always means unchanged
//! logical authority; the physical job alone releases its slot by actual
//! disposal.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{QuitGrant, Stage};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, LeafState, NoticeToken, OpHandle, OpIdentity,
    PersistReservation, Pipeline, SlotKind,
};

/// Fixed by the accepted boundary: the fresh automated budget issued for
/// genuine Proof2 after successful IO, stamped once from the supplied
/// completion instant — never read from a clock.
const PROOF2_BUDGET: Duration = Duration::from_secs(2);

/// Data-only classification of one delivered write result. It carries no
/// owned error: visible error detail stays with the caller, which maps
/// [`WriteDecision::Notice`] to its error state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteResult {
    Succeeded,
    Failed,
}

/// One admission attempt: the mark is set exactly once and the full
/// expected operation is preserved for completion; a repeated admission
/// grants no IO authority; any mismatch is `Dead` that changes nothing.
#[derive(Debug)]
pub(crate) enum WriteAdmission {
    Admitted,
    Duplicate,
    Dead,
}

/// One Continue: the unique physical reservation plus the full stamped
/// handle — the caller may submit only on this variant. Deliberately no
/// `Debug`: [`PersistReservation`] lands without derives and gains none
/// here, so this enum cannot derive one without close-core edits.
pub(crate) enum ContinueDecision {
    Reserved {
        reservation: PersistReservation,
        handle: OpHandle,
    },
    AlreadyAccepted,
    Busy,
    Quit(QuitGrant),
    Dead,
}

/// One completion: genuine fresh Proof2 with its new checked budget, the
/// same-token Notice after failure, the causal one-shot quit, the distinct
/// unmarked-live refusal, or `Dead` that leaves newer and error state.
#[derive(Debug)]
pub(crate) enum WriteDecision {
    Proof2 { handle: OpHandle, deadline: Instant },
    Notice(#[allow(dead_code)] NoticeToken),
    Quit(QuitGrant),
    NotAdmitted,
    Dead,
}

/// The exact marked-Persisting record this child operates on: the leaf
/// must be open with the handle's full current identity (epoch AND token),
/// the stage exactly `Persisting`, the expected operation exactly the
/// reserved persist one under its real slot. Identity and stage checks
/// precede any mark consultation, so a stale handle on an unmarked leaf
/// answers [`WriteDecision::Dead`], never the distinct refusal.
fn admitted_persist_record(leaf: &LeafState, handle: &OpHandle) -> Option<OpIdentity> {
    if leaf.terminal
        || leaf.current_epoch != Some(handle.identity.epoch)
        || leaf.current_token != handle.identity.token
    {
        return None;
    }
    if !matches!(leaf.stage, Stage::Persisting) {
        return None;
    }
    let expected = leaf.expected.as_ref()?;
    if expected.identity != handle.identity
        || expected.identity.phase != ClosePhase::Persisting
        || expected.required != Some(SlotKind::Persist)
        || leaf.slot(SlotKind::Persist) != Some(expected.identity.op)
    {
        return None;
    }
    Some(expected.identity)
}

impl CloseCore {
    /// Continues one genuine Notice toward persistence, reserving the real
    /// persist slot BEFORE any submission path. A terminal leaf and a
    /// wrong/stale/zero/cancelled token are `Dead` unchanged — Continue is
    /// not a fresh close event and caused no exhaustion there, so no quit
    /// authority is adapted. The exactly-one already-accepted recognition
    /// is a `Persisting` record carrying THIS token: tokens are minted once
    /// from the never-reset checked counter, so token equality implies the
    /// epoch; a wrong token can therefore never read as already accepted.
    /// Genuine `Notice` reserves through the lock-held helper — Busy
    /// retains Notice and any occupied job, and checked op exhaustion
    /// CAUSED by this validating transition admits the one-shot quit.
    pub(crate) fn continue_reserve(core: &Arc<Self>, token: NoticeToken) -> ContinueDecision {
        let (stamp, handle) = {
            let mut leaf = core.lock();
            if leaf.terminal {
                return ContinueDecision::Dead;
            }
            if leaf.current_token != Some(token.token) {
                return ContinueDecision::Dead;
            }
            if let Stage::Persisting = leaf.stage {
                let accepted = leaf.expected.as_ref().is_some_and(|expected| {
                    expected.identity.token == Some(token.token)
                        && expected.identity.phase == ClosePhase::Persisting
                        && expected.required == Some(SlotKind::Persist)
                        && leaf.slot(SlotKind::Persist) == Some(expected.identity.op)
                });
                if accepted {
                    return ContinueDecision::AlreadyAccepted;
                }
            }
            let Some(epoch) = leaf.current_epoch else {
                return ContinueDecision::Dead;
            };
            if !matches!(leaf.stage, Stage::Notice) {
                return ContinueDecision::Dead;
            }
            match leaf.reserve_persist(&Pipeline { epoch }) {
                Ok((stamp, handle)) => {
                    leaf.stage = Stage::Persisting;
                    (stamp, handle)
                }
                Err(CloseRefusal::Busy) => return ContinueDecision::Busy,
                Err(CloseRefusal::Closed) => {
                    // The op-counter checked arithmetic overflowed inside
                    // THIS validating transition: admit the one-shot quit.
                    return match leaf.grant_quit() {
                        Some(grant) => ContinueDecision::Quit(grant),
                        None => ContinueDecision::Dead,
                    };
                }
                // Unreachable after the token check above; never success.
                Err(CloseRefusal::NoPipeline) => return ContinueDecision::Dead,
            }
        };
        ContinueDecision::Reserved {
            reservation: PersistReservation {
                core: Arc::clone(core),
                stamp,
            },
            handle,
        }
    }

    /// Admits the acknowledged write exactly once, in ONE leaf
    /// transaction: the mark is set WITHOUT consuming the expected
    /// operation, so completion keeps its full authority; the landed
    /// `admit_reserved` is deliberately not used here because it consumes
    /// that authority. Repeated admission grants no IO; a mismatch leaves
    /// every logical state unchanged.
    pub(crate) fn begin_write(&self, handle: &OpHandle) -> WriteAdmission {
        let mut leaf = self.lock();
        let Some(identity) = admitted_persist_record(&leaf, handle) else {
            return WriteAdmission::Dead;
        };
        if leaf.write_admitted.is_some() {
            return WriteAdmission::Duplicate;
        }
        leaf.write_admitted = Some(identity.op);
        WriteAdmission::Admitted
    }

    /// Settles the admitted write under one guard. The same identity,
    /// stage, expected and exact-slot validation runs BEFORE the mark is
    /// consulted: a stale/cancelled/terminal completion is `Dead` that
    /// neither hides, quits, nor clears newer state, while the LIVE
    /// matched expectation with an unset mark is the distinct
    /// `NotAdmitted`. On the valid commit the expected operation is
    /// consumed and the mark cleared exactly as the taken transition
    /// requires; failure returns the SAME retained token via the
    /// idempotent lock-held mint (its refusal arms are unreachable here
    /// and never grant), success issues genuine Proof2 with a NEW checked
    /// two-second budget from the supplied completion instant. Physical
    /// ownership is untouched: only the owning guard's actual drop
    /// releases the slot.
    pub(crate) fn finish_write(
        &self,
        handle: &OpHandle,
        result: WriteResult,
        now: Instant,
    ) -> WriteDecision {
        let mut leaf = self.lock();
        let identity = match admitted_persist_record(&leaf, handle) {
            Some(identity) => identity,
            None => return WriteDecision::Dead,
        };
        if leaf.write_admitted != Some(identity.op) {
            return WriteDecision::NotAdmitted;
        }
        leaf.expected = None;
        leaf.write_admitted = None;
        let pipeline = Pipeline {
            epoch: identity.epoch,
        };
        match result {
            WriteResult::Failed => {
                leaf.stage = Stage::Notice;
                match leaf.mint_notice(&pipeline) {
                    Ok(token) => WriteDecision::Notice(token),
                    // Unreachable after the admission checks above; never
                    // converted into quit authority.
                    Err(CloseRefusal::Closed | CloseRefusal::NoPipeline | CloseRefusal::Busy) => {
                        WriteDecision::Dead
                    }
                }
            }
            WriteResult::Succeeded => {
                match leaf.issue(&pipeline, ClosePhase::Proof2, Some(PROOF2_BUDGET), now) {
                    Ok(handle) => {
                        // The successful issue just stamped the fresh budget;
                        // the stored instant is read back, never recomputed.
                        let stamped = leaf
                            .expected
                            .as_ref()
                            .and_then(|expected| expected.deadline);
                        match stamped {
                            Some(deadline) => {
                                leaf.stage = Stage::Proof2;
                                WriteDecision::Proof2 { handle, deadline }
                            }
                            // Unreachable with the fixed constant budget;
                            // mirrors the landed ask's honest Dead shape.
                            None => WriteDecision::Dead,
                        }
                    }
                    Err(CloseRefusal::Closed) => {
                        // Op or deadline overflow CAUSED by this validating
                        // transition: admit the one-shot quit exactly once.
                        match leaf.grant_quit() {
                            Some(grant) => WriteDecision::Quit(grant),
                            None => WriteDecision::Dead,
                        }
                    }
                    // Unreachable after the admission checks above.
                    Err(CloseRefusal::NoPipeline | CloseRefusal::Busy) => WriteDecision::Dead,
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "close_policy_persist_tests.rs"]
mod tests;
