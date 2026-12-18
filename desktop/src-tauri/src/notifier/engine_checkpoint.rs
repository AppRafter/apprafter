// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier engine's private checkpoint codec (WI-781): one versioned,
//! key-only V1 envelope carrying a whole [`TargetEngine`] across a restart
//! as exactly ten required keys — the pinned `version`, the engine's
//! `target`, and the eight components' own checkpoint byte texts as opaque
//! JSON strings: `approvalsKeys`, `appsKeys`, `platformKeys`, `reachKeys`,
//! `healthKeys`, `completionKeys`, `integrityKeys`, `gapKeys`. Nothing else
//! rides the frame; the engine and its drafts stay unserializable and only
//! this private DTO derives serde.
//!
//! Opaque children, preserved evidence: the envelope embeds each child's
//! own strict V1 bytes verbatim as string values, so their original inner
//! text — duplicate fields and safe tags included — survives the outer
//! decode whole and is handed to the children's own strict restores
//! unchanged. No incoming child is ever parsed into a value and
//! re-serialized: that would silently erase the duplicate-field evidence
//! the strict child codecs exist to refuse.
//!
//! Whole-engine atomicity with a GLOBAL freshness gate: the frame header
//! and every child's target and state are validated into one whole cloned
//! draft, and only after all of them succeed is the draft committed as
//! one. A globally fresh engine — one whose full decoded eight-component
//! state is exactly a fresh factory's own canonical keys at the cursor's
//! current positive configured cadence — adopts the candidate outright; an
//! engine holding any history anywhere accepts only its identically
//! decoded full state back. Per-child freshness alone is deliberately
//! insufficient: a non-fresh engine holding a captured gap cause must not
//! hot-load another domain's history that child alone would accept.
//!
//! Strict, fail-closed envelope: a missing, null, mistyped, duplicated or
//! unknown root key or a positional array is a coded
//! [`EngineCheckpointError::InvalidEncoding`]; a decodable frame naming
//! another format version is [`EngineCheckpointError::UnsupportedVersion`];
//! and all eight children's four error variants map exhaustively onto the
//! same four coded units — no raw serde message, no byte echo, no payload.
//!
//! No runtime file I/O, path, environment, clock, log, store or network
//! access lives here: the caller owns the bytes and any file they rest in.

use serde::{Deserialize, Serialize};

use super::super::applications::AppCheckpointError;
use super::super::approvals::ApprovalCheckpointError;
use super::super::backup_completion::BackupCompletionCheckpointError;
use super::super::backup_health::BackupHealthCheckpointError;
use super::super::backup_integrity::BackupIntegrityCheckpointError;
use super::super::gaps::GapCheckpointError;
use super::super::platform::PlatformCheckpointError;
use super::super::reach::ReachCheckpointError;
use super::{EngineError, TargetEngine};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// The accepted WI-780 error leaf, mounted as this codec's private child:
/// its `use super::{…}` resolves against the eight child error aliases this
/// codec holds above — the same private-child layout its standalone error
/// suite supplies — so the 32 (8 × 4) exhaustive conversions stay written
/// out once, in the accepted helper, never duplicated here.
#[path = "engine_checkpoint_error.rs"]
// Deliberately included by this codec and its standalone error suite: one
// private copy per parent crate.
#[allow(clippy::duplicate_mod)]
mod engine_checkpoint_error;

pub use engine_checkpoint_error::EngineCheckpointError;

/// The private V1 envelope: exactly ten required camelCase keys — the
/// pinned version, the engine's target and the eight children's checkpoint
/// texts as opaque strings — no nullable key, no default, no extra field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EngineCheckpointV1 {
    version: u8,
    target: String,
    approvals_keys: String,
    apps_keys: String,
    platform_keys: String,
    reach_keys: String,
    health_keys: String,
    completion_keys: String,
    integrity_keys: String,
    gap_keys: String,
}

/// Decodes the root: no byte error or unknown version ever returns a
/// default or a partial frame.
fn decode(bytes: &[u8]) -> Result<EngineCheckpointV1, EngineCheckpointError> {
    let Object(candidate): Object<EngineCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| EngineCheckpointError::InvalidEncoding)?;
    if candidate.version != 1 {
        return Err(EngineCheckpointError::UnsupportedVersion);
    }
    Ok(candidate)
}

