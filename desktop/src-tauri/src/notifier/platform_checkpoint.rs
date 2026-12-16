// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The platform tracker's private checkpoint codec (WI-764): a versioned,
//! key-only V1 format carrying exactly the tracker's two INDEPENDENT pieces
//! of knowledge — the condition marks as `null` or an array of
//! `type`/`kind`/`lastTransition` rows, and the update candidate as a
//! `kind`/`value` object — and nothing else. The keys ride apart, never
//! merged: `conditions: null` (never comparable) and `candidate: unknown`
//! (no current candidate knowledge) are values of two different keys, so
//! every reachable combination has exactly one capsule and nothing is
//! inferred from one key to the other.
//!
//! Keys only, never diagnostics: marks and candidate values ride as raw,
//! opaque, NONEMPTY strings exactly as stored — whitespace is legitimate
//! source, never trimmed, parsed as semver, DNS, a date or anything else;
//! no status, polarity, reason, message, currentness or report word exists
//! here. The tracker and facts remain unserializable; only private DTOs
//! derive serde. Target identity is not a guarantee that admitted values
//! are credential-free.
//!
//! Strict, fail-closed decode: all four root keys, all three row keys and
//! both candidate keys are required — `null` is a value for `conditions`,
//! `lastTransition` and `value`, a missing key is always an error — and
//! unknown fields, duplicate keys, positional arrays and wrong types are
//! refused through the shared map-only root guard. Rows decode as an
//! ordered sequence FIRST and only then fold into the keyed map, so one
//! condition type twice — even under different marks — is refused instead
//! of silently lost. No `serde(default)`, no fresh fallback: bad bytes
//! never invent a state.
//!
//! The state rules, shared by export and restore: a nonempty raw type, a
//! `healthy` row's `null` mark, an `attention` row's nonempty raw mark,
//! and the candidate pair — `unknown`/`none` with a `null` value,
//! `candidate` with a nonempty one — over closed private tags. The export
//! runs the same validator a restored candidate must pass, so the bytes
//! and the restore gate can never disagree.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded and
//! checked before anything commits, and the target gate stands between the
//! whole validation and the one commit. Freshness is the tracker's TOGETHER
//! state — no conditions map AND an unknown candidate — and only such a
//! tracker adopts the exact decoded pair; a tracker holding knowledge of
//! EITHER key accepts only its identically decoded FULL state back (row
//! order and spacing aside), so no restore ever hot-loads one key alone,
//! resets the other or rolls back. Every error leaves the whole state and
//! the export bytes untouched.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{KnownCandidate, Mark, PlatformTracker};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

#[path = "checkpoint_scalar.rs"]
// The accepted shared scalar guards (WI-770): one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_scalar;

use checkpoint_object::Object;
use checkpoint_scalar::{null_or_some, string_tag};

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types,
    /// a missing or duplicated key, an unknown field or private tag, or a
    /// non-object root, row or candidate.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// A fully valid candidate (decode, schema and state already passed)
    /// answers for another target; this tracker never adopts it.
    TargetMismatch,
    /// The keys describe a state the tracker cannot reach — an empty type,
    /// a marked healthy row, an unmarked or empty-marked attention row, an
    /// empty candidate value, one condition type twice — or a tracker
    /// holding knowledge is handed anything but its identical FULL state.
    InvalidState,
}

/// One condition row's private V1 keys: the raw type, the closed `kind`
/// tag and the raw mark, `null` exactly where the tag says so. The
/// tracker's own [`Mark`] never derives serde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ConditionRowV1 {
    #[serde(rename = "type")]
    type_: String,
    #[serde(deserialize_with = "string_tag")]
    kind: ConditionKindV1,
    #[serde(deserialize_with = "null_or_some")]
    last_transition: Option<String>,
}

/// The closed private tag of one condition mark, spelled explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ConditionKindV1 {
    #[serde(rename = "healthy")]
    Healthy,
    #[serde(rename = "attention")]
    Attention,
}

/// The candidate's private V1 keys: the closed tag and the raw value,
/// `null` exactly where the tag says so. The tracker's own
/// [`KnownCandidate`] never derives serde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateV1 {
    #[serde(deserialize_with = "string_tag")]
    kind: CandidateKindV1,
    #[serde(deserialize_with = "null_or_some")]
    value: Option<String>,
}

/// The closed private tag of the candidate knowledge, spelled explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum CandidateKindV1 {
    #[serde(rename = "unknown")]
    Unknown,
    #[serde(rename = "none")]
    None,
    #[serde(rename = "candidate")]
    Candidate,
}

/// The private V1 checkpoint: exactly four required camelCase root keys —
/// the pinned version, the target, the rows as `null` or an array, and the
/// whole candidate object. [`Object`] keeps every level map-only, so
/// positional arrays are refused; `deserialize_with` keeps a missing
/// nullable key an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PlatformCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some")]
    conditions: Option<Vec<Object<ConditionRowV1>>>,
    candidate: Object<CandidateV1>,
}

