// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup completion tracker's private checkpoint codec (WI-760): a
//! versioned, key-only V1 format carrying exactly the tracker's state — the
//! target and the highest known valid success instant in its raw spelling
//! (`null` while nothing is baselined) — plus the format version.
//!
//! Keys only, never diagnostics: whole [`CompletionFact`][super::CompletionFact]
//! records and the caller's `found_at` stay out; the latest raw last-success
//! mark is exactly the `highest` key. No UI-error payload is retained.
//! The tracker and its facts stay unserializable; only the private DTO derives
//! serde. The target remains a caller identity key, not a general
//! secret-admission proof.
//!
//! Strict, fail-closed decode: all three keys are required — a missing key is
//! an error even for the nullable `highest`, whose `null` is a value — and
//! unknown fields, duplicate fields, positional root arrays and wrong types
//! are refused. No `serde(default)`, no fresh fallback: bad bytes never
//! invent a state.
//!
//! A held `highest` must be exactly what the tracker's own observation rule
//! can hold: nonempty and dateable, proven by comparing the stamp with itself
//! through the existing [`compare_stamps`][super::compare_stamps] (an
//! unparseable stamp has no order, so no custom parser, trim or normalization
//! grows here). The export runs the same validator a restored candidate must
//! pass, so the bytes and the restore gate can never disagree.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded,
//! schema-checked and state-checked before anything commits, and the target
//! must match before the one commit. A fresh tracker — never baselined, an
//! all-unknown read history included — adopts the exact restored keys; a
//! tracker holding a highest accepts only its identically decoded raw string
//! back (JSON field order, whitespace and string escapes aside): `null`, an
//! older or newer instant, or even the same instant spelled with a different
//! offset is a different restore and is refused — the raw spelling is the
//! identity, and the source observe rule never re-spells its cursor either.
//! Every error leaves the whole state and the export bytes untouched, and no
//! observation is recorded by a restore.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer, Serialize};

use super::compare_stamps;
use super::BackupCompletionTracker;

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupCompletionCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field, a non-object root or a
    /// non-string highest.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; this tracker never adopts them.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach (an empty or
    /// undateable highest), or a holding tracker is handed anything but its
    /// identically decoded raw highest back: never adopted, never a rewrite.
    InvalidState,
}

/// Reads a nullable stamp strictly: `null` is `None`, a value is `Some`, and
/// the deserialize_with attribute makes a missing key an error instead of
/// serde's implicit missing-Option default; this helper sees present values.
fn null_or_some_stamp<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

/// The private V1 checkpoint: exactly three required keys, `null` allowed only
/// where nothing is baselined yet — never a stand-in for a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CompletionCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some_stamp")]
    highest: Option<String>,
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<CompletionCheckpointV1, BackupCompletionCheckpointError> {
    let Object(candidate): Object<CompletionCheckpointV1> = serde_json::from_slice(bytes)
        .map_err(|_| BackupCompletionCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(BackupCompletionCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The one state rule, shared by export and restore: a held highest stamp must
/// be exactly what the tracker's own observation rule can hold — nonempty and
/// dateable through the existing [`compare_stamps`] self-comparison. No new
/// parser, no trim, no normalization, no age or horizon.
fn validate(candidate: &CompletionCheckpointV1) -> Result<(), BackupCompletionCheckpointError> {
    match candidate.highest.as_deref() {
        None => Ok(()),
        Some(stamp) if !stamp.is_empty() => match compare_stamps(stamp, stamp) {
            Some(Ordering::Equal) => Ok(()),
            _ => Err(BackupCompletionCheckpointError::InvalidState),
        },
        Some(_) => Err(BackupCompletionCheckpointError::InvalidState),
    }
}

/// The tracker's current state as checkpoint keys: the exact two state fields
/// plus the format version, nothing derived and nothing left out.
fn keys_of(tracker: &BackupCompletionTracker) -> CompletionCheckpointV1 {
    CompletionCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        highest: tracker.highest.clone(),
    }
}

impl BackupCompletionTracker {
    /// This tracker's state as versioned, key-only checkpoint bytes: the
    /// target and the highest known valid success instant in its raw spelling
    /// (`null` while nothing is baselined) — never a completion fact, its
    /// `found_at`, a report or a diagnostic payload. Validated by the same
    /// rule a restored candidate must pass. No observation is recorded, no
    /// event is emitted and no file is touched; the bytes leave only as the
    /// return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, BackupCompletionCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| BackupCompletionCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate is
    /// fully decoded, schema-checked and state-checked first, and the target
    /// must match this tracker before the one commit. A fresh tracker — never
    /// baselined, an all-unknown read history included — adopts the exact
    /// restored keys; a tracker holding a highest accepts only its
    /// identically decoded raw string back (JSON field order, whitespace and
    /// string escapes aside): even the same instant with another offset
    /// spelling is [`BackupCompletionCheckpointError::InvalidState`] — the
    /// cursor is never cleared, rewritten or re-spelled, and history never
    /// rolls back. Every error leaves the whole state and the export bytes
    /// untouched; no observation is recorded and no event is emitted. File
    /// I/O stays with the caller: bytes in, state out.
    pub fn restore_checkpoint(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), BackupCompletionCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(BackupCompletionCheckpointError::TargetMismatch);
        }
        match self.highest.as_deref() {
            // Fresh, however many unknown readings came first: the restored
            // keys are valid, so they become the adopted state — `null`
            // included, which simply stays fresh.
            None => self.highest = candidate.highest,
            // Holding: only the identically decoded raw highest restores.
            Some(highest) => {
                if candidate.highest.as_deref() != Some(highest) {
                    return Err(BackupCompletionCheckpointError::InvalidState);
                }
            }
        }
        Ok(())
    }
}
