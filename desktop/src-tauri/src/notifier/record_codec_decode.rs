// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private event codec's decode half (WI-789): the V1 root's ORIGINAL
//! payload text goes, byte for byte, to the family decoder the kind label
//! selects — no incoming value is pre-parsed, re-encoded or normalized,
//! and every structural state a capture could not produce (a backwards
//! gap span, a stored free head beyond the accepted bound) is a coded
//! [`RecordCodecError::InvalidState`]. The validated DTO rebuilds a
//! TEMPORARY typed draft INSIDE the codec, which the accepted capture
//! re-projects: a restored snapshot representation — never a new producer
//! event, never an engine observation — and the gap rehydrates only an
//! already-closed fact through the crate-private constructor, never a
//! minted runtime cadence.

use serde::de::DeserializeOwned;

use apprafter_desktop_ipc::CheckGap;

use super::checkpoint_object::Object;
use super::fields::{
    ensure_head, reg_from_text, ApprovalDto, BackOnlineDto, BackupDto, BackupFailedDto,
    ConditionDto, DegradedDto, GapDto, IntegrityDto, OfflineDto, RecoveredDto, UpdateDto, WarnDto,
};
use super::tags::KindTag;
use super::{
    ApprovalFound, BackOnlineFact, BackupFailedFact, CapturedEvent, CompletionFact, ConditionFact,
    DegradedFact, EventDraft, GapFact, IntegrityFailedFact, OfflineFact, PlatformFact,
    RecordCodecError, RecoveredFact, RootV1, UpdateFact, WarnFact,
};

/// Restores one captured record from private V1 bytes: the root decodes
/// strictly (map only, all five keys, string-first kind), the version gate
/// answers before anything is built, and the selected family DTO rebuilds
/// the temporary draft the accepted capture re-projects. A failure never
/// returns a partial record.
pub(super) fn restore(bytes: &[u8]) -> Result<CapturedEvent, RecordCodecError> {
    let Object(root): Object<RootV1> =
        serde_json::from_slice(bytes).map_err(|_| RecordCodecError::InvalidEncoding)?;
    if root.version != 1 {
        return Err(RecordCodecError::UnsupportedVersion);
    }
    let draft = match root.kind {
        KindTag::Approval => EventDraft::Approval(approval(&root)?),
        KindTag::Degraded => EventDraft::Degraded(degraded(&root)?),
        KindTag::Recovered => EventDraft::Recovered(recovered(&root)?),
        KindTag::Platform | KindTag::Pressure => {
            EventDraft::Platform(PlatformFact::Condition(condition(&root)?))
        }
        KindTag::Update => EventDraft::Platform(PlatformFact::Update(update(&root)?)),
        KindTag::Offline => EventDraft::Offline(offline(&root)?),
        KindTag::BackOnline => EventDraft::BackOnline(back_online(&root)?),
        KindTag::BackupFailed => EventDraft::BackupFailed(backup_failed(&root)?),
        KindTag::Warn => EventDraft::Warn(warn(&root)?),
        KindTag::Backup => EventDraft::Backup(backup(&root)?),
        KindTag::IntegrityFailed => EventDraft::IntegrityFailed(integrity(&root)?),
        KindTag::Gap => EventDraft::Gap(gap(&root)?),
    };
    Ok(CapturedEvent::capture(&draft))
}

/// One family's strict payload decode: the root's ORIGINAL payload text,
/// as its own bytes, through the map-only `Object` guard — duplicates,
/// unknown fields, missing keys, positional arrays and non-string tags all
/// refuse as [`RecordCodecError::InvalidEncoding`].
fn payload_of<T: DeserializeOwned>(root: &RootV1) -> Result<T, RecordCodecError> {
    let Object(dto): Object<T> = serde_json::from_slice(root.payload.as_bytes())
        .map_err(|_| RecordCodecError::InvalidEncoding)?;
    Ok(dto)
}

/// The approval family: the plan identity verbatim, the sanitized
/// classification head bounded, the initial marker.
fn approval(root: &RootV1) -> Result<ApprovalFound, RecordCodecError> {
    let dto: ApprovalDto = payload_of(root)?;
    if let Some(head) = &dto.classification {
        ensure_head(head)?;
    }
    Ok(ApprovalFound {
        target: root.target.clone(),
        namespace: dto.namespace,
        name: dto.name,
        created: dto.created,
        classification: dto.classification,
        found_at: root.found_at,
        initial: dto.initial,
        kind: root.kind.inbox(),
    })
}

/// The degraded family: both stored heads bounded, the registration text
/// decoded through its own strict map.
fn degraded(root: &RootV1) -> Result<DegradedFact, RecordCodecError> {
    let dto: DegradedDto = payload_of(root)?;
    ensure_head(&dto.reason)?;
    ensure_head(&dto.message)?;
    let registration = match &dto.registration {
        None => None,
        Some(text) => Some(reg_from_text(text)?),
    };
    Ok(DegradedFact {
        target: root.target.clone(),
        namespace: dto.namespace,
        name: dto.name,
        source: dto.source.into(),
        occurrence: dto.occurrence,
        reason: dto.reason,
        message: dto.message,
        registration,
        naming_failed: dto.naming_failed,
        found_at: root.found_at,
        kind: root.kind.inbox(),
    })
}

