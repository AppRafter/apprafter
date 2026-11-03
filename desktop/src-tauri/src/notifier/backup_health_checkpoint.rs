// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup health tracker's private checkpoint codec (WI-758): a
//! versioned, key-only V1 format carrying exactly the tracker's four state
//! fields — the target, the two independent knowledge flags (each `null`
//! where nothing is known) and the shared occurrence counter — plus the
//! format version.
//!
//! Keys only, never diagnostics: a [`BackupFailedFact`][super::BackupFailedFact]'s raw
//! reason/since/verdict context and every dropped UI-error payload stay out
//! by construction — only these five scalars ride. The tracker and its facts
//! stay unserializable; only the private DTO derives serde. The target
//! remains a caller identity key, not a general secret-admission proof.
//!
//! Strict, fail-closed decode: all five keys are required — a missing key is
//! an error even for the nullable flags, whose `null` is a value — and
//! unknown fields, duplicate fields, non-bool flags and non-integer counters
//! are refused. No `serde(default)`, no fresh fallback: bad bytes never
//! invent a state. A counter of `0` and of `u64::MAX` is a value.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded,
//! schema-checked and state-checked before anything commits, and the target
//! must match before the one commit. A fully fresh tracker — both flags
//! `null` and a zero counter — adopts the exact restored keys; a tracker
//! holding any knowledge accepts only its identically decoded keys back
//! (field order and whitespace aside): a held flag is never cleared or
//! replaced, history never rolls back, and an enabled-with-unknown-health
//! state is deliberately non-fresh. Every error leaves the whole state and
//! the export bytes untouched, and no observation is recorded by a restore.
//!
//! The states that can be exported are exactly the ones the tracker's own
//! rules reach: unknown enabled knowledge demands unknown failure knowledge
//! and an empty counter, known-disabled demands known-not-failing with any
//! history, and known failing demands its history. The test-only occurrence
//! seed can hold a state the rules never reach (`null`/`null` with
//! history); such keys are refused on export and on restore alike — no seed
//! special case exists.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use serde::{Deserialize, Deserializer, Serialize};

use super::BackupHealthTracker;

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupHealthCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field, or a non-bool flag.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; this tracker never adopts them.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach (the test-only
    /// seed shape included), or a holding tracker is handed different valid
    /// keys: never adopted, never a rollback.
    InvalidState,
}

/// Reads a nullable flag strictly: `null` is `None`, a value is `Some`, and
/// the deserialize_with attribute makes a missing key an error instead of
/// serde's implicit missing-Option default; this helper sees present values.
fn null_or_some_flag<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<bool>::deserialize(deserializer)
}

/// The private V1 checkpoint: exactly five required camelCase keys, `null`
/// allowed only where the knowledge is truly absent — the two flags — and
/// never a stand-in for a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HealthCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some_flag")]
    last_known_enabled: Option<bool>,
    #[serde(deserialize_with = "null_or_some_flag")]
    last_known_failing: Option<bool>,
    occurrences: u64,
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<HealthCheckpointV1, BackupHealthCheckpointError> {
    let Object(candidate): Object<HealthCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| BackupHealthCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(BackupHealthCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The states the real tracker reaches, from its own source rules: unknown
/// enabled knowledge means unknown failure knowledge and an empty counter
/// (a missing view changes nothing), a known-disabled view knows not
/// failing with any history, an enabled unknown health stays unknown with
/// an empty counter, known failing carries its history, and known
/// not-failing carries any history. Every counter value is a value; only
/// these impossible shapes are refused (the test-only seed's `null`/`null`
/// history among them).
fn validate(candidate: &HealthCheckpointV1) -> Result<(), BackupHealthCheckpointError> {
    match (candidate.last_known_enabled, candidate.last_known_failing) {
        (None, None) if candidate.occurrences == 0 => Ok(()),
        (None, _) => Err(BackupHealthCheckpointError::InvalidState),
        (Some(false), Some(false)) => Ok(()),
        (Some(false), _) => Err(BackupHealthCheckpointError::InvalidState),
        (Some(true), None) if candidate.occurrences == 0 => Ok(()),
        (Some(true), None) => Err(BackupHealthCheckpointError::InvalidState),
        (Some(true), Some(false)) => Ok(()),
        (Some(true), Some(true)) if candidate.occurrences > 0 => Ok(()),
        (Some(true), Some(true)) => Err(BackupHealthCheckpointError::InvalidState),
    }
}

/// The tracker's current state as checkpoint keys: the exact four state
/// fields plus the format version, nothing derived and nothing left out.
fn keys_of(tracker: &BackupHealthTracker) -> HealthCheckpointV1 {
    HealthCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        last_known_enabled: tracker.last_known_enabled,
        last_known_failing: tracker.last_known_failing,
        occurrences: tracker.occurrences,
    }
}

impl BackupHealthTracker {
    /// This tracker's state as versioned, key-only checkpoint bytes: the
    /// target, the two knowledge flags (`null` where nothing is known) and
    /// the shared occurrence counter — never a fact, a report or a raw
    /// failing context. A state the tracker's own rules cannot reach (the
    /// test-only seed's shape) is refused instead of persisted. No
    /// observation is recorded, no event is emitted and no file is touched;
    /// the bytes leave only as the return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, BackupHealthCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| BackupHealthCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded, schema-checked and state-checked first, and the
    /// target must match this tracker before the one commit. A fully fresh
    /// tracker — both flags `null` and a zero counter — adopts the exact
    /// restored keys; a tracker holding any knowledge accepts only its
    /// identically decoded keys back (an idempotent re-restore, key order
    /// and whitespace notwithstanding): any other valid checkpoint is
    /// [`BackupHealthCheckpointError::InvalidState`] — a held flag is never
    /// cleared or replaced, and history never rolls back. Every error
    /// leaves the whole state and the export bytes untouched; no observation
    /// is recorded and no event is emitted. File I/O stays with the caller:
    /// bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), BackupHealthCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(BackupHealthCheckpointError::TargetMismatch);
        }
        let current = keys_of(self);
        let fresh = current.last_known_enabled.is_none()
            && current.last_known_failing.is_none()
            && current.occurrences == 0;
        if !fresh && candidate != current {
            return Err(BackupHealthCheckpointError::InvalidState);
        }
        self.last_known_enabled = candidate.last_known_enabled;
        self.last_known_failing = candidate.last_known_failing;
        self.occurrences = candidate.occurrences;
        Ok(())
    }
}
