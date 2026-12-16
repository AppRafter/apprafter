// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private event codec's fieldwise V1 DTOs (WI-789): one strict
//! private DTO per payload family, carrying exactly the stored fact's own
//! fields minus the root's `target`/`kind`/`foundAt` — never the business
//! structs themselves, which gain no serde. Every key is required;
//! nullability is explicit through the accepted `checkpoint_scalar`
//! helpers (`null` is a value, a missing key never is); every enum tag
//! arrives as a string first; unknown fields, duplicate keys, positional
//! arrays and wrong-typed values all fail closed. The degraded
//! registration rides as required-nullable opaque JSON TEXT through the
//! same map-only `Object` guard, so the nested shape is as strict as the
//! root and `None` never masquerades as a missing key. Stored free heads
//! are checked against the accepted redactor's own bound: capture can
//! never store more, so more is a state no capture produced.

use serde::{Deserialize, Serialize};

use apprafter_core::rollup::AppRegistration;

use super::checkpoint_object::Object;
use super::checkpoint_scalar::{null_or_some, string_tag};
use super::tags::{GapReasonTag, PolarityTag, ReachTag, RecoveryTag, SourceTag};
use super::RecordCodecError;
use super::HEAD_MAX_CHARS;

/// The accepted redactor's head bound, reused verbatim: a stored free head
/// never exceeds it, so a decoded value that would is refused, not
/// normalized.
pub(super) fn ensure_head(value: &str) -> Result<(), RecordCodecError> {
    if value.chars().count() <= HEAD_MAX_CHARS {
        Ok(())
    } else {
        Err(RecordCodecError::InvalidState)
    }
}

/// A nullable enum tag through the required-nullable boundary: `null` is
/// [`None`], a JSON string is the tag, and any other shape — the
/// externally tagged enum object included — refuses before the visitor.
fn null_or_string_tag<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    match null_or_some::<D, String>(deserializer)? {
        None => Ok(None),
        Some(tag) => {
            T::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(&tag)).map(Some)
        }
    }
}

/// The degraded registration's own strict private DTO: the two optional
/// label keys, both required-nullable so `Some`'s empty registration stays
/// a whole map and never collapses into a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegDto {
    #[serde(deserialize_with = "null_or_some")]
    application: Option<String>,
    #[serde(deserialize_with = "null_or_some")]
    environment: Option<String>,
}

/// The registration as required-nullable opaque JSON TEXT: `None` is
/// `null`, `Some` — including the empty registration — is a whole strict
/// map. No business struct derives serde.
pub(super) fn reg_text(reg: &AppRegistration) -> Result<String, RecordCodecError> {
    serde_json::to_string(&Object(RegDto {
        application: reg.application.clone(),
        environment: reg.environment.clone(),
    }))
    .map_err(|_| RecordCodecError::InvalidEncoding)
}

/// Decodes the registration text strictly: map only, both keys present, no
/// duplicate and no unknown field — never a default.
pub(super) fn reg_from_text(text: &str) -> Result<AppRegistration, RecordCodecError> {
    let Object(dto): Object<RegDto> =
        serde_json::from_str(text).map_err(|_| RecordCodecError::InvalidEncoding)?;
    Ok(AppRegistration {
        application: dto.application,
        environment: dto.environment,
    })
}

/// The approval payload: the plan identity verbatim, the sanitized
/// classification head (nullable), the initial marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ApprovalDto {
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) created: String,
    #[serde(deserialize_with = "null_or_some")]
    pub(super) classification: Option<String>,
    pub(super) initial: bool,
}

/// The degraded payload: the row identity and raw occurrence mark, the
/// prior channel tag, the stored joined-fixed-point pair, the registration
/// as required-nullable opaque JSON TEXT, the naming flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct DegradedDto {
    pub(super) namespace: String,
    pub(super) name: String,
    #[serde(deserialize_with = "string_tag")]
    pub(super) source: SourceTag,
    pub(super) occurrence: String,
    pub(super) reason: String,
    pub(super) message: String,
    #[serde(deserialize_with = "null_or_some")]
    pub(super) registration: Option<String>,
    pub(super) naming_failed: bool,
}

/// The recovered payload: the retired occurrence and its prior channel
/// tag, the honest removal-reason tag, the remaining-problem flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct RecoveredDto {
    pub(super) namespace: String,
    pub(super) name: String,
    #[serde(deserialize_with = "string_tag")]
    pub(super) source: SourceTag,
    pub(super) occurrence: String,
    #[serde(deserialize_with = "string_tag")]
    pub(super) reason: RecoveryTag,
    pub(super) remaining_problem: bool,
}

/// A platform condition payload: the operator's condition key and raw
/// marks, the required-nullable polarity tag, the stored sanitized pair,
/// the not-current flag. `Platform` and `Pressure` share this family; the
/// root kind carries which.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ConditionDto {
    pub(super) condition_type: String,
    pub(super) last_transition: String,
    pub(super) status: String,
    #[serde(deserialize_with = "null_or_string_tag")]
    pub(super) polarity: Option<PolarityTag>,
    pub(super) reason: String,
    pub(super) message: String,
    pub(super) not_current: bool,
}

/// The update payload: the candidate as its RAW typed identity key — the
/// explicit B36 exception — never the sanitized display copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct UpdateDto {
    pub(super) candidate: String,
}

/// The offline payload: the confirming reach tag, the occurrence counter,
/// the initial marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct OfflineDto {
    #[serde(deserialize_with = "string_tag")]
    pub(super) source: ReachTag,
    pub(super) occurrences: u64,
    pub(super) initial: bool,
}

/// The back-online payload: the confirming reach tag, the occurrence
/// counter, the initial marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct BackOnlineDto {
    #[serde(deserialize_with = "string_tag")]
    pub(super) source: ReachTag,
    pub(super) occurrences: u64,
    pub(super) initial: bool,
}

/// The backup-failed payload: the counter, the initial marker, the stored
/// sanitized reason head, the raw nullable `since` mark, the check verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct BackupFailedDto {
    pub(super) occurrences: u64,
    pub(super) initial: bool,
    pub(super) reason: String,
    #[serde(deserialize_with = "null_or_some")]
    pub(super) since: Option<String>,
    pub(super) check_verdict: bool,
}

/// The warn payload: the occurrence counter — the fact carries no free
/// field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct WarnDto {
    pub(super) occurrences: u64,
}

/// The backup-completed payload: the runner's last-success stamp as its
/// RAW typed identity key — the explicit B36 exception.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct BackupDto {
    pub(super) last_success: String,
}

/// The integrity payload: the raw condition mark and the stored sanitized
/// reason head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct IntegrityDto {
    pub(super) last_transition: String,
    pub(super) reason: String,
}

/// The gap payload: the already-closed span's exact bounds and the
/// captured reason tag. `from` strictly before `to` is a structural state
/// check, not a policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct GapDto {
    pub(super) from: u64,
    pub(super) to: u64,
    #[serde(deserialize_with = "string_tag")]
    pub(super) reason: GapReasonTag,
}