/// The recovered family: the retired occurrence, its prior channel, the
/// honest removal reason.
fn recovered(root: &RootV1) -> Result<RecoveredFact, RecordCodecError> {
    let dto: RecoveredDto = payload_of(root)?;
    Ok(RecoveredFact {
        target: root.target.clone(),
        namespace: dto.namespace,
        name: dto.name,
        source: dto.source.into(),
        occurrence: dto.occurrence,
        reason: dto.reason.into(),
        remaining_problem: dto.remaining_problem,
        found_at: root.found_at,
        kind: root.kind.inbox(),
    })
}

/// The condition family (`Platform` and `Pressure` alike): both stored
/// heads bounded, the polarity tag nullable.
fn condition(root: &RootV1) -> Result<ConditionFact, RecordCodecError> {
    let dto: ConditionDto = payload_of(root)?;
    ensure_head(&dto.reason)?;
    ensure_head(&dto.message)?;
    Ok(ConditionFact {
        target: root.target.clone(),
        kind: root.kind.inbox(),
        condition_type: dto.condition_type,
        last_transition: dto.last_transition,
        status: dto.status,
        polarity: dto.polarity.map(Into::into),
        reason: dto.reason,
        message: dto.message,
        not_current: dto.not_current,
        found_at: root.found_at,
    })
}

/// The update family: the RAW candidate key rides the temporary fact; the
/// accepted capture re-derives the display head and the identity from it.
fn update(root: &RootV1) -> Result<UpdateFact, RecordCodecError> {
    let dto: UpdateDto = payload_of(root)?;
    Ok(UpdateFact {
        target: root.target.clone(),
        kind: root.kind.inbox(),
        candidate: dto.candidate,
        found_at: root.found_at,
    })
}

/// The offline family: the confirming reach, counter and initial marker.
fn offline(root: &RootV1) -> Result<OfflineFact, RecordCodecError> {
    let dto: OfflineDto = payload_of(root)?;
    Ok(OfflineFact {
        target: root.target.clone(),
        source: dto.source.into(),
        occurrences: dto.occurrences,
        initial: dto.initial,
        found_at: root.found_at,
        kind: root.kind.inbox(),
    })
}

/// The back-online family: the confirming reach, counter and initial
/// marker.
fn back_online(root: &RootV1) -> Result<BackOnlineFact, RecordCodecError> {
    let dto: BackOnlineDto = payload_of(root)?;
    Ok(BackOnlineFact {
        target: root.target.clone(),
        source: dto.source.into(),
        occurrences: dto.occurrences,
        initial: dto.initial,
        found_at: root.found_at,
        kind: root.kind.inbox(),
    })
}

/// The backup-failed family: the stored reason head bounded, the raw
/// nullable `since` mark and check verdict verbatim.
fn backup_failed(root: &RootV1) -> Result<BackupFailedFact, RecordCodecError> {
    let dto: BackupFailedDto = payload_of(root)?;
    ensure_head(&dto.reason)?;
    Ok(BackupFailedFact {
        target: root.target.clone(),
        kind: root.kind.inbox(),
        occurrences: dto.occurrences,
        initial: dto.initial,
        reason: dto.reason,
        since: dto.since,
        check_verdict: dto.check_verdict,
        found_at: root.found_at,
    })
}

/// The warn family: the occurrence counter, no free field.
fn warn(root: &RootV1) -> Result<WarnFact, RecordCodecError> {
    let dto: WarnDto = payload_of(root)?;
    Ok(WarnFact {
        target: root.target.clone(),
        kind: root.kind.inbox(),
        occurrences: dto.occurrences,
        found_at: root.found_at,
    })
}

/// The backup-completed family: the RAW last-success key rides the
/// temporary fact, exactly as the update family does.
fn backup(root: &RootV1) -> Result<CompletionFact, RecordCodecError> {
    let dto: BackupDto = payload_of(root)?;
    Ok(CompletionFact {
        target: root.target.clone(),
        last_success: dto.last_success,
        found_at: root.found_at,
        kind: root.kind.inbox(),
    })
}

/// The integrity family: the raw mark verbatim, the stored reason head
/// bounded.
fn integrity(root: &RootV1) -> Result<IntegrityFailedFact, RecordCodecError> {
    let dto: IntegrityDto = payload_of(root)?;
    ensure_head(&dto.reason)?;
    Ok(IntegrityFailedFact {
        target: root.target.clone(),
        kind: root.kind.inbox(),
        last_transition: dto.last_transition,
        reason: dto.reason,
        found_at: root.found_at,
    })
}

/// The gap family: only an ALREADY-closed span rehydrates, its bounds
/// strictly ordered, through the crate-private constructor that freezes
/// kind and `read` — no new runtime event, no cadence computation.
fn gap(root: &RootV1) -> Result<GapFact, RecordCodecError> {
    let dto: GapDto = payload_of(root)?;
    if dto.from >= dto.to {
        return Err(RecordCodecError::InvalidState);
    }
    Ok(GapFact::new(
        &root.target,
        CheckGap {
            from: dto.from,
            to: dto.to,
            reason: dto.reason.into(),
        },
        root.found_at,
    ))
}
