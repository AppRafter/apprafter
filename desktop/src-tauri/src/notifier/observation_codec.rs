// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The saved observation's private frame (WI-803): one fail-closed DTO —
//! exactly the five keys `target`, `epoch`, `checkpoint`, `checkedAt`,
//! `lastContact` — that rides the store's version 2 combined frame as one
//! member of its `observations` array. The `checkpoint` is the engine's
//! own strict checkpoint JSON verbatim as an opaque string: never parsed
//! or re-encoded here, so its original text survives to the engine's own
//! strict restore unchanged. Not a public wire format and not a store:
//! the store's leaf owns every file, and the frame's validation beyond
//! typing (positive epoch, unique targets, the engine restore) lives in
//! the state leaf and the engine. Every refused byte is coded, never a
//! message or an echo.

use serde::{Deserialize, Deserializer, Serialize};

use super::observation_state::SavedObservation;
use super::InboxError;

/// The required-nullable stamp deserializer: a MISSING key refuses (no
/// serde default), an explicit null answers `None` — never checked,
/// never contacted — and a number answers `Some`, zero included and
/// distinct. A negative or a string is the wrong-typed refusal.
fn required_nullable_u64<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Ok(Option::<u64>::deserialize(deserializer)?)
}

/// The saved observation's on-disk shape as written: borrowed values under
/// exactly the five keys.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ObsOut<'a> {
    pub(super) target: &'a str,
    pub(super) epoch: u64,
    pub(super) checkpoint: &'a str,
    pub(super) checked_at: Option<u64>,
    pub(super) last_contact: Option<u64>,
}

/// Borrows the saved state into its on-disk shape: the checkpoint bytes
/// are valid UTF-8 (a decoded frame's always are, and a candidate's
/// decoded strictly before it is ever stored), anything else is the coded
/// encoding refusal.
pub(super) fn obs_out(obs: &SavedObservation) -> Result<ObsOut<'_>, InboxError> {
    Ok(ObsOut {
        target: &obs.target,
        epoch: obs.epoch,
        checkpoint: std::str::from_utf8(&obs.checkpoint)
            .map_err(|_| InboxError::InvalidEncoding)?,
        checked_at: obs.checked_at,
        last_contact: obs.last_contact,
    })
}

/// The saved observation as read: every key required, every value typed,
/// unknown keys refused — and each stamp required-but-nullable: null is a
/// legitimate never-checked/never-contacted answer, a number is a
/// legitimate stamp, a missing key refuses.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ObsIn {
    pub(super) target: String,
    pub(super) epoch: u64,
    pub(super) checkpoint: String,
    #[serde(deserialize_with = "required_nullable_u64")]
    pub(super) checked_at: Option<u64>,
    #[serde(deserialize_with = "required_nullable_u64")]
    pub(super) last_contact: Option<u64>,
}

/// Converts the read frame into the in-memory state verbatim: the
/// checkpoint text is carried as bytes unchanged.
impl ObsIn {
    pub(super) fn into_saved(self) -> SavedObservation {
        SavedObservation {
            target: self.target,
            epoch: self.epoch,
            checkpoint: self.checkpoint.into_bytes(),
            checked_at: self.checked_at,
            last_contact: self.last_contact,
        }
    }
}
