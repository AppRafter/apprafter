// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private event codec's encode half (WI-789): one payload family's
//! stored fact as its strict fieldwise DTO, then the five-key V1 root.
//! The update candidate's and the backup stamp's DTO values are the RAW
//! identity keys taken from the identity subject — never the sanitized
//! display copies — and a record whose identity answers for another
//! target, kind or family is a coded [`RecordCodecError::InvalidState`],
//! never a default. The degraded registration alone is nested, as
//! required-nullable opaque JSON TEXT. Nothing here touches a file, a
//! clock or an engine: the bytes leave only as the return value.

use serde::Serialize;

use apprafter_desktop_ipc::InboxKind;

use super::fields::{
    reg_text, ApprovalDto, BackOnlineDto, BackupDto, BackupFailedDto, ConditionDto, DegradedDto,
    GapDto, IntegrityDto, OfflineDto, RecoveredDto, UpdateDto, WarnDto,
};
use super::tags::{GapReasonTag, KindTag, PolarityTag, ReachTag, RecoveryTag, SourceTag};
use super::{CapturedEvent, Payload, RecordCodecError, RootV1, Subject};

/// The record as private V1 bytes: the stored family DTO as the root's
/// ORIGINAL payload text under exactly the five identity keys. Every
/// internal inconsistency — a subject that answers for another family, a
/// fact whose target or kind differs from the record's identity, a gap
/// span that is not a span — refuses as [`RecordCodecError::InvalidState`]
/// before any byte exists.
pub(super) fn checkpoint(record: &CapturedEvent) -> Result<Vec<u8>, RecordCodecError> {
    match &record.payload {
        Payload::Approval(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &ApprovalDto {
                namespace: fact.namespace.clone(),
                name: fact.name.clone(),
                created: fact.created.clone(),
                classification: fact.classification.clone(),
                initial: fact.initial,
            },
        ),
        Payload::Degraded(fact) => {
            let registration = match &fact.registration {
                None => None,
                Some(reg) => Some(reg_text(reg)?),
            };
            frame(
                record,
                fact.kind,
                &fact.target,
                fact.found_at,
                &DegradedDto {
                    namespace: fact.namespace.clone(),
                    name: fact.name.clone(),
                    source: SourceTag::from(fact.source),
                    occurrence: fact.occurrence.clone(),
                    reason: fact.reason.clone(),
                    message: fact.message.clone(),
                    registration,
                    naming_failed: fact.naming_failed,
                },
            )
        }
        Payload::Recovered(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &RecoveredDto {
                namespace: fact.namespace.clone(),
                name: fact.name.clone(),
                source: SourceTag::from(fact.source),
                occurrence: fact.occurrence.clone(),
                reason: RecoveryTag::from(fact.reason),
                remaining_problem: fact.remaining_problem,
            },
        ),
        Payload::Condition(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &ConditionDto {
                condition_type: fact.condition_type.clone(),
                last_transition: fact.last_transition.clone(),
                status: fact.status.clone(),
                polarity: fact.polarity.map(PolarityTag::from),
                reason: fact.reason.clone(),
                message: fact.message.clone(),
                not_current: fact.not_current,
            },
        ),
        Payload::Update(fact) => {
            let Subject::Update { candidate } = record.identity().subject() else {
                return Err(RecordCodecError::InvalidState);
            };
            frame(
                record,
                fact.kind,
                &fact.target,
                fact.found_at,
                &UpdateDto {
                    candidate: candidate.clone(),
                },
            )
        }
        Payload::Offline(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &OfflineDto {
                source: ReachTag::from(fact.source),
                occurrences: fact.occurrences,
                initial: fact.initial,
            },
        ),
        Payload::BackOnline(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &BackOnlineDto {
                source: ReachTag::from(fact.source),
                occurrences: fact.occurrences,
                initial: fact.initial,
            },
        ),
        Payload::BackupFailed(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &BackupFailedDto {
                occurrences: fact.occurrences,
                initial: fact.initial,
                reason: fact.reason.clone(),
                since: fact.since.clone(),
                check_verdict: fact.check_verdict,
            },
        ),
        Payload::Warn(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &WarnDto {
                occurrences: fact.occurrences,
            },
        ),
        Payload::Backup(fact) => {
            let Subject::Completion { last_success } = record.identity().subject() else {
                return Err(RecordCodecError::InvalidState);
            };
            frame(
                record,
                fact.kind,
                &fact.target,
                fact.found_at,
                &BackupDto {
                    last_success: last_success.clone(),
                },
            )
        }
        Payload::Integrity(fact) => frame(
            record,
            fact.kind,
            &fact.target,
            fact.found_at,
            &IntegrityDto {
                last_transition: fact.last_transition.clone(),
                reason: fact.reason.clone(),
            },
        ),
        Payload::Gap(fact) => {
            if fact.gap().from >= fact.gap().to {
                return Err(RecordCodecError::InvalidState);
            }
            frame(
                record,
                fact.kind(),
                fact.target(),
                fact.found_at(),
                &GapDto {
                    from: fact.gap().from,
                    to: fact.gap().to,
                    reason: GapReasonTag::from(fact.gap().reason),
                },
            )
        }
    }
}

/// Frames one family's payload text under the root's identity keys, after
/// the internal consistency gate: the record's own identity must answer
/// for the same target and kind, or nothing is encoded.
fn frame(
    record: &CapturedEvent,
    kind: InboxKind,
    target: &str,
    found_at: u64,
    payload: &impl Serialize,
) -> Result<Vec<u8>, RecordCodecError> {
    if record.identity().target() != target || record.identity().kind() != kind {
        return Err(RecordCodecError::InvalidState);
    }
    let payload = serde_json::to_string(payload).map_err(|_| RecordCodecError::InvalidEncoding)?;
    let root = RootV1 {
        version: 1,
        target: target.to_string(),
        kind: KindTag::from(kind),
        found_at,
        payload,
    };
    serde_json::to_vec(&root).map_err(|_| RecordCodecError::InvalidEncoding)
}
