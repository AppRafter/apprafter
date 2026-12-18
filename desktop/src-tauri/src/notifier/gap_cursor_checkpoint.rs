// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The gap cursor's private checkpoint codec (WI-732): a versioned, key-only
//! V1 format carrying exactly the cursor's four state fields — the target,
//! the last actually recorded check stamp, the effective own cadence and the
//! first captured cause as a private string tag — plus the format version.
//!
//! Keys only, never diagnostics: a captured [`CapturedCause`] rides as one
//! of four string tags (`locked`, `not_running`, `store_refused`,
//! `target_off`), and no [`GapFact`], report or free-diagnostic field is
//! stored. The target remains a caller identity key, not a general
//! secret-admission proof. The cursor and the fact stay unserializable;
//! only the private DTO and its tag derive serde.
//!
//! Strict, fail-closed decode: all five keys are required — a missing key
//! is an error even for the nullable pair (the last check stamp and the
//! captured cause), whose `null` is a value — and unknown fields, duplicate
//! fields, unknown cause tags and non-string causes (the externally tagged
//! enum object form included) are refused. No `serde(default)`, no fresh
//! fallback: bad bytes never invent a state. Every stamp `0`/`u64::MAX` is
//! a value, and a saved cause with no last check is a legal
//! pause-before-first-check history; only a zero cadence is a state the
//! machine cannot reach.
//!
//! Validated, atomic bootstrap restore: the candidate is fully decoded,
//! validated and mapped through the frozen capture factories before
//! anything commits. A fresh cursor — no last check and no captured cause —
//! adopts the exact restored state, whatever positive cadence the keys
//! carry (the configured cadence is the caller's number, not history), and
//! a cursor already holding history accepts only its identically decoded
//! fields back: a held historical cause is never cleared or replaced, and
//! no stamp ever rolls back. The target must match before the one commit,
//! every error leaves the whole state and the export bytes untouched, and
//! no check is recorded by a restore.
//!
//! No runtime file I/O, path, environment, clock or log lives here: the
//! caller owns the bytes and any file they rest in.

use serde::{Deserialize, Deserializer, Serialize};

use apprafter_desktop_ipc::GapReason;

use super::{CapturedCause, GapCursor};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a checkpoint was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapCheckpointError {
    /// The bytes are not a decodable V1 checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, an unknown field, or a cause in the enum
    /// object form instead of its string tag.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; this cursor never adopts them.
    TargetMismatch,
    /// The keys describe a state the machine cannot reach (a zero cadence),
    /// or a live cursor is handed different valid keys: never adopted, never
    /// a rollback.
    InvalidState,
}

/// The safe string tag of a saved cause: the four frozen [`GapReason`]
/// classes as private keys. A tag names a captured historical class, never
/// a diagnostic, and there is deliberately no other tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum CauseKey {
    #[serde(rename = "locked")]
    Locked,
    #[serde(rename = "not_running")]
    NotRunning,
    #[serde(rename = "store_refused")]
    StoreRefused,
    #[serde(rename = "target_off")]
    TargetOff,
}

impl From<GapReason> for CauseKey {
    fn from(reason: GapReason) -> Self {
        match reason {
            GapReason::Locked => Self::Locked,
            GapReason::NotRunning => Self::NotRunning,
            GapReason::StoreRefused => Self::StoreRefused,
            GapReason::TargetOff => Self::TargetOff,
        }
    }
}

impl CauseKey {
    /// Rebuilds the captured cause through the frozen capture factories:
    /// the `locked` tag rides only the protected-pause factory (`Some(true)`
    /// — encoded past history, not a current-mode fact), the others mint
    /// directly. The `locked` factory's `Option` is handled, never
    /// unwrapped: an unreachable `None` is an impossible state.
    fn cause(self) -> Result<CapturedCause, GapCheckpointError> {
        let minted = match self {
            Self::Locked => CapturedCause::capture_lock_pause(Some(true)),
            Self::NotRunning => Some(CapturedCause::capture_not_running()),
            Self::StoreRefused => Some(CapturedCause::capture_store_refused()),
            Self::TargetOff => Some(CapturedCause::capture_target_off()),
        };
        match minted {
            Some(cause) => Ok(cause),
            None => Err(GapCheckpointError::InvalidState),
        }
    }
}

