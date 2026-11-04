// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The saved per-target engine observation's state (WI-803, ADR 0071): the
//! one [`SavedObservation`] the store holds per target — the engine's own
//! checkpoint bytes verbatim, the minted per-target epoch and the two
//! caller-owned stamps — plus the [`ObservationCommit`] candidate and the
//! commit outcome of the combined events+observation replacement. The
//! checkpoint bytes are never parsed here and never rendered: their whole
//! strict validation is the engine's own fresh restore at the caller's
//! declared positive cadence, the accepted canonical gate. Loading
//! validates only what no store could produce (a zero epoch, a duplicated
//! target); everything else is the engine's strict restore at read or
//! commit time. Nothing here touches a file, a clock or a counter: the
//! store's own leaf drives them, this file only shapes and validates
//! values.

use std::collections::BTreeMap;

use super::super::engine::TargetEngine;
use super::InboxError;

/// The load-time validation cadence: any positive value validates a whole
/// engine frame — every child adopts the exact restored state whatever
/// positive cadence its keys carry (the configured cadence is the caller's
/// number, not history) — so the load gate runs on this declared positive
/// constant, while the read and commit gates run on the caller's own
/// declared cadence.
const LOAD_VALIDATION_CADENCE_MS: u64 = 1;

/// One target's saved engine observation, as loaded and as committed: the
/// target's own validated checkpoint bytes (carried verbatim for the
/// engine's own restore — never re-encoded), the per-target commit epoch
/// and the two caller-owned stamps. A stamp is `None` only for a genuine
/// never-checked/never-contacted answer (the file's explicit null); some
/// value — zero included, distinct from null — is the caller's stamp. No
/// raw report, free-form diagnostic or credential rides any field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedObservation {
    /// The exact target this observation answers for (its map key).
    pub target: String,
    /// The target's commit epoch: minted at 1 by this store, advanced once
    /// per successful combined commit — the minimal freshness token a
    /// stale writer compares before its commit is accepted.
    pub epoch: u64,
    /// The engine's own checkpoint bytes, verbatim.
    pub checkpoint: Vec<u8>,
    /// The caller's last actual-check stamp; `None` is never checked.
    pub checked_at: Option<u64>,
    /// The caller's last-contact stamp; `None` is never contacted.
    pub last_contact: Option<u64>,
}

/// One target's observation candidate for a combined commit: the engine's
/// own `checkpoint()` bytes carried verbatim, the declared positive
/// cadence the candidate is validated at, the two stamps (`None` is the
/// genuine never-checked/never-contacted answer), and the epoch this
/// caller saw — `None` only where the target has no saved observation
/// yet. The store validates the candidate whole and gates on the epoch
/// before anything is mutated; a mismatch refuses the whole commit.
pub struct ObservationCommit<'a> {
    /// The target the candidate answers for, exactly as the engine was
    /// built for it.
    pub target: &'a str,
    /// The target's current positive configured cadence: the fresh
    /// engine's restore gate.
    pub effective_cadence_ms: u64,
    /// The engine's own checkpoint bytes, verbatim.
    pub checkpoint: &'a [u8],
    /// The caller's last actual-check stamp; `None` is never checked.
    pub checked_at: Option<u64>,
    /// The caller's last-contact stamp; `None` is never contacted.
    pub last_contact: Option<u64>,
    /// The saved epoch this commit rebases, or `None` for a target with no
    /// saved observation yet.
    pub expected_epoch: Option<u64>,
}

/// What one combined commit persisted: the batch's per-row outcomes, and
/// the target's minted epoch — the token the caller's next commit names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOutcome {
    /// One outcome per input, exactly [`super::AppendOutcome`]'s rules.
    pub events: Vec<super::AppendOutcome>,
    /// The saved observation's new epoch (always minted: an events-empty
    /// commit still checkpoints).
    pub epoch: u64,
}

/// Hydrates the decoded frames into the sorted per-target map: epochs
/// positive, targets unique, and EVERY loaded checkpoint validated as a
/// strict whole engine frame (the fresh restore at the declared positive
/// cadence) — anything else is a state no store could produce, refused
/// whole, never defaulted. A file carrying one failing checkpoint refuses
/// every operation, exactly like any other corrupt byte shape.
pub(super) fn hydrate(
    frames: Vec<SavedObservation>,
) -> Result<BTreeMap<String, SavedObservation>, InboxError> {
    let mut map = BTreeMap::new();
    for frame in frames {
        if frame.epoch == 0 {
            return Err(InboxError::InvalidState);
        }
        validate_saved(&frame.target, &frame.checkpoint, LOAD_VALIDATION_CADENCE_MS)?;
        if map.insert(frame.target.clone(), frame).is_some() {
            return Err(InboxError::InvalidState);
        }
    }
    Ok(map)
}

/// Validates a COMMIT's candidate checkpoint bytes at the caller's
/// declared positive cadence: any failure is the caller's invalid input,
/// refused whole before anything is read or written.
pub(super) fn validate_candidate(
    target: &str,
    checkpoint: &[u8],
    effective_cadence_ms: u64,
) -> Result<(), InboxError> {
    run(
        target,
        checkpoint,
        effective_cadence_ms,
        InboxError::InvalidInput,
    )
}

/// Validates a SAVED checkpoint — at load, on this declared positive
/// constant, or at a read's caller-declared cadence: any failure is the
/// coded invalid state, a file no store could have written.
pub(super) fn validate_saved(
    target: &str,
    checkpoint: &[u8],
    effective_cadence_ms: u64,
) -> Result<(), InboxError> {
    run(
        target,
        checkpoint,
        effective_cadence_ms,
        InboxError::InvalidState,
    )
}

/// The shared strict gate: a fresh engine for exactly `target` restores
/// the bytes whole — every frame key, child and target strict — or the
/// given coded refusal answers and the bytes are dead. A zero cadence (or
/// an unusable construction) is always the caller's invalid input. One
/// coded unit per path, never the engine's own taxonomy, a message or a
/// byte echo.
fn run(
    target: &str,
    checkpoint: &[u8],
    effective_cadence_ms: u64,
    refused: InboxError,
) -> Result<(), InboxError> {
    let mut engine =
        TargetEngine::new(target, effective_cadence_ms).map_err(|_| InboxError::InvalidInput)?;
    engine.restore_checkpoint(checkpoint).map_err(|_| refused)
}
