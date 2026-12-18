// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's joint reach-gap checkpoint frame (WI-733): one versioned,
//! key-only V1 envelope carrying a [`ReachTracker`] and a [`GapCursor`] —
//! the pair one store-and-target owner holds — across a single owned
//! restart file as exactly four required keys: `version`, the pair's
//! co-`target`, and the two components' own checkpoint byte texts as opaque
//! JSON strings. Nothing else rides the frame.
//!
//! Opaque children, preserved evidence: the envelope embeds the children's
//! own strict V1 bytes verbatim as string values, so their original inner
//! text — duplicate fields and safe tags included — survives the outer
//! decode whole and is handed to the children's own strict restores
//! unchanged. No incoming child is ever parsed into a value and
//! re-serialized: that would silently erase the duplicate-field evidence
//! the strict child codecs exist to refuse. Only this module's own
//! self-produced canonical exports may be inspected, and only for their
//! `target` key.
//!
//! Target-bound in both directions: an export refuses a tracker and cursor
//! that do not currently serve the same target, before any frame is built.
//! A restore first re-derives the current pair's co-target — from the
//! tracker's own freshly validated export (the tracker has no target
//! getter) and the cursor's [`GapCursor::target`] — then requires the frame
//! header to name that same target, and finally lets each child verify its
//! own candidate target again. A frame is never bound to two different
//! component targets.
//!
//! Atomic pair restore: both current objects are cloned as local drafts,
//! the frame, both children are fully decoded and restored into the drafts,
//! and only after both succeed does the one commit assign them back. Every
//! error — root, reach or gap — leaves both caller objects, their canonical
//! bytes and any file they rest in exactly as they were: no partial state,
//! no default reset, no rollback of a live tracker or cursor, no event, no
//! counter movement.
//!
//! Strict, fail-closed envelope: a missing, null, mistyped, duplicated or
//! unknown root key is a coded [`FrameCheckpointError::InvalidEncoding`];
//! a decodable frame naming another format version is
//! [`FrameCheckpointError::UnsupportedVersion`]; and both accepted child
//! codecs' four error variants map exhaustively onto the same four coded
//! units — no raw serde message, no byte echo, no value payload ever leaves.
//!
//! No runtime file I/O, path, environment, clock, log, store or network
//! access lives here: the caller owns the bytes and the single file they
//! rest in, and the target is a caller identity key, not a credential
//! guard. Unwired by design: this standalone pure module is included by
//! path beside the `reach` and `gaps` siblings; no app-crate activation,
//! getter, dependency, wire tag or native surface is added for it.

use serde::{Deserialize, Serialize};

use super::gaps::{GapCheckpointError, GapCursor};
use super::reach::{ReachCheckpointError, ReachTracker};

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use checkpoint_object::Object;

/// Why a joint frame was refused, as coded units: no raw serde message, no
/// byte echo, no secret-bearing value — the variants are the whole story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCheckpointError {
    /// The frame or a child's text is not a decodable V1 checkpoint: not
    /// JSON, wrong types, a missing, duplicated or unknown key, an unknown
    /// tag, or a non-UTF-8 component export.
    InvalidEncoding,
    /// The frame decodes but names a format version this codec does not
    /// carry.
    UnsupportedVersion,
    /// The targets disagree: the current pair does not co-target, the frame
    /// header names another target, or a child's keys answer for one.
    TargetMismatch,
    /// The frame's keys describe a state the machine cannot reach, or a
    /// live pair is handed different valid keys: never adopted, never a
    /// rollback.
    InvalidState,
}

