// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The store's private entry codec (WI-791): one strict fieldwise V1 DTO
//! per persisted entry — exactly `sequence`, `at`, `read`, `event`, the
//! required-nullable `afterGap` and `registration` texts — plus the two
//! child DTOs those texts carry. Every key is required; nullability is
//! explicit through the accepted `null_or_some` boundary (`null` is a
//! value, a missing key never is), so a `None` context never collapses
//! into an absent field. The event text is the accepted record codec's
//! ORIGINAL V1 bytes, decoded wholly; the gap DTO carries the closed
//! span's exact bounds and captured reason under the strict from<to
//! check, rehydrated through the crate-private constructor with the
//! EVENT's target — no runtime gap threshold, no cause capture, no
//! fabrication; the registration DTO carries the two required-nullable
//! label keys. Unknown fields, duplicate keys, positional arrays,
//! wrong-typed values, a backwards span, an unread gap row or a
//! cross-target gap all fail closed as coded units — never a default.

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

#[path = "checkpoint_scalar.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_scalar;

use serde::{Deserialize, Serialize};

use apprafter_core::rollup::AppRegistration;
use apprafter_desktop_ipc::{CheckGap, GapReason};

use super::super::gaps::GapFact;
use super::super::record::{CapturedEvent, RecordCodecError};
use super::model::{self, Entry};
use super::InboxError;
use checkpoint_object::Object;
use checkpoint_scalar::{null_or_some, string_tag};

/// One persisted entry: the minted sequence, the caller's append stamp,
/// the read flag, the event's ORIGINAL checkpoint text and the two
/// required-nullable context texts.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EntryV1 {
    sequence: u64,
    at: u64,
    read: bool,
    event: String,
    #[serde(deserialize_with = "null_or_some")]
    after_gap: Option<String>,
    #[serde(deserialize_with = "null_or_some")]
    registration: Option<String>,
}

/// The closed historical gap's strict DTO: the span's exact persisted
/// bounds and the captured reason label. `from` strictly before `to` is a
/// structural state check, not policy.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GapV1 {
    from: u64,
    to: u64,
    #[serde(deserialize_with = "string_tag")]
    reason: ReasonTag,
}

/// The registration's strict DTO: the two optional label keys, both
/// required-nullable, so `Some`'s empty registration stays a whole map.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationV1 {
    #[serde(deserialize_with = "null_or_some")]
    application: Option<String>,
    #[serde(deserialize_with = "null_or_some")]
    environment: Option<String>,
}

/// Why a historical check span happened, under this codec's frozen labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ReasonTag {
    #[serde(rename = "locked")]
    Locked,
    #[serde(rename = "not_running")]
    NotRunning,
    #[serde(rename = "store_refused")]
    StoreRefused,
    #[serde(rename = "target_off")]
    TargetOff,
}

impl From<ReasonTag> for GapReason {
    fn from(tag: ReasonTag) -> Self {
        match tag {
            ReasonTag::Locked => Self::Locked,
            ReasonTag::NotRunning => Self::NotRunning,
            ReasonTag::StoreRefused => Self::StoreRefused,
            ReasonTag::TargetOff => Self::TargetOff,
        }
    }
}

impl From<GapReason> for ReasonTag {
    fn from(reason: GapReason) -> Self {
        match reason {
            GapReason::Locked => Self::Locked,
            GapReason::NotRunning => Self::NotRunning,
            GapReason::StoreRefused => Self::StoreRefused,
            GapReason::TargetOff => Self::TargetOff,
        }
    }
}

/// The record codec's coded units, carried over unchanged.
fn record_error(error: RecordCodecError) -> InboxError {
    match error {
        RecordCodecError::InvalidEncoding => InboxError::InvalidEncoding,
        RecordCodecError::UnsupportedVersion => InboxError::UnsupportedVersion,
        RecordCodecError::InvalidState => InboxError::InvalidState,
    }
}

/// One entry as its ORIGINAL private JSON text: the event's checkpoint
/// text byte for byte, the closed gap's exact bounds and reason, the
/// registration's exact labels — `None` stays an explicit null.
pub(super) fn encode_entry(entry: &Entry) -> Result<String, InboxError> {
    let event = String::from_utf8(entry.event().checkpoint().map_err(record_error)?)
        .map_err(|_| InboxError::InvalidEncoding)?;
    let after_gap = match entry.after_gap() {
        None => None,
        Some(gap) => {
            let span = gap.gap();
            if span.from >= span.to {
                return Err(InboxError::InvalidState);
            }
            Some(
                serde_json::to_string(&Object(GapV1 {
                    from: span.from,
                    to: span.to,
                    reason: ReasonTag::from(span.reason),
                }))
                .map_err(|_| InboxError::InvalidEncoding)?,
            )
        }
    };
    let registration = match entry.registration() {
        None => None,
        Some(reg) => Some(
            serde_json::to_string(&Object(RegistrationV1 {
                application: reg.application.clone(),
                environment: reg.environment.clone(),
            }))
            .map_err(|_| InboxError::InvalidEncoding)?,
        ),
    };
    serde_json::to_string(&EntryV1 {
        sequence: entry.sequence(),
        at: entry.at(),
        read: entry.read(),
        event,
        after_gap,
        registration,
    })
    .map_err(|_| InboxError::InvalidEncoding)
}

/// Decodes one entry text strictly: the frame first, then the event text
/// through the accepted record codec, then each required-nullable context
/// through its own map — the gap rehydrated with the EVENT's target, its
/// own bounds preserved. Every structural refusal is coded; nothing
/// defaults.
pub(super) fn decode_entry(text: &str) -> Result<Entry, InboxError> {
    let Object(dto): Object<EntryV1> =
        serde_json::from_str(text).map_err(|_| InboxError::InvalidEncoding)?;
    let event = CapturedEvent::from_checkpoint(dto.event.as_bytes()).map_err(record_error)?;
    let after_gap = match &dto.after_gap {
        None => None,
        Some(gap_text) => {
            let Object(gap): Object<GapV1> =
                serde_json::from_str(gap_text).map_err(|_| InboxError::InvalidEncoding)?;
            if gap.from >= gap.to {
                return Err(InboxError::InvalidState);
            }
            Some(GapFact::new(
                event.identity().target(),
                CheckGap {
                    from: gap.from,
                    to: gap.to,
                    reason: gap.reason.into(),
                },
                gap.to,
            ))
        }
    };
    let registration = match &dto.registration {
        None => None,
        Some(reg_text) => {
            let Object(reg): Object<RegistrationV1> =
                serde_json::from_str(reg_text).map_err(|_| InboxError::InvalidEncoding)?;
            Some(AppRegistration {
                application: reg.application,
                environment: reg.environment,
            })
        }
    };
    model::Entry::restore(
        dto.sequence,
        dto.at,
        dto.read,
        event,
        after_gap,
        registration,
    )
}
