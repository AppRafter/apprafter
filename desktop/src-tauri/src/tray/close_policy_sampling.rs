// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The R4 stamped proof sampling/commit/expiry and Notice/seen-path
//! policy (WI-944), a `pub(crate)` child of the close policy beside
//! the same leaf: one guard per entry, full stamp and exact
//! stage/phase/slot rules before deadlines, `Dead` unchanged.

use std::time::Instant;

use super::{QuitGrant, Stage};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, LeafState, NoticeToken, OpHandle, OpIdentity, Pipeline,
    SlotKind,
};

/// Move-only proof-sampling ticket binding one consumed expected
/// record to one commit; constructed only by [`CloseCore::begin_sample`].
#[derive(Debug)]
pub(crate) struct SampleTicket {
    identity: OpIdentity,
}

/// Move-only accepted-proof value for the later R6 hide entry; no public constructor.
#[derive(Debug)]
pub(crate) struct ReadyProof {
    identity: OpIdentity,
}

impl ReadyProof {
    /// Consumes the proof, returning the accepted identity as plain data for policy descendants.
    pub(super) fn into_identity(self) -> OpIdentity {
        self.identity
    }

    /// PRODUCTION Busy-path helper: rebuilds a proof from an identity the
    /// leaf just matched under the guard, so a Busy decision can hand back
    /// the ONLY move-only proof for a legitimate later retry; it mints no
    /// new authority and stays unreachable outside the policy subtree.
    pub(super) fn from_identity(identity: OpIdentity) -> Self {
        Self { identity }
    }
}

/// Non-owning identity+deadline DATA derived from a genuine record before dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OperationWatch {
    identity: OpIdentity,
    deadline: Instant,
}

impl OperationWatch {
    /// Non-owning data accessor for policy siblings: copies the watch's
    /// identity and deadline as plain values. Fields stay private — no
    /// constructor, no authority, no lock, no guard, no payload.
    pub(super) fn parts(&self) -> (OpIdentity, Instant) {
        (self.identity, self.deadline)
    }
}

/// Data-only classification of one delivered proof result (foreign guard-free facts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProofAssessment {
    Superseded,
    CurrentRefusal,
    Proved {
        admits: bool,
        enabled: bool,
        live: bool,
        quitting: bool,
        notice_seen: bool,
    },
}

/// One begin: the unique ticket, the one-shot quit grant, or `Dead` — no copied verdict authority.
#[derive(Debug)]
pub(crate) enum SampleStart {
    Ticket(SampleTicket),
    Quit(QuitGrant),
    Dead,
}

