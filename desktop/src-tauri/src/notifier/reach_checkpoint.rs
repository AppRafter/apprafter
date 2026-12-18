// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The reach tracker's private checkpoint codec (WI-727): a versioned,
//! key-only V1 format carrying exactly the five state fields of the tracker
//! — the target, the last observation pair as a safe class key, the pending
//! first marker, the offline latch and the occurrence counter — and nothing
//! else.
//!
//! Keys only, never diagnostics: a [`ReachKind`] class rides as a private
//! tag with the two `NoClusterWhy`s flattened into distinct keys, and no
//! [`UiError`][apprafter_core::UiError] payload or report is stored. The target
//! remains a caller identity key, not a general secret-admission proof. Facts
//! and the tracker stay unserializable; only the private DTO derives serde.
//!
//! Strict, fail-closed decode: all six keys are required — a missing key is
//! an error even for the nullable pair and marker, whose `null` is a value
//! — and unknown fields, duplicate fields and unknown class tags are
//! refused. No `serde(default)`, no fresh fallback: bad bytes never invent
//! a state, and the version is pinned to this format.
//!
//! Validated, atomic restore: the candidate is fully decoded and checked
//! against the states the real machine can reach before anything commits.
//! A valid candidate loads into a fresh tracker, or is accepted only when
//! its decoded values are exactly the ones the tracker already holds — a
//! live tracker never rolls back, not even to the same counter. The target
//! must match before the one commit, every error leaves the old state and
//! the export bytes untouched, and no event is emitted on either direction.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use serde::{Deserialize, Deserializer, Serialize};

use apprafter_core::cluster::NoClusterWhy;

use super::{ReachKind, ReachTracker};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReachCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field or class tag.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; this tracker never adopts them.
    TargetMismatch,
    /// The keys describe a state the machine cannot reach, or a live tracker
    /// is handed different valid keys: never adopted, never a rollback.
    InvalidState,
}

/// The safe class key of a saved observation: the payload-free
/// [`ReachKind`] classes, with the two `NoClusterWhy`s flattened into
/// distinct private tags. A tag names a class, never a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ClassKey {
    #[serde(rename = "reached")]
    Reached,
    #[serde(rename = "no_cluster_not_provisioned")]
    NoClusterNotProvisioned,
    #[serde(rename = "no_cluster_not_cached")]
    NoClusterNotCached,
    #[serde(rename = "store_refused")]
    StoreRefused,
    #[serde(rename = "tool_missing")]
    ToolMissing,
    #[serde(rename = "unreachable")]
    Unreachable,
    #[serde(rename = "unauthorized")]
    Unauthorized,
    #[serde(rename = "not_bootstrapped")]
    NotBootstrapped,
    #[serde(rename = "failed")]
    Failed,
}

impl From<ReachKind> for ClassKey {
    fn from(kind: ReachKind) -> Self {
        match kind {
            ReachKind::Reached => Self::Reached,
            ReachKind::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            } => Self::NoClusterNotProvisioned,
            ReachKind::NoCluster {
                why: NoClusterWhy::NotCached,
            } => Self::NoClusterNotCached,
            ReachKind::StoreRefused => Self::StoreRefused,
            ReachKind::ToolMissing => Self::ToolMissing,
            ReachKind::Unreachable => Self::Unreachable,
            ReachKind::Unauthorized => Self::Unauthorized,
            ReachKind::NotBootstrapped => Self::NotBootstrapped,
            ReachKind::Failed => Self::Failed,
        }
    }
}

impl From<ClassKey> for ReachKind {
    fn from(key: ClassKey) -> Self {
        match key {
            ClassKey::Reached => Self::Reached,
            ClassKey::NoClusterNotProvisioned => Self::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
            ClassKey::NoClusterNotCached => Self::NoCluster {
                why: NoClusterWhy::NotCached,
            },
            ClassKey::StoreRefused => Self::StoreRefused,
            ClassKey::ToolMissing => Self::ToolMissing,
            ClassKey::Unreachable => Self::Unreachable,
            ClassKey::Unauthorized => Self::Unauthorized,
            ClassKey::NotBootstrapped => Self::NotBootstrapped,
            ClassKey::Failed => Self::Failed,
        }
    }
}

/// The pair is an array whose class must be a string, never an enum object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Observation(u64, #[serde(deserialize_with = "string_class")] ClassKey);

fn string_class<'de, D: Deserializer<'de>>(d: D) -> Result<ClassKey, D::Error> {
    let tag = String::deserialize(d)?;
    ClassKey::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(&tag))
}