/// Turns an own component export into its opaque text: always valid UTF-8,
/// but a failed conversion stays a coded error, never a panic.
fn text_of(bytes: Vec<u8>) -> Result<String, EngineCheckpointError> {
    String::from_utf8(bytes).map_err(|_| EngineCheckpointError::InvalidEncoding)
}

/// The whole engine's keys: each component's own canonical checkpoint text
/// embedded verbatim under the engine's target header. Every child export
/// validates its own state first, so an unreachable state is refused
/// before any frame is built or compared.
fn keys_of(engine: &TargetEngine) -> Result<EngineCheckpointV1, EngineCheckpointError> {
    Ok(EngineCheckpointV1 {
        version: 1,
        target: engine.target.clone(),
        approvals_keys: text_of(engine.approvals.checkpoint()?)?,
        apps_keys: text_of(engine.apps.checkpoint()?)?,
        platform_keys: text_of(engine.platform.checkpoint()?)?,
        reach_keys: text_of(engine.reach.checkpoint()?)?,
        health_keys: text_of(engine.health.checkpoint()?)?,
        completion_keys: text_of(engine.completion.checkpoint()?)?,
        integrity_keys: text_of(engine.integrity.checkpoint()?)?,
        gap_keys: text_of(engine.gap.checkpoint()?)?,
    })
}

impl TargetEngine {
    /// This whole engine's state as versioned, key-only checkpoint bytes:
    /// the target header and the eight components' own canonical checkpoint
    /// texts embedded verbatim as opaque strings — never a fact, a draft
    /// or a diagnostic payload. Every child export validates its own state
    /// first. No event is emitted, no file is touched, and the bytes leave
    /// only as the return value.
    pub fn checkpoint(&self) -> Result<Vec<u8>, EngineCheckpointError> {
        let keys = keys_of(self)?;
        serde_json::to_vec(&keys).map_err(|_| EngineCheckpointError::InvalidEncoding)
    }

    /// Restores checkpoint bytes into the whole engine atomically,
    /// bootstrap-only: the frame is decoded and version-checked first, the
    /// header and every child must answer for this engine's target, and
    /// all eight children restore into one whole cloned draft under their
    /// own strict rules before the single commit. A GLOBAL freshness gate
    /// then decides: a globally fresh engine — one whose full decoded
    /// eight-component state is exactly a fresh factory's canonical keys
    /// at the cursor's current positive configured cadence — adopts the
    /// candidate outright; an engine holding any history anywhere accepts
    /// only its identically decoded full state back (JSON spacing, field
    /// order and string escapes aside). Per-child freshness alone is never
    /// enough: a non-fresh engine holding a captured gap cause refuses
    /// another domain's history that child alone would accept. Every error
    /// leaves the whole engine and its canonical bytes untouched; no
    /// observation is recorded, no check, no event. File I/O stays with
    /// the caller: bytes in, state out.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), EngineCheckpointError> {
        let candidate = decode(bytes)?;
        let EngineCheckpointV1 {
            version: _,
            target,
            approvals_keys: approvals,
            apps_keys: apps,
            platform_keys: platform,
            reach_keys: reach,
            health_keys: health,
            completion_keys: completion,
            integrity_keys: integrity,
            gap_keys: gap,
        } = candidate;
        if target != self.target {
            return Err(EngineCheckpointError::TargetMismatch);
        }
        let current = keys_of(self)?;
        let factory =
            TargetEngine::new(&self.target, self.gap.effective_cadence_ms()).map_err(|error| {
                match error {
                    EngineError::TargetMismatch => EngineCheckpointError::TargetMismatch,
                    EngineError::CounterExhausted | EngineError::Gap(_) => {
                        EngineCheckpointError::InvalidState
                    }
                }
            })?;
        let fresh = keys_of(&factory)? == current;
        let mut draft = self.clone();
        draft.approvals.restore_checkpoint(approvals.as_bytes())?;
        draft.apps.restore_checkpoint(apps.as_bytes())?;
        draft.platform.restore_checkpoint(platform.as_bytes())?;
        draft.reach.restore_checkpoint(reach.as_bytes())?;
        draft.health.restore_checkpoint(health.as_bytes())?;
        draft.completion.restore_checkpoint(completion.as_bytes())?;
        draft.integrity.restore_checkpoint(integrity.as_bytes())?;
        draft.gap.restore_checkpoint(gap.as_bytes())?;
        if !fresh && keys_of(&draft)? != current {
            return Err(EngineCheckpointError::InvalidState);
        }
        *self = draft;
        Ok(())
    }
}