/// One sampling commit: `Dead` always unchanged; `Settled` is the explicit matched-work
/// consumption with no hide/quit (Superseded or failed permit); Notice/Ready advance.
#[derive(Debug)]
pub(crate) enum ProofDecision {
    Notice(#[allow(dead_code)] NoticeToken),
    Ready(ReadyProof),
    Quit(QuitGrant),
    Settled,
    Dead,
}

/// One expiry observation: `NotDue` mutates nothing; `Dead` matches nothing; `Quit` admits once.
#[derive(Debug)]
pub(crate) enum ExpiryDecision {
    NotDue,
    Quit(QuitGrant),
    Dead,
}

/// Uniform full stamp: an open leaf whose current epoch and retained
/// token equal the record identity's, checked before any deadline.
fn fullstamp(leaf: &LeafState, identity: &OpIdentity) -> bool {
    !leaf.terminal
        && leaf.current_epoch == Some(identity.epoch)
        && leaf.current_token == identity.token
}

/// The exact in-flight proof record: the expected operation under the exact
/// stage/phase correspondence, unreserved, once-stamped. Raw `Idle` ops never match.
fn in_flight_proof(leaf: &LeafState) -> Option<(OpIdentity, Instant)> {
    let stage_phase = match leaf.stage {
        Stage::Proof1 => ClosePhase::Proof1,
        Stage::Proof2 => ClosePhase::Proof2,
        _ => return None,
    };
    let expected = leaf.expected.as_ref()?;
    if expected.identity.phase != stage_phase || expected.required.is_some() {
        return None;
    }
    Some((expected.identity, expected.deadline?))
}

/// The consumed Sampling record: the retained full expected value with no live
/// expected operation, unreserved proof phase, original stamp.
fn sampling_record(leaf: &LeafState) -> Option<(OpIdentity, Instant)> {
    let Stage::Sampling(sampled) = &leaf.stage else {
        return None;
    };
    let proof_phase = sampled.identity.phase;
    if leaf.expected.is_some()
        || (proof_phase != ClosePhase::Proof1 && proof_phase != ClosePhase::Proof2)
        || sampled.required.is_some()
    {
        return None;
    }
    Some((sampled.identity, sampled.deadline?))
}

/// The policy-reserved in-flight record an observer may also address: `Persisting`
/// under its real Persist slot or `MainQueued` under its real Main slot, stamped. Inert
/// until R5/R6 create such records — R5 persistence stamps no deadline.
fn reserved_in_flight(leaf: &LeafState) -> Option<(OpIdentity, Instant)> {
    let (phase, kind) = match leaf.stage {
        Stage::Persisting => (ClosePhase::Persisting, SlotKind::Persist),
        Stage::MainQueued => (ClosePhase::MainQueued, SlotKind::Main),
        _ => return None,
    };
    let expected = leaf.expected.as_ref()?;
    if expected.identity.phase != phase
        || expected.required != Some(kind)
        || leaf.slot(kind) != Some(expected.identity.op)
    {
        return None;
    }
    Some((expected.identity, expected.deadline?))
}

/// The one record a watch may address: the exact in-flight proof, the
/// consumed Sampling record, or a policy-reserved slotted operation.
fn observable_record(leaf: &LeafState) -> Option<(OpIdentity, Instant)> {
    in_flight_proof(leaf)
        .or_else(|| sampling_record(leaf))
        .or_else(|| reserved_in_flight(leaf))
}

/// Maps the one-shot quit latch under the held guard: the first valid stamped
/// admission receives `quit(grant)`, every later one `dead`.
fn quit_or_dead<G>(leaf: &mut LeafState, quit: impl FnOnce(QuitGrant) -> G, dead: G) -> G {
    match leaf.grant_quit() {
        Some(grant) => quit(grant),
        None => dead,
    }
}

impl CloseCore {
    /// Derives the non-owning watch for one genuine handle from the
    /// applicable exact record, read-only before dispatch; returns the
    /// actual stored deadline, never a new budget, moving no authority.
    pub(crate) fn operation_watch(&self, handle: &OpHandle) -> Option<OperationWatch> {
        let leaf = self.lock();
        observable_record(&leaf)
            .filter(|(record, _)| fullstamp(&leaf, record) && *record == handle.identity)
            .map(|(identity, deadline)| OperationWatch { identity, deadline })
    }

    /// Begins one proof sampling under a single leaf guard: only the
    /// in-flight proof rule admits; any mismatch is `Dead` unchanged
    /// and cannot steal a record or mint another ticket. On the
    /// matched original deadline the current quit is admitted once;
    /// otherwise the expected operation is consumed into `Sampling`.
    pub(crate) fn begin_sample(&self, handle: OpHandle, now: Instant) -> SampleStart {
        let mut leaf = self.lock();
        let Some((identity, deadline)) = in_flight_proof(&leaf)
            .filter(|(record, _)| fullstamp(&leaf, record) && *record == handle.identity)
        else {
            return SampleStart::Dead;
        };
        if now >= deadline {
            return quit_or_dead(&mut leaf, SampleStart::Quit, SampleStart::Dead);
        }
        let consumed = leaf
            .expected
            .take()
            .expect("the matched expectation is present");
        leaf.stage = Stage::Sampling(consumed);
        SampleStart::Ticket(SampleTicket { identity })
    }

