// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application tracker's private checkpoint codec (WI-763): a versioned,
//! key-only V1 format carrying exactly the tracker's last-known row map —
//! per row the CR identity (namespace, name) and its three raw occurrence
//! marks `heldSince`, `ledgerFirstSeen`, `ledgerLastSeen` — and nothing
//! else. `lastKnown` is `null` for the never-comparable fresh state and an
//! array (possibly empty) for any comparable history: the two are values of
//! one key, never the same capsule, because the first-known-bad baseline
//! rule reads the difference.
//!
//! Keys only, never diagnostics: a [`DegradedFact`][super::DegradedFact]'s
//! or [`RecoveredFact`][super::RecoveredFact]'s cause words, registrations,
//! counts, naming state and the caller's `found_at` stay out entirely; the
//! marks are OPAQUE identity strings — raw whitespace allowed, never
//! trimmed, compared as strings only, never parsed or aged here.
//! `ledgerLastSeen` rides by design: it is the essential persisted context
//! Core's 24 h horizon consumes after a restart, not a discardable
//! non-identity. The tracker and its facts stay unserializable; only the
//! private DTOs derive serde. The target remains a caller identity key, not
//! a general secret-admission proof.
//!
//! Strict, fail-closed decode: the three root keys and all five row keys
//! are required — `null` is a value for the three marks, a missing key is
//! always an error — and unknown fields, duplicate keys, positional arrays
//! and wrong types are refused through the shared map-only root guard, so
//! duplicates are never normalized away. The rows decode as an ordered
//! sequence FIRST and only then fold into the keyed map, so the same
//! complete identity twice — even under different marks — is refused
//! instead of silently lost. No `serde(default)`, no fresh fallback: bad
//! bytes never invent a state.
//!
//! The state rules, shared by export and restore: every mark that is
//! present is nonempty, the namespace and name are nonempty, a ledger pair
//! is always both marks or neither, and every row carries a channel — a
//! hold, or the full ledger pair. The export runs the same validator a
//! restored candidate must pass, so the bytes and the restore gate can
//! never disagree.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded and
//! checked before anything commits, and the target gate stands between the
//! whole validation and the one commit, never ahead of it. A fresh tracker
//! (`lastKnown` null) adopts the exact restored map; a tracker holding any
//! comparable history accepts only its identically decoded map back —
//! unknown readings AFTER such a history keep it, while an unknown-only
//! history from the start is still the fresh `null` — all three marks
//! included, JSON row order and spacing aside: a fresh reset, a null clear,
//! a missing row, a respelled or trimmed mark is a different restore and is
//! refused, because the source observe rule never re-spells a mark either.
//! Every error leaves the whole state and the export bytes untouched, and no
//! observation is recorded by a restore.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};

use super::{AppKey, AppTracker, RowMarks};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field, a non-object root or
    /// row, or the same complete identity twice.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// A fully valid candidate (the whole decode, schema and state already
    /// passed) answers for another target; this tracker never adopts it.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach (an empty identity
    /// or mark, a half ledger pair, a channel-less row), or a tracker
    /// holding knowledge is handed anything but its identically decoded
    /// map: never adopted, never a rollback or a rewrite.
    InvalidState,
}

/// Reads a nullable key strictly: `null` is `None`, a value is `Some`, and
/// the `deserialize_with` attribute makes a missing key an error instead of
/// serde's implicit missing-`Option` default; this helper sees present values.
fn null_or_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// One row's private V1 keys: the identity pair and the three raw marks,
/// every key required and `null` a value for each mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AppRowV1 {
    namespace: String,
    name: String,
    #[serde(deserialize_with = "null_or_some")]
    held_since: Option<String>,
    #[serde(deserialize_with = "null_or_some")]
    ledger_first_seen: Option<String>,
    #[serde(deserialize_with = "null_or_some")]
    ledger_last_seen: Option<String>,
}

