// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The service's cohesive engine-to-commit half (WI-805): one actual
//! [`SampledReport`] plus the caller's explicit cadence/found-at, optional
//! historical cause and nullable last-contact ride the accepted pipeline —
//! a fresh [`TargetEngine`] restored from the durable [`SavedObservation`]
//! frame EVERY attempt, the cause captured (a cause the restored engine
//! already holds wins), the accepted `project_reading` projection, one
//! transactional `engine.observe` in the caller's explicit mode — into
//! typed drafts, captured through [`CapturedEvent::capture`], the batch's
//! actual closed gap attached to the NON-gap rows, then `engine.checkpoint`
//! and ONE [`InboxStore::commit`] with the expected epoch, the exact
//! nullable stamps and `found_at` as the append instant.
//!
//! No duplicate hysteresis/reach/health/dedupe/cadence rule exists here:
//! the engine's own trackers own them, the same-(checked_at, reach) replay
//! handling included. A failed commit propagates and keeps NOTHING in
//! memory — the local engine drops, the next attempt reloads the durable
//! frame — and the typed outcome answers only after durability succeeded.
//! No retry or write swallowing, no sink or OS notification, no raw report
//! persistence: redaction stays solely the [`CapturedEvent`] path, and no
//! registration labels are invented here (a caller-supplied mapping is a
//! separately scoped later need).

use apprafter_desktop_ipc::InboxKind;

// This leaf is a GRANDCHILD (mounted by `service.rs`'s own `#[path]`
// child), so every notifier sibling rides `super::super` — the same
// shifted route the observation leaf under `inbox` uses (GOTCHA-529).
use super::super::approvals::ApprovalFound;
use super::super::engine::{EventDraft, ObservationMode, TargetEngine};
use super::super::gaps::CapturedCause;
use super::super::inbox::{AppendInput, AppendOutcome, CommitOutcome, ObservationCommit};
use super::super::inputs::project_reading;
use super::super::reader::SampledReport;
use super::super::record::CapturedEvent;
use super::super::words::{carried_approval_notice, ApprovalNotice};
use super::{NotifierService, ServiceError};

/// One observation attempt's explicit input: the actual sampled report
/// (whose `checked_at` is the reading's stamp and an actual check's saved
/// stamp), the declared positive effective cadence (the restore/commit
/// gate), the caller's `found_at` instant (the engine's found-at and the
/// commit's append stamp), the explicit engine mode, the caller's optional
/// historical cause, and the caller's nullable last-contact stamp. Exact
/// accepted types — no parallel DTO.
pub struct ObserveInput<'a> {
    /// The actual sample: the core's own report, moved through whole.
    pub sampled: &'a SampledReport,
    /// The target's current positive effective own cadence.
    pub effective_cadence_ms: u64,
    /// When this fact was found (`0`/`u64::MAX` legitimate).
    pub found_at: u64,
    /// The caller's declared mode: [`ObservationMode::ActualCheck`] for a
    /// real read (its inner cadence is the engine's gap threshold) or
    /// [`ObservationMode::ProvidedView`] for an explicit cached view that
    /// never moves the gap cursor.
    pub mode: ObservationMode,
    /// The optional historical cause captured at the pause; engine first.
    pub cause: Option<CapturedCause>,
    /// The caller's last-contact stamp; `None` is never contacted.
    pub last_contact: Option<u64>,
}

/// What one observation attempt answers once durability succeeded: the
/// actual combined commit outcome, plus WI-977's ephemeral generic
/// approval notice this commit earns. The notice is render-time output —
/// target-only/count-only, carried for the caller's cycle report, never
/// persisted here and never delivered anywhere by this leaf.
#[derive(Debug, Clone)]
pub struct ObserveOutcome {
    /// The combined events+observation commit's actual outcome.
    pub commit: CommitOutcome,
    /// The one generic approval notice the commit earned: `None` unless
    /// the durable append genuinely newly persisted non-initial eligible
    /// approval facts (the store's own `Inserted` outcomes decide;
    /// duplicates, folds and discarded rows never notify, and a refused or
    /// superseded commit answers an error instead of a notice).
    pub approval_notice: Option<ApprovalNotice>,
}