/// Reads a nullable key strictly: `null` is `None`, a value is `Some`, and
/// the deserialize_with attribute makes a missing key an error instead of
/// serde's implicit missing-Option default; this helper sees present values.
fn null_or_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Reads the cause strictly: `null` is no cause and a JSON string is its
/// tag, while any other shape — the externally tagged enum object
/// `{locked:null}` included, and every non-string primitive — is a decode
/// error. Unknown tags never become `None`.
fn null_or_string_cause<'de, D>(deserializer: D) -> Result<Option<CauseKey>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        None => Ok(None),
        Some(tag) => {
            CauseKey::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(&tag))
                .map(Some)
        }
    }
}

/// The private V1 checkpoint: exactly five required camelCase keys, `null`
/// allowed only where the state is truly absent — the last check stamp and
/// the captured cause — and never a stand-in for a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GapCheckpointV1 {
    version: u8,
    target: String,
    #[serde(deserialize_with = "null_or_some")]
    last_checked_at: Option<u64>,
    effective_cadence_ms: u64,
    #[serde(deserialize_with = "null_or_string_cause")]
    captured_cause: Option<CauseKey>,
}

/// Decodes and validates a candidate: no byte error, unknown version or
/// impossible state ever returns a default or a partial state.
fn decode(bytes: &[u8]) -> Result<GapCheckpointV1, GapCheckpointError> {
    let Object(candidate): Object<GapCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| GapCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(GapCheckpointError::UnsupportedVersion);
    }
    validate(&candidate)?;
    Ok(candidate)
}

/// The states the real cursor can reach, from its own source rules: the
/// cursor is born with a positive cadence and every recorded check stores
/// the incoming positive one, while a cause may be held before any check
/// has ever been observed (a pause-before-first-read history). All stamps
/// are values; only a zero cadence is unreachable.
fn validate(candidate: &GapCheckpointV1) -> Result<(), GapCheckpointError> {
    if candidate.effective_cadence_ms == 0 {
        return Err(GapCheckpointError::InvalidState);
    }
    Ok(())
}

/// The cursor's current state as checkpoint keys: the exact four state
/// fields plus the format version, the held cause mapped through the safe
/// tag, nothing derived and nothing left out.
fn keys_of(cursor: &GapCursor) -> GapCheckpointV1 {
    GapCheckpointV1 {
        version: 1,
        target: cursor.target.clone(),
        last_checked_at: cursor.last_checked_at,
        effective_cadence_ms: cursor.effective_cadence_ms,
        captured_cause: cursor.cause.map(|cause| CauseKey::from(cause.reason)),
    }
}

impl GapCursor {
    /// This cursor's state as versioned, key-only checkpoint bytes: the
    /// target, the last actually recorded check stamp (or `null`), the
    /// effective own cadence and the first captured cause as a safe string
    /// tag — never a fact, a report or a free-diagnostic field. A zero
    /// cadence, unreachable through the cursor's own guards, is refused
    /// instead of persisted. No check is recorded, no event is emitted and
    /// no file is touched; the bytes leave only as the return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, GapCheckpointError> {
        let keys = keys_of(self);
        validate(&keys)?;
        serde_json::to_vec(&keys).map_err(|_| GapCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes atomically, bootstrap-only: the candidate
    /// is fully decoded, validated and mapped through the frozen capture
    /// factories first, and the target must match this cursor before the
    /// one commit. A fresh cursor — no last check and no captured cause —
    /// adopts the exact restored state, whatever positive cadence the keys
    /// carry (the configured cadence is the caller's number, not history).
    /// A cursor already holding history accepts only its identically decoded
    /// fields back (an idempotent re-restore, key order and whitespace
    /// notwithstanding): any other valid checkpoint is
    /// [`GapCheckpointError::InvalidState`] — a held historical cause is
    /// never cleared or replaced, and no stamp ever rolls back. Every error
    /// leaves the whole state and the export bytes untouched; no check is
    /// recorded and no event is emitted. File I/O stays with the caller:
    /// bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), GapCheckpointError> {
        let candidate = decode(bytes)?;
        if candidate.target != self.target {
            return Err(GapCheckpointError::TargetMismatch);
        }
        let current = keys_of(self);
        let fresh = current.last_checked_at.is_none() && current.captured_cause.is_none();
        if !fresh && candidate != current {
            return Err(GapCheckpointError::InvalidState);
        }
        let cause = match candidate.captured_cause {
            Some(key) => Some(key.cause()?),
            None => None,
        };
        self.last_checked_at = candidate.last_checked_at;
        self.effective_cadence_ms = candidate.effective_cadence_ms;
        self.cause = cause;
        Ok(())
    }
}