/// The private V1 checkpoint: exactly six required camelCase keys, `null`
/// allowed only where the state is truly absent — the last pair and the
/// pending marker — and never a stand-in for a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReachCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some")]
    last_observation: Option<Observation>,
    #[serde(deserialize_with = "null_or_some")]
    pending_initial: Option<bool>,
    offline_emitted: bool,
    occurrences: u64,
}

/// Reads a nullable key strictly: `null` is `None`, a value is `Some`, and
/// a missing key is a decode error — serde's implicit missing-`Option`
/// default never applies through this helper.
fn null_or_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<ReachCheckpointV1, ReachCheckpointError> {
    let Object(candidate): Object<ReachCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| ReachCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(ReachCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The states the real machine can reach, from its own source rules: the
/// latch matches the counter's parity (an offline fact rides the odd
/// counts), a null pair is only the fresh state, a pending marker only
/// rides a bad last pair — `true` only on the very first bad — a reached
/// pair clears both, and the other five classes keep the latch without a
/// marker. Nothing stricter than a reachable state, nothing looser.
fn validate(candidate: &ReachCheckpointV1) -> Result<(), ReachCheckpointError> {
    if candidate.offline_emitted != (candidate.occurrences % 2 == 1) {
        return Err(ReachCheckpointError::InvalidState);
    }
    match candidate.last_observation {
        None => {
            if candidate.pending_initial.is_some() || candidate.occurrences != 0 {
                return Err(ReachCheckpointError::InvalidState);
            }
        }
        Some(Observation(_, ClassKey::Reached)) => {
            if candidate.offline_emitted || candidate.pending_initial.is_some() {
                return Err(ReachCheckpointError::InvalidState);
            }
        }
        Some(Observation(_, ClassKey::Unreachable | ClassKey::Unauthorized)) => {
            if candidate.pending_initial.is_none() && !candidate.offline_emitted {
                return Err(ReachCheckpointError::InvalidState);
            }
            if candidate.pending_initial == Some(true)
                && (candidate.occurrences != 0 || candidate.offline_emitted)
            {
                return Err(ReachCheckpointError::InvalidState);
            }
        }
        Some(Observation(_, _)) => {
            if candidate.pending_initial.is_some() {
                return Err(ReachCheckpointError::InvalidState);
            }
        }
    }
    Ok(())
}

/// The tracker's current state as checkpoint keys: the exact five fields,
/// the class mapped through the safe tag, nothing derived and nothing left
/// out.
fn keys_of(tracker: &ReachTracker) -> ReachCheckpointV1 {
    ReachCheckpointV1 {
        version: 1,
        target: tracker.target.clone(),
        last_observation: tracker
            .last_observation
            .map(|(checked_at, kind)| Observation(checked_at, ClassKey::from(kind))),
        pending_initial: tracker.pending_initial,
        offline_emitted: tracker.offline_emitted,
        occurrences: tracker.occurrences,
    }
}

impl ReachTracker {
    /// This tracker's five state fields as versioned, key-only checkpoint
    /// bytes: the target, the last observation pair as a safe class tag,
    /// the pending first marker, the offline latch and the occurrence
    /// counter — never a diagnostic payload, never a fact, never the
    /// report. A state the machine cannot reach — a `cfg(test)` counter
    /// seed without history — is refused instead of persisted. No event is
    /// emitted, no file is touched, and the bytes leave only as the return
    /// value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, ReachCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| ReachCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded and validated first, and the target must match this
    /// tracker before the one commit. A fresh tracker adopts the exact
    /// restored state; a tracker already holding observations accepts only
    /// its own identically decoded values back (an idempotent re-restore),
    /// and any different valid checkpoint is
    /// [`ReachCheckpointError::InvalidState`] — a live tracker never rolls
    /// back, not even to the same counter, so no replay record, pending
    /// streak or latch is dropped. Every error leaves the whole state and
    /// the export bytes untouched; no event is emitted and no counter
    /// moves. File I/O stays with the caller: bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), ReachCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(ReachCheckpointError::TargetMismatch);
        }
        let current = keys_of(self);
        let fresh = current.last_observation.is_none()
            && current.pending_initial.is_none()
            && !current.offline_emitted
            && current.occurrences == 0;
        if !fresh && candidate != current {
            return Err(ReachCheckpointError::InvalidState);
        }
        self.last_observation = candidate
            .last_observation
            .map(|Observation(checked_at, kind)| (checked_at, ReachKind::from(kind)));
        self.pending_initial = candidate.pending_initial;
        self.offline_emitted = candidate.offline_emitted;
        self.occurrences = candidate.occurrences;
        Ok(())
    }
}
