// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup integrity tracker's private checkpoint codec (WI-761): a
//! versioned, key-only V1 format carrying exactly the tracker's state — the
//! target, the baseline flag and the last known bad mark (`null` is a value
//! twice over: while nothing is baselined, and just as validly for a
//! known-true baseline with no prior bad mark) — plus the format version.
//!
//! Keys only, never diagnostics: an [`IntegrityFailedFact`][super::IntegrityFailedFact]'s
//! raw reason and the caller's `found_at` stay out — the raw mark is exactly
//! the `lastKnownBadMark` key, and it is OPAQUE: never compared as a date,
//! trimmed or normalized, unlike the completion cursor. Marks are compared
//! by exact STRING equality, never by date ordering: an older, newer or
//! undateable spelling is simply another key, because the observe rule
//! never ordered them either. The tracker and its facts stay unserializable;
//! only the private DTO derives serde. The target remains a caller identity
//! key, not a general secret-admission proof.
//!
//! Strict, fail-closed decode: all four keys are required — a missing key is
//! an error even for the nullable mark, whose `null` is a value — and
//! unknown fields, duplicate fields, positional root arrays, a non-bool
//! baseline and a non-string mark are refused. No `serde(default)`, no fresh
//! fallback: bad bytes never invent a state.
//!
//! The one state rule, shared by export and restore: a `false` baseline
//! never carries a mark, `true` with `null` is the valid known-false
//! history, and a held mark is nonempty — raw whitespace allowed. The
//! export runs the same validator a restored candidate must pass, so the
//! bytes and the restore gate can never disagree.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded,
//! schema-checked and state-checked before anything commits, and the target
//! must match before the one commit. A fresh tracker — never baselined, an
//! all-unknown read history included — adopts the exact restored keys; a
//! tracker holding any knowledge accepts only its identically decoded keys
//! back (JSON field order, whitespace and string escapes aside): a fresh
//! reset, a null clear, a different mark or even the same instant in another
//! spelling is a different restore and is refused — the raw spelling is the
//! identity, and the source observe rule never re-spells its mark either.
//! Every error leaves the whole state and the export bytes untouched, and no
//! observation is recorded by a restore.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use serde::{Deserialize, Deserializer, Serialize};

use super::BackupIntegrityTracker;

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupIntegrityCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field, a non-object root or a
    /// non-string mark.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// A fully valid candidate (the whole decode, schema and state already
    /// passed) answers for another target; this tracker never adopts it.
    /// The target gate stands between the decode and the one commit, never
    /// ahead of state validation.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach (a mark under a
    /// false baseline, an empty mark), or a holding tracker is handed
    /// anything but its identically decoded keys back: never adopted, never
    /// a rollback or a rewrite.
    InvalidState,
}

/// Reads a nullable mark strictly: `null` is `None`, a value is `Some`, and
/// the deserialize_with attribute makes a missing key an error instead of
/// serde's implicit missing-Option default; this helper sees present values.
fn null_or_some_mark<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

/// The private V1 checkpoint: exactly four required camelCase keys, `null`
/// a real value both for a false baseline with no knowledge and for a
/// known-true baseline with no prior bad mark — never a stand-in for a
/// missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct IntegrityCheckpointV1 {
    version: u8,
    target: String,
    baseline_known: bool,
    #[serde(deserialize_with = "null_or_some_mark")]
    last_known_bad_mark: Option<String>,
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<IntegrityCheckpointV1, BackupIntegrityCheckpointError> {
    let Object(candidate): Object<IntegrityCheckpointV1> = serde_json::from_slice(bytes)
        .map_err(|_| BackupIntegrityCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(BackupIntegrityCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The one state rule, shared by export and restore: a `false` baseline
/// never carries a mark, and a held mark is nonempty — raw whitespace
/// allowed, never trimmed, compared or parsed as a date. No new rule grows
/// here.
fn validate(candidate: &IntegrityCheckpointV1) -> Result<(), BackupIntegrityCheckpointError> {
    match (
        candidate.baseline_known,
        candidate.last_known_bad_mark.as_deref(),
    ) {
        (false, Some(_)) => Err(BackupIntegrityCheckpointError::InvalidState),
        (true, Some("")) => Err(BackupIntegrityCheckpointError::InvalidState),
        _ => Ok(()),
    }
}

/// The tracker's current state as checkpoint keys: the exact three state
/// fields plus the format version, nothing derived and nothing left out.
fn keys_of(tracker: &BackupIntegrityTracker) -> IntegrityCheckpointV1 {
    IntegrityCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        baseline_known: tracker.baseline_known,
        last_known_bad_mark: tracker.last_known_bad_mark.clone(),
    }
}

impl BackupIntegrityTracker {
    /// This tracker's state as versioned, key-only checkpoint bytes: the
    /// target, the baseline flag and the last known bad mark — a `null`
    /// mark that is itself a value, both while nothing is baselined and
    /// for a known-true baseline with no prior bad mark — never an
    /// integrity fact, its raw reason, its `found_at` or a diagnostic
    /// payload. Validated by the same rule a restored candidate must pass.
    /// No observation is recorded, no event is emitted and no file is
    /// touched; the bytes leave only as the return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, BackupIntegrityCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| BackupIntegrityCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded, schema-checked and state-checked first, and the
    /// target must match this tracker before the one commit. A fresh
    /// tracker — never baselined, an all-unknown read history included —
    /// adopts the exact restored keys: a `false`/`null` fresh capsule, a
    /// known-false `true`/`null` history with no prior bad mark, or a held
    /// mark, all exactly as decoded. A tracker holding any knowledge
    /// accepts only its identically decoded keys back (JSON field order,
    /// whitespace and string escapes aside): a fresh reset, a null clear, a
    /// different mark or the same instant in another spelling is
    /// [`BackupIntegrityCheckpointError::InvalidState`] — the raw spelling
    /// is the identity, the mark is never cleared or rewritten, and history
    /// never rolls back. Every error leaves the whole state and the export
    /// bytes untouched; no observation is recorded and no event is emitted.
    /// File I/O stays with the caller: bytes in, state out.
    pub fn restore_checkpoint(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), BackupIntegrityCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(BackupIntegrityCheckpointError::TargetMismatch);
        }
        let fresh = !self.baseline_known && self.last_known_bad_mark.is_none();
        if !fresh
            && (candidate.baseline_known != self.baseline_known
                || candidate.last_known_bad_mark != self.last_known_bad_mark)
        {
            return Err(BackupIntegrityCheckpointError::InvalidState);
        }
        self.baseline_known = candidate.baseline_known;
        self.last_known_bad_mark = candidate.last_known_bad_mark;
        Ok(())
    }
}