impl From<ReachCheckpointError> for FrameCheckpointError {
    fn from(error: ReachCheckpointError) -> Self {
        match error {
            ReachCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            ReachCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            ReachCheckpointError::TargetMismatch => Self::TargetMismatch,
            ReachCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<GapCheckpointError> for FrameCheckpointError {
    fn from(error: GapCheckpointError) -> Self {
        match error {
            GapCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            GapCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            GapCheckpointError::TargetMismatch => Self::TargetMismatch,
            GapCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

/// The private V1 envelope: exactly four required camelCase keys — the
/// version, the pair's co-target and the two children's checkpoint texts —
/// with no nullable key, no default and no extra field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FrameCheckpointV1 {
    version: u8,
    target: String,
    reach_keys: String,
    gap_keys: String,
}

/// Reads the target key out of this module's own canonical component export:
/// the only value inspection in the codec, performed on self-produced bytes
/// whose strict shape the sibling codecs pin — never on incoming bytes.
fn export_target(canonical: &[u8]) -> Result<String, FrameCheckpointError> {
    let value: serde_json::Value =
        serde_json::from_slice(canonical).map_err(|_| FrameCheckpointError::InvalidEncoding)?;
    match value.get("target") {
        Some(serde_json::Value::String(target)) => Ok(target.clone()),
        _ => Err(FrameCheckpointError::InvalidEncoding),
    }
}

/// Turns an own component export into its opaque text: always valid UTF-8,
/// but a failed conversion stays a coded error, never a panic.
fn text_of(bytes: Vec<u8>) -> Result<String, FrameCheckpointError> {
    String::from_utf8(bytes).map_err(|_| FrameCheckpointError::InvalidEncoding)
}

/// Exports the current pair as one joint V1 frame: both components' own
/// checkpoint bytes embedded verbatim under the pair's co-target header.
/// A pair whose tracker and cursor do not currently serve the same target
/// is refused before anything is built; no event is emitted, no counter
/// moves, no file is touched, and the bytes leave only as the return value.
pub fn checkpoint(reach: &ReachTracker, gap: &GapCursor) -> Result<Vec<u8>, FrameCheckpointError> {
    let reach_bytes = reach.checkpoint()?;
    let gap_bytes = gap.checkpoint()?;
    let target = export_target(&reach_bytes)?;
    if target != gap.target() {
        return Err(FrameCheckpointError::TargetMismatch);
    }
    let frame = FrameCheckpointV1 {
        version: 1,
        target,
        reach_keys: text_of(reach_bytes)?,
        gap_keys: text_of(gap_bytes)?,
    };
    serde_json::to_vec(&frame).map_err(|_| FrameCheckpointError::InvalidEncoding)
}

/// Restores one joint V1 frame into the current pair atomically,
/// bootstrap-only: the frame is decoded and version-checked first, the
/// current pair's co-target is re-derived from the tracker's own validated
/// export and the cursor's target, and the header must agree before either
/// child is touched. Both current objects are then cloned as local drafts,
/// each child restores its own opaque text into its draft under its own
/// strict rules, and only after both succeed are the drafts committed. A
/// fresh component may adopt history while each live component accepts only
/// its identically decoded values. Every error leaves both caller objects,
/// their canonical bytes and any file untouched — no half restore, no
/// default reset, no rollback; no event is emitted and no check is
/// recorded. File I/O stays with the caller: bytes in, states out.
pub fn restore_checkpoint(
    reach: &mut ReachTracker,
    gap: &mut GapCursor,
    bytes: &[u8],
) -> Result<(), FrameCheckpointError> {
    let Object(frame): Object<FrameCheckpointV1> =
        serde_json::from_slice(bytes).map_err(|_| FrameCheckpointError::InvalidEncoding)?;
    if frame.version != 1 {
        return Err(FrameCheckpointError::UnsupportedVersion);
    }
    let current_target = export_target(&reach.checkpoint()?)?;
    if current_target != gap.target() || frame.target != current_target {
        return Err(FrameCheckpointError::TargetMismatch);
    }
    let mut next_reach = reach.clone();
    let mut next_gap = gap.clone();
    next_reach.restore_checkpoint(frame.reach_keys.as_bytes())?;
    next_gap.restore_checkpoint(frame.gap_keys.as_bytes())?;
    *reach = next_reach;
    *gap = next_gap;
    Ok(())
}