/// The private V1 checkpoint: exactly three required camelCase root keys —
/// the pinned version, the target, and the last-known rows as `null` (never
/// comparable) or an array of row objects (possibly empty). The
/// `deserialize_with` attribute keeps a missing `lastKnown` key an error:
/// serde's implicit missing-`Option` default never applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AppCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some")]
    last_known: Option<Vec<Object<AppRowV1>>>,
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<AppCheckpointV1, AppCheckpointError> {
    let Object(candidate): Object<AppCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| AppCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(AppCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The state rules, shared by export and restore: nonempty identity parts
/// and present marks, whole ledger pairs, a channel per row, and every
/// identity at most once. Raw whitespace is a mark; a present EMPTY mark is
/// INVALID, never read as absence. No new rule grows here.
fn validate(candidate: &AppCheckpointV1) -> Result<(), AppCheckpointError> {
    let rows = candidate.last_known.as_deref().unwrap_or(&[]);
    for Object(row) in rows {
        if row.namespace.is_empty() || row.name.is_empty() {
            return Err(AppCheckpointError::InvalidState);
        }
        let marks = [
            &row.held_since,
            &row.ledger_first_seen,
            &row.ledger_last_seen,
        ];
        for mark in marks {
            if mark.as_deref() == Some("") {
                return Err(AppCheckpointError::InvalidState);
            }
        }
        match (
            row.ledger_first_seen.as_deref(),
            row.ledger_last_seen.as_deref(),
        ) {
            (Some(_), None) | (None, Some(_)) => {
                return Err(AppCheckpointError::InvalidState);
            }
            _ => {}
        }
        if row.held_since.is_none() && row.ledger_first_seen.is_none() {
            return Err(AppCheckpointError::InvalidState);
        }
    }
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for Object(row) in rows {
        if !seen.insert((row.namespace.as_str(), row.name.as_str())) {
            return Err(AppCheckpointError::InvalidEncoding);
        }
    }
    Ok(())
}

/// The tracker's current state as checkpoint keys: the exact identity and
/// mark triple per row in the map's own key order, nothing derived and
/// nothing left out.
fn keys_of(tracker: &AppTracker) -> AppCheckpointV1 {
    AppCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        last_known: tracker.state.as_ref().map(|rows| {
            rows.iter()
                .map(|(key, marks)| {
                    Object(AppRowV1 {
                        namespace: key.namespace.clone(),
                        name: key.name.clone(),
                        held_since: marks.held_since.clone(),
                        ledger_first_seen: marks.ledger_first_seen.clone(),
                        ledger_last_seen: marks.ledger_last_seen.clone(),
                    })
                })
                .collect()
        }),
    }
}

impl AppTracker {
    /// This tracker's last-known map as versioned, key-only checkpoint
    /// bytes: per row the CR identity and the three raw occurrence marks —
    /// never a diagnostic payload, never a fact, never the report. `null`
    /// is the value while no comparable read has happened. A state the
    /// machine cannot reach is refused instead of persisted. No event is
    /// emitted, no file is touched, and the bytes leave only as the return
    /// value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, AppCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| AppCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded and validated first, and the target must match this
    /// tracker before the one commit. A fresh tracker adopts the exact
    /// restored map — `null` keeping it fresh, an empty or filled array
    /// becoming its comparable history; a tracker already holding knowledge
    /// accepts only its identically decoded map back (an idempotent
    /// re-restore), and any different valid checkpoint is
    /// [`AppCheckpointError::InvalidState`] — a live tracker never rolls
    /// back, never resets, and never loses an absorbed mark, so the
    /// retained rows, the held dominance and the ledger context all survive
    /// a restart whole. Every error leaves the whole state and the export
    /// bytes untouched; no event is emitted. File I/O stays with the
    /// caller: bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), AppCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(AppCheckpointError::TargetMismatch);
        }
        let restored: Option<BTreeMap<AppKey, RowMarks>> = candidate.last_known.map(|rows| {
            rows.into_iter()
                .map(|Object(row)| {
                    (
                        AppKey {
                            namespace: row.namespace,
                            name: row.name,
                        },
                        RowMarks {
                            held_since: row.held_since,
                            ledger_first_seen: row.ledger_first_seen,
                            ledger_last_seen: row.ledger_last_seen,
                        },
                    )
                })
                .collect()
        });
        if self.state.is_none() {
            self.state = restored;
            return Ok(());
        }
        if restored != self.state {
            return Err(AppCheckpointError::InvalidState);
        }
        Ok(())
    }
}