/// Decodes and validates a candidate: no error ever returns a default.
fn decode(bytes: &[u8]) -> Result<PlatformCheckpointV1, PlatformCheckpointError> {
    let Object(candidate): Object<PlatformCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| PlatformCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(PlatformCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The state rules, shared by export and restore: a nonempty raw type, a
/// `healthy` row's `null` mark, an `attention` row's nonempty raw mark,
/// the candidate tag/value pair, and one type at most once — a present
/// EMPTY one is INVALID, never read as absence. No new rule grows here.
fn validate(candidate: &PlatformCheckpointV1) -> Result<(), PlatformCheckpointError> {
    let rows = candidate.conditions.as_deref().unwrap_or(&[]);
    let mut seen = BTreeSet::new();
    for Object(row) in rows {
        if row.type_.is_empty() || !seen.insert(row.type_.as_str()) {
            return Err(PlatformCheckpointError::InvalidState);
        }
        match (row.kind, row.last_transition.as_deref()) {
            (ConditionKindV1::Healthy, None) => {}
            (ConditionKindV1::Attention, Some(mark)) if !mark.is_empty() => {}
            _ => return Err(PlatformCheckpointError::InvalidState),
        }
    }
    let pair = &candidate.candidate.0;
    match (pair.kind, pair.value.as_deref()) {
        (CandidateKindV1::Unknown | CandidateKindV1::None, None) => {}
        (CandidateKindV1::Candidate, Some(value)) if !value.is_empty() => {}
        _ => return Err(PlatformCheckpointError::InvalidState),
    }
    Ok(())
}

/// The tracker's current state as checkpoint keys: the exact mark per
/// condition type in the map's key order and the whole candidate.
fn keys_of(tracker: &PlatformTracker) -> PlatformCheckpointV1 {
    PlatformCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        conditions: tracker.conditions.as_ref().map(|marks| {
            marks
                .iter()
                .map(|(type_, mark)| {
                    Object(match mark {
                        Mark::Attention { last_transition } => ConditionRowV1 {
                            type_: type_.clone(),
                            kind: ConditionKindV1::Attention,
                            last_transition: Some(last_transition.clone()),
                        },
                        Mark::Healthy => ConditionRowV1 {
                            type_: type_.clone(),
                            kind: ConditionKindV1::Healthy,
                            last_transition: None,
                        },
                    })
                })
                .collect()
        }),
        candidate: Object(candidate_of(&tracker.candidate)),
    }
}

/// The candidate knowledge as its private V1 keys (tag + raw value).
fn candidate_of(candidate: &KnownCandidate) -> CandidateV1 {
    let (kind, value) = match candidate {
        KnownCandidate::Unknown => (CandidateKindV1::Unknown, None),
        KnownCandidate::None => (CandidateKindV1::None, None),
        KnownCandidate::Candidate(value) => (CandidateKindV1::Candidate, Some(value.clone())),
    };
    CandidateV1 { kind, value }
}

/// Folds a validated candidate into the tracker's own knowledge types.
/// The `None` arm is unreachable after `validate`; it codes the refusal.
fn fold(
    candidate: PlatformCheckpointV1,
) -> Result<(Option<BTreeMap<String, Mark>>, KnownCandidate), PlatformCheckpointError> {
    let conditions = candidate.conditions.map(|rows| {
        rows.into_iter()
            .map(|Object(row)| {
                let mark = match row.kind {
                    ConditionKindV1::Healthy => Mark::Healthy,
                    ConditionKindV1::Attention => Mark::Attention {
                        last_transition: row.last_transition.unwrap_or_default(),
                    },
                };
                (row.type_, mark)
            })
            .collect()
    });
    let known = match candidate.candidate.0.kind {
        CandidateKindV1::Unknown => KnownCandidate::Unknown,
        CandidateKindV1::None => KnownCandidate::None,
        CandidateKindV1::Candidate => {
            let Some(value) = candidate.candidate.0.value else {
                return Err(PlatformCheckpointError::InvalidState);
            };
            KnownCandidate::Candidate(value)
        }
    };
    Ok((conditions, known))
}

impl PlatformTracker {
    /// This tracker's two independent pieces of knowledge as versioned,
    /// key-only checkpoint bytes: the condition marks and the whole
    /// update candidate — never a fact, never a diagnostic payload. An
    /// unreachable state is refused, not persisted; no event, no file.
    pub fn checkpoint(&self) -> Result<Vec<u8>, PlatformCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| PlatformCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded and validated first, and the target gate stands
    /// between the whole validation and the one commit. Freshness is the
    /// TOGETHER state (no map AND an unknown candidate): only such a
    /// tracker adopts the exact decoded pair; a tracker holding knowledge
    /// of EITHER key accepts only its identical FULL state back (row
    /// order and spacing aside) — no partial hot-load, no reset, no
    /// rollback. Every error leaves the whole state and bytes untouched.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), PlatformCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(PlatformCheckpointError::TargetMismatch);
        }
        let (conditions, known) = fold(candidate)?;
        if self.conditions.is_none() && self.candidate == KnownCandidate::Unknown {
            self.conditions = conditions;
            self.candidate = known;
            return Ok(());
        }
        if conditions.as_ref() != self.conditions.as_ref() || known != self.candidate {
            return Err(PlatformCheckpointError::InvalidState);
        }
        Ok(())
    }
}
