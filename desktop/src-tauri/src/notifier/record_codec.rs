// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The captured event record's private versioned byte codec (WI-789): one
//! fail-closed V1 frame — exactly the five root keys `version`, `target`,
//! `kind`, `foundAt`, `payload` — carrying the ORIGINAL JSON TEXT of one
//! strict fieldwise family DTO, so an already-sanitized [`CapturedEvent`]
//! survives as owned bytes and comes back whole for the owner-only durable
//! store a later leaf reads. Not a public wire format and not a store: the
//! bytes leave only as a return value, and no file, clock, environment or
//! network lives here.
//!
//! The frame reuses the accepted checkpoint guards unchanged — the
//! map-only `Object` and the string-first/required-nullable scalar
//! helpers — so no positional array, duplicate key, unknown field,
//! missing key, wrong-typed value or non-string enum label ever decodes,
//! and nothing is defaulted. The payload is carried as the root's own
//! String and passed as its ORIGINAL bytes to the selected family decoder;
//! no incoming value is pre-parsed or re-encoded. The business facts, the
//! draft, the words and the identity gain no serde: only these private
//! DTOs derive it, and no business struct changes shape.
//!
//! The typed identity exception is preserved exactly: the update
//! candidate's and the backup stamp's RAW key strings are encoded from the
//! identity subject (never the sanitized display copies), so the restored
//! record's identity — and only it — still answers with the raw key. Every
//! decode rebuilds a temporary typed draft INSIDE the codec and re-projects
//! it through the accepted capture: a restored snapshot representation,
//! never a new producer event and never an engine observation.

use serde::{Deserialize, Serialize};

use apprafter_core::platform::ConditionPolarity;

use super::super::applications::{DegradedFact, OccurrenceSource, RecoveredFact, RecoveryReason};
use super::super::approvals::ApprovalFound;
use super::super::backup_completion::CompletionFact;
use super::super::backup_health::{BackupFailedFact, WarnFact};
use super::super::backup_integrity::IntegrityFailedFact;
use super::super::engine::EventDraft;
use super::super::gaps::GapFact;
use super::super::identity::Subject;
use super::super::inputs::ReachKind;
use super::super::platform::{ConditionFact, PlatformFact, UpdateFact};
use super::super::reach::{BackOnlineFact, OfflineFact};
use super::super::redact::HEAD_MAX_CHARS;
use super::{CapturedEvent, Payload};

#[path = "record_codec_tags.rs"]
mod tags;

#[path = "record_codec_fields.rs"]
mod fields;

#[path = "record_codec_encode.rs"]
mod encode;

#[path = "record_codec_decode.rs"]
mod decode;

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

#[path = "checkpoint_scalar.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_scalar;

use checkpoint_scalar::string_tag;
use tags::KindTag;

/// Why the private codec refused, as coded units: never a serde message, a
/// byte echo, a payload value or a panic — the variants are the whole
/// story, and callers match on the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordCodecError {
    /// The bytes are not a decodable V1 record: not JSON, not UTF-8, not a
    /// named map, a missing, duplicated or unknown key, a wrong-typed
    /// value, or an enum label that is not its exact frozen string.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not
    /// carry.
    UnsupportedVersion,
    /// The keys describe a state no capture could produce: an identity
    /// that answers for another target, kind or family; a gap span whose
    /// bounds are not a span; or a stored free head beyond the accepted
    /// redactor's bound.
    InvalidState,
}

/// The private V1 root: EXACTLY the five required camelCase keys. The
/// payload is the ORIGINAL JSON TEXT of one family DTO — a String, decoded
/// strictly in its own right, never pre-parsed or re-encoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RootV1 {
    version: u64,
    target: String,
    #[serde(deserialize_with = "string_tag")]
    kind: KindTag,
    found_at: u64,
    payload: String,
}

impl CapturedEvent {
    /// This captured record as private V1 checkpoint bytes: the stored
    /// family DTO under exactly the five identity keys, the update
    /// candidate's and backup stamp's RAW key values riding as the explicit
    /// typed-identity exception. No file is touched, no event is emitted
    /// and the record itself is left untouched.
    pub fn checkpoint(&self) -> Result<Vec<u8>, RecordCodecError> {
        encode::checkpoint(self)
    }

    /// Restores one captured record from private V1 checkpoint bytes: a
    /// strict, fail-closed decode whose validated temporary draft is
    /// re-projected through the accepted capture, so the answer is a
    /// restored snapshot representation with its ORIGINAL typed identity —
    /// never a new producer event. A refusal is one coded unit error and
    /// never a default, a partial record or a byte echo.
    pub fn from_checkpoint(bytes: &[u8]) -> Result<Self, RecordCodecError> {
        decode::restore(bytes)
    }
}
