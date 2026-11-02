// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approval tracker's private checkpoint codec (WI-747): a versioned,
//! key-only V1 format carrying exactly the tracker's state keys — the
//! target and the last-known subject set as `null` or an array of the exact
//! `namespace`/`name`/`created` triples — and nothing else.
//!
//! Keys only, never diagnostics: a subject's identity pieces ride as the
//! raw, opaque, nonempty strings exactly as the tracker stored them — no
//! date is parsed, trimmed or validated, and no classification, reason or
//! report is stored. The target remains a caller identity key, not a
//! general secret-admission proof. Facts and the tracker stay
//! unserializable; only the private DTO derives serde.
//!
//! Strict, fail-closed decode: all three root keys are required — a missing
//! key is an error even for the nullable `lastKnown`, whose `null` is a
//! value, never a stand-in for a missing key — and unknown fields,
//! duplicate fields and mistyped pieces are refused.
//!
//! Validated, atomic restore: the candidate is fully decoded and checked
//! against the target and the fresh-or-identical rule before anything
//! commits. A fresh tracker (never comparable) adopts the exact decoded
//! set — the known-empty one included; a tracker already holding a known
//! set accepts only the identical decoded set back, however the JSON rows
//! are ordered or spaced, and never rolls back to `None` or to a different
//! set. Every error leaves the old state and the export bytes untouched,
//! and no event is emitted on either direction.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize};

use super::{ApprovalTracker, PlanSubject};

/// Require named objects, not serde's alternate positional struct arrays.
/// MapAccess is forwarded directly: duplicate keys must not be normalized away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a named JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types,
    /// a missing or duplicated key, or an unknown field.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; this tracker never adopts them.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach — an empty
    /// identity piece, a duplicate complete triple, or a non-fresh tracker
    /// handed a different valid set: never adopted, never a rollback.
    InvalidState,
}

/// One saved subject row: exactly the three required identity keys, raw and
/// opaque — nothing else rides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubjectKey {
    namespace: String,
    name: String,
    created: String,
}

/// The private V1 checkpoint: exactly three required camelCase keys, `null`
/// allowed only where the state is truly absent — the whole last-known set —
/// and never a stand-in for a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ApprovalCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some")]
    last_known: Option<Vec<Object<SubjectKey>>>,
}

/// Reads a nullable key strictly: `null` is `None`, a value is `Some`, and
/// the deserialize_with attribute rejects missing keys; this helper only
/// handles present values, including null (no implicit missing default).
fn null_or_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Decodes a candidate: no byte error or unknown version ever returns a
/// default or a partial state.
fn decode(bytes: &[u8]) -> Result<ApprovalCheckpointV1, ApprovalCheckpointError> {
    let Object(candidate): Object<ApprovalCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| ApprovalCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(ApprovalCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The states the real tracker can reach, from its own source rules: every
/// stored subject has a nonempty namespace, name and creation mark (the
/// write guard), and no two subjects share a complete triple (the set).
/// Nothing stricter than a reachable state, nothing looser.
fn validate(candidate: &ApprovalCheckpointV1) -> Result<(), ApprovalCheckpointError> {
    if let Some(rows) = &candidate.last_known {
        let mut seen = BTreeSet::new();
        for Object(row) in rows {
            if row.namespace.is_empty() || row.name.is_empty() || row.created.is_empty() {
                return Err(ApprovalCheckpointError::InvalidState);
            }
            let key = (
                row.namespace.as_str(),
                row.name.as_str(),
                row.created.as_str(),
            );
            if !seen.insert(key) {
                return Err(ApprovalCheckpointError::InvalidState);
            }
        }
    }
    Ok(())
}

/// The tracker's current state as checkpoint keys: the target and the
/// last-known set in the set's own canonical order — nothing derived and
/// nothing left out.
fn keys_of(tracker: &ApprovalTracker) -> ApprovalCheckpointV1 {
    ApprovalCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        last_known: tracker.last_known.as_ref().map(|subjects| {
            subjects
                .iter()
                .map(|subject| {
                    Object(SubjectKey {
                        namespace: subject.namespace.clone(),
                        name: subject.name.clone(),
                        created: subject.created.clone(),
                    })
                })
                .collect()
        }),
    }
}

impl ApprovalTracker {
    /// This tracker's last-known subject set as versioned, key-only
    /// checkpoint bytes: the target and the canonical `namespace`/`name`/
    /// `created` triples — never a classification, never a diagnostic,
    /// never a fact, never the report. The state is validated before it is
    /// serialized. No event is emitted, no file is touched, and the bytes
    /// leave only as the return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, ApprovalCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| ApprovalCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded and validated first, and the target must match this
    /// tracker before the one commit. A fresh tracker (no comparable read
    /// yet) adopts the exact decoded set — a `null` keeps it fresh, and a
    /// known set, the empty one included, becomes its baseline. A tracker
    /// already holding a known set accepts only the identical decoded set
    /// back (an idempotent re-restore); anything else — a `null` reset, an
    /// older or newer set, a changed creation mark — is
    /// [`ApprovalCheckpointError::InvalidState`]: no rollback, no reset, no
    /// baseline wipe. Every error leaves the whole state and the export
    /// bytes untouched; no event is emitted. File I/O stays with the
    /// caller: bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), ApprovalCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(ApprovalCheckpointError::TargetMismatch);
        }
        let restored = candidate.last_known.map(|rows| {
            rows.into_iter()
                .map(|Object(row)| PlanSubject {
                    namespace: row.namespace,
                    name: row.name,
                    created: row.created,
                })
                .collect::<BTreeSet<_>>()
        });
        match (&self.last_known, &restored) {
            (None, _) => {}
            (Some(_), None) => return Err(ApprovalCheckpointError::InvalidState),
            (Some(current), Some(next)) if current != next => {
                return Err(ApprovalCheckpointError::InvalidState);
            }
            (Some(_), Some(_)) => {}
        }
        self.last_known = restored;
        Ok(())
    }
}