impl NotifierService {
    /// One observation attempt under the service's one internal hold — the
    /// durable frame read, the fresh restored engine, the whole pipeline
    /// and the ONE combined commit — so no concurrent mutation can slip
    /// between the epoch read and the gated commit. Errors propagate; the
    /// in-memory engine is a local that drops either way.
    pub fn observe(
        &self,
        target: &str,
        input: ObserveInput<'_>,
    ) -> Result<ObserveOutcome, ServiceError> {
        let inner = self.hold();
        let saved = inner
            .inbox
            .observation(target, input.effective_cadence_ms)
            .map_err(ServiceError::Store)?;
        let mut engine =
            TargetEngine::new(target, input.effective_cadence_ms).map_err(ServiceError::Engine)?;
        if let Some(saved) = &saved {
            engine
                .restore_checkpoint(&saved.checkpoint)
                .map_err(ServiceError::Checkpoint)?;
        }
        engine.capture_cause(input.cause);
        let reading = project_reading(&input.sampled.report, input.sampled.checked_at);
        let batch = engine
            .observe(&reading, input.found_at, input.mode)
            .map_err(ServiceError::Engine)?;
        // The batch's actual closed gap (at most one, from the actual
        // check's cursor) rides every NON-gap row; a gap row carries none.
        let gap = batch.drafts.iter().find_map(|draft| match draft {
            EventDraft::Gap(fact) => Some(fact),
            _ => None,
        });
        let captured: Vec<CapturedEvent> =
            batch.drafts.iter().map(CapturedEvent::capture).collect();
        let inputs: Vec<AppendInput<'_>> = captured
            .iter()
            .map(|event| AppendInput {
                event,
                after_gap: if event.identity().kind() == InboxKind::Gap {
                    None
                } else {
                    gap
                },
                registration: None,
            })
            .collect();
        let checkpoint = engine.checkpoint().map_err(ServiceError::Checkpoint)?;
        // An actual check stamps this sample's instant; a provided view
        // leaves the saved stamp exactly as it stands (`None` = never).
        let checked_at = match input.mode {
            ObservationMode::ActualCheck { .. } => Some(input.sampled.checked_at),
            ObservationMode::ProvidedView => saved.as_ref().and_then(|s| s.checked_at),
        };
        // The caller's stamp rides only forward: merged with the FRESH
        // durable contact under this same hold, an older caller value (its
        // own durable read predating a foreground contact) never rewinds
        // the persisted stamp (B24).
        let durable_contact = saved.as_ref().and_then(|saved| saved.last_contact);
        let last_contact = match (input.last_contact, durable_contact) {
            (Some(caller), Some(durable)) => Some(caller.max(durable)),
            (caller, durable) => caller.or(durable),
        };
        let commit = ObservationCommit {
            target,
            effective_cadence_ms: input.effective_cadence_ms,
            checkpoint: &checkpoint,
            checked_at,
            last_contact,
            expected_epoch: saved.as_ref().map(|s| s.epoch),
        };
        let outcome = inner
            .inbox
            .commit(&inputs, &commit, input.found_at)
            .map_err(ServiceError::Store)?;
        // WI-977's carry: the one generic approval notice THIS commit earns,
        // from the actual durable append outcomes beside the batch's own
        // drafts (index-aligned one-to-one). Only an approval fact the store
        // answers `Inserted` — genuinely newly persisted — can notify; a
        // duplicate, folded or discarded row never does, so a repeated
        // sample or replayed restart stays quiet. No re-diff, no fresh
        // cluster query, no Inbox reread, and no plan field rides out: the
        // B100 wording carries only the target and the count.
        let inserted: Vec<ApprovalFound> = batch
            .drafts
            .iter()
            .zip(outcome.events.iter())
            .filter_map(|(draft, appended)| match (draft, appended) {
                (EventDraft::Approval(found), AppendOutcome::Inserted(_)) => Some(found.clone()),
                _ => None,
            })
            .collect();
        let approval_notice = carried_approval_notice(target, &inserted);
        Ok(ObserveOutcome {
            commit: outcome,
            approval_notice,
        })
    }
}