    /// Commits one sampling under a single leaf guard: the Sampling
    /// full stamp and retained ORIGINAL deadline are revalidated before
    /// assessment classification. Expired current work admits the one
    /// quit before provenance; unexpired Superseded and failed paired
    /// admission consume only the matched work to `Idle`; refusal or
    /// gate refusal admits quit once; unseen accepted Proof1 mints the
    /// notice here; seen Proof1 and any accepted Proof2 advance to `Ready`.
    pub(crate) fn commit_sample(
        &self,
        ticket: SampleTicket,
        result: ProofAssessment,
        now: Instant,
    ) -> ProofDecision {
        let mut leaf = self.lock();
        let Some((identity, deadline)) = sampling_record(&leaf)
            .filter(|(record, _)| fullstamp(&leaf, record) && *record == ticket.identity)
        else {
            return ProofDecision::Dead;
        };
        if now >= deadline {
            return quit_or_dead(&mut leaf, ProofDecision::Quit, ProofDecision::Dead);
        }
        match result {
            ProofAssessment::Superseded => {
                leaf.reset_continuation();
                ProofDecision::Settled
            }
            ProofAssessment::CurrentRefusal => {
                quit_or_dead(&mut leaf, ProofDecision::Quit, ProofDecision::Dead)
            }
            ProofAssessment::Proved {
                admits,
                enabled,
                live,
                quitting,
                notice_seen,
            } => {
                if !admits {
                    leaf.reset_continuation();
                    return ProofDecision::Settled;
                }
                if !enabled || !live || quitting {
                    return quit_or_dead(&mut leaf, ProofDecision::Quit, ProofDecision::Dead);
                }
                if identity.phase == ClosePhase::Proof1 && !notice_seen {
                    // WI-953: readiness is re-read under this SAME leaf
                    // guard immediately before the unseen Notice mint —
                    // a consumer lost since the ask cannot leave an
                    // unseen notice behind. The definitive negative uses
                    // the existing causal quit arm; seen-path closings
                    // stay with the main hide admission's own gate.
                    if !leaf.consumer_ready() {
                        return quit_or_dead(&mut leaf, ProofDecision::Quit, ProofDecision::Dead);
                    }
                    let ask_pipeline = Pipeline {
                        epoch: identity.epoch,
                    };
                    match leaf.mint_notice(&ask_pipeline) {
                        Ok(token) => {
                            leaf.stage = Stage::Notice;
                            ProofDecision::Notice(token)
                        }
                        Err(CloseRefusal::Closed) => {
                            quit_or_dead(&mut leaf, ProofDecision::Quit, ProofDecision::Dead)
                        }
                        // Unreachable after the full-stamp admission;
                        // never silently treated as success.
                        Err(CloseRefusal::NoPipeline | CloseRefusal::Busy) => ProofDecision::Dead,
                    }
                } else {
                    leaf.stage = Stage::Ready(identity);
                    ProofDecision::Ready(ReadyProof { identity })
                }
            }
        }
    }

    /// Observes one deadline expiry under a single leaf guard: the
    /// applicable exact record must match the watch's full stamp and
    /// exact stored original deadline before any time test; mismatch
    /// is `Dead`, before the deadline `NotDue`, at/after it quit once.
    pub(crate) fn expire(&self, watch: OperationWatch, now: Instant) -> ExpiryDecision {
        let mut leaf = self.lock();
        let Some((_, deadline)) = observable_record(&leaf).filter(|(record, stored)| {
            fullstamp(&leaf, record) && *record == watch.identity && *stored == watch.deadline
        }) else {
            return ExpiryDecision::Dead;
        };
        if now < deadline {
            return ExpiryDecision::NotDue;
        }
        quit_or_dead(&mut leaf, ExpiryDecision::Quit, ExpiryDecision::Dead)
    }
}

#[cfg(test)]
#[path = "close_policy_sampling_tests.rs"]
mod tests;
