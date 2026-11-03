// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's per-target composition engine (WI-744): one caller-owned
//! [`TargetEngine`] per store and target that drives the eight existing pure
//! components — the seven domain diff trackers plus the gap cursor — over
//! every provided [`Reading`], returning the typed event drafts they actually
//! emitted. Nothing is re-derived: health, polarity, semver, horizons, backup
//! enabling, initial markers, reach hysteresis and gap classification stay
//! inside their own components; the engine only sequences them.
//!
//! Each [`TargetEngine::observe`] is one transaction. The target guard runs
//! first, then the WHOLE engine is cloned as a local draft, every component
//! observes that draft, and only after all of them — the optional gap check
//! always last — succeed is the draft committed to `self` and the batch
//! returned. Any error (a counter overflow, a backwards clock, an
//! unclassified gap, a zero cadence) discards the draft: no event, no partial
//! commit, no counter advance, and the exact facts the failed attempt held
//! stay pending for a corrected retry.
//!
//! Both [`ObservationMode`]s diff every provided reading through all seven
//! domain trackers (B87); only [`ObservationMode::ActualCheck`] records the
//! gap check — a cached view rendered for the UI is never an actual check.
//! The caller promises a mode's physical meaning; this pure API verifies no
//! hook, read or provenance. The batch is one owned [`Vec`] of
//! [`EventDraft`]s in a deterministic group order — approvals, apps
//! degraded, apps recovered, platform, reach, backup health, completion,
//! integrity, gap — with no global chronology policy. Drafts are short-lived,
//! non-serializable typed facts for a later redactor/inbox consumer
//! (WI-698); no dedup beyond the components' own, no UI counts, no words.
//! No scheduling, backoff, report read, store, clock, thread, reader or
//! target registry lives here.

use apprafter_desktop_ipc::InboxKind;

use super::applications::{AppTracker, DegradedFact, RecoveredFact};
use super::approvals::{ApprovalFound, ApprovalTracker};
use super::backup_completion::{BackupCompletionTracker, CompletionFact};
use super::backup_health::{BackupFailedFact, BackupHealthTracker, HealthError, WarnFact};
use super::backup_integrity::{BackupIntegrityTracker, IntegrityFailedFact};
use super::gaps::{CapturedCause, GapCursor, GapCursorError, GapError, GapFact};
use super::inputs::Reading;
use super::platform::{PlatformFact, PlatformTracker};
use super::reach::{BackOnlineFact, OfflineFact, ReachError, ReachTracker};

/// Private key-only codec; the engine and event drafts stay unserializable.
#[path = "engine_checkpoint.rs"]
mod engine_checkpoint;

pub use engine_checkpoint::EngineCheckpointError;

/// A coded refusal: unit variants or the gap helper's typed numeric fields,
/// never a target name or free diagnostic. Not a wire type or serialized;
/// callers match on the variant.
#[derive(Debug, Clone)]
pub enum EngineError {
    /// The reading answered for another target than the engine's own,
    /// refused before anything was judged or changed.
    TargetMismatch,
    /// A component's occurrence counter could not advance: nothing was
    /// emitted and no state changed.
    CounterExhausted,
    /// The gap check refused, with the frozen helper's own structured error
    /// wrapped verbatim.
    Gap(GapError),
}

/// How the caller obtained this reading. Both modes diff the reading
/// through all domain trackers; only an actual check may record the gap
/// bookkeeping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationMode {
    /// A view provided for the UI: facts diff, the gap cursor never moves.
    ProvidedView,
    /// An actual check of the target at `reading.checked_at`, with the
    /// target's current effective own cadence (backoff included, the
    /// caller's number, judged and stored, never recomputed).
    ActualCheck { effective_cadence_ms: u64 },
}

/// One emitted event: the exact typed fact a component produced, wrapped
/// whole — never rebuilt, reclassified or serialized.
#[derive(Debug, Clone)]
pub enum EventDraft {
    /// An approval subject a reading newly introduced.
    Approval(ApprovalFound),
    /// An application degradation.
    Degraded(DegradedFact),
    /// An application recovery.
    Recovered(RecoveredFact),
    /// A platform fact: [`PlatformFact::Condition`] carries the `Platform`
    /// or `Pressure` kind its own field holds, [`PlatformFact::Update`] the
    /// update candidate.
    Platform(PlatformFact),
    /// The confirmed offline.
    Offline(OfflineFact),
    /// The confirmed return.
    BackOnline(BackOnlineFact),
    /// A newly observed failing backup episode.
    BackupFailed(BackupFailedFact),
    /// The known enabled-to-disabled flip.
    Warn(WarnFact),
    /// A strictly newer valid last-success stamp.
    Backup(CompletionFact),
    /// A new integrity-check failure occurrence.
    IntegrityFailed(IntegrityFailedFact),
    /// A closed longer-than-cadence span without a check.
    Gap(GapFact),
}

impl EventDraft {
    /// The frozen wire kind, delegated to the wrapped fact's own kind —
    /// never a tag constant that could hide the producing component's
    /// actual kind.
    pub fn kind(&self) -> InboxKind {
        match self {
            Self::Approval(fact) => fact.kind,
            Self::Degraded(fact) => fact.kind,
            Self::Recovered(fact) => fact.kind,
            Self::Platform(PlatformFact::Condition(fact)) => fact.kind,
            Self::Platform(PlatformFact::Update(fact)) => fact.kind,
            Self::Offline(fact) => fact.kind,
            Self::BackOnline(fact) => fact.kind,
            Self::BackupFailed(fact) => fact.kind,
            Self::Warn(fact) => fact.kind,
            Self::Backup(fact) => fact.kind,
            Self::IntegrityFailed(fact) => fact.kind,
            Self::Gap(fact) => fact.kind(),
        }
    }
}

/// One observation's events, owned, in the documented group order.
#[derive(Debug, Clone, Default)]
pub struct EngineBatch {
    /// The events the components actually emitted; empty when none did.
    pub drafts: Vec<EventDraft>,
}

/// The caller-owned per-target engine: the one target it serves, private
/// and exact as constructed, plus the eight pure components, each built for
/// that same target. Debug and Clone only — never serialized; a clone is a
/// full independent draft the caller can branch and discard.
#[derive(Debug, Clone)]
pub struct TargetEngine {
    target: String,
    approvals: ApprovalTracker,
    apps: AppTracker,
    platform: PlatformTracker,
    health: BackupHealthTracker,
    completion: BackupCompletionTracker,
    integrity: BackupIntegrityTracker,
    reach: ReachTracker,
    gap: GapCursor,
}

impl TargetEngine {
    /// An engine for exactly `target` at `effective_cadence_ms`: the gap
    /// cursor's own positive rule decides (a zero cadence is the structured
    /// [`GapError::InvalidCadence`] — there is no threshold to judge
    /// against), and every component is built for that same exact target.
    pub fn new(target: &str, effective_cadence_ms: u64) -> Result<Self, EngineError> {
        let gap = GapCursor::new(target, effective_cadence_ms).map_err(cursor_error)?;
        Ok(Self {
            target: target.to_string(),
            approvals: ApprovalTracker::new(target),
            apps: AppTracker::new(target),
            platform: PlatformTracker::new(target),
            health: BackupHealthTracker::new(target),
            completion: BackupCompletionTracker::new(target),
            integrity: BackupIntegrityTracker::new(target),
            reach: ReachTracker::new(target),
            gap,
        })
    }

    /// Captures a historical cause into the gap cursor's empty slot, first
    /// cause wins: `true` only when a `Some` cause filled an empty slot.
    /// Any further attempt is an exact no-op until an actual successful
    /// check consumes it; the cursor's whole rule is delegated — no
    /// present-day mode is queried and no held cause is rewritten here.
    pub fn capture_cause(&mut self, cause: Option<CapturedCause>) -> bool {
        self.gap.capture_cause(cause)
    }

    /// The one transaction: refuse a foreign target first, then run every
    /// component on a whole local clone of the engine, and commit that
    /// clone only after all of them — the optional gap check last —
    /// succeeded. An error anywhere answers `Err` with `self` untouched,
    /// so the facts the failed attempt held stay pending for a corrected
    /// retry; a successful one commits once and returns the batch.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
        mode: ObservationMode,
    ) -> Result<EngineBatch, EngineError> {
        if reading.target != self.target {
            return Err(EngineError::TargetMismatch);
        }
        let mut draft = self.clone();
        let mut batch = EngineBatch::default();
        let approvals = draft
            .approvals
            .observe(reading, found_at)
            .map_err(|_| EngineError::TargetMismatch)?;
        batch
            .drafts
            .extend(approvals.found.into_iter().map(EventDraft::Approval));
        let apps = draft
            .apps
            .observe(reading, found_at)
            .map_err(|_| EngineError::TargetMismatch)?;
        batch
            .drafts
            .extend(apps.degraded.into_iter().map(EventDraft::Degraded));
        batch
            .drafts
            .extend(apps.recovered.into_iter().map(EventDraft::Recovered));
        let platform = draft
            .platform
            .observe(reading, found_at)
            .map_err(|_| EngineError::TargetMismatch)?;
        batch
            .drafts
            .extend(platform.facts.into_iter().map(EventDraft::Platform));
        let reach = draft
            .reach
            .observe(reading, found_at)
            .map_err(reach_error)?;
        batch.drafts.extend(reach.offline.map(EventDraft::Offline));
        batch
            .drafts
            .extend(reach.back_online.map(EventDraft::BackOnline));
        let health = draft
            .health
            .observe(reading, found_at)
            .map_err(health_error)?;
        batch
            .drafts
            .extend(health.backup_failed.map(EventDraft::BackupFailed));
        batch.drafts.extend(health.warn.map(EventDraft::Warn));
        let completion = draft
            .completion
            .observe(reading, found_at)
            .map_err(|_| EngineError::TargetMismatch)?;
        batch
            .drafts
            .extend(completion.completions.into_iter().map(EventDraft::Backup));
        let integrity = draft
            .integrity
            .observe(reading, found_at)
            .map_err(|_| EngineError::TargetMismatch)?;
        batch
            .drafts
            .extend(integrity.integrity_failed.map(EventDraft::IntegrityFailed));
        if let ObservationMode::ActualCheck {
            effective_cadence_ms,
        } = mode
        {
            let fact = draft
                .gap
                .record_check(
                    reading.target,
                    reading.checked_at,
                    effective_cadence_ms,
                    found_at,
                )
                .map_err(cursor_error)?;
            batch.drafts.extend(fact.map(EventDraft::Gap));
        }
        *self = draft;
        Ok(batch)
    }
}

/// Maps the reach tracker's coded refusal onto the engine's, exhaustively.
fn reach_error(error: ReachError) -> EngineError {
    match error {
        ReachError::TargetMismatch { .. } => EngineError::TargetMismatch,
        ReachError::CounterExhausted => EngineError::CounterExhausted,
    }
}

/// Maps the backup-health tracker's coded refusal likewise, exhaustively.
fn health_error(error: HealthError) -> EngineError {
    match error {
        HealthError::TargetMismatch { .. } => EngineError::TargetMismatch,
        HealthError::CounterExhausted => EngineError::CounterExhausted,
    }
}

/// Maps the gap cursor's refusal: its own target guard sits behind the
/// engine's and cannot fire, but it maps to the same coded unit.
fn cursor_error(error: GapCursorError) -> EngineError {
    match error {
        GapCursorError::TargetMismatch => EngineError::TargetMismatch,
        GapCursorError::Gap(error) => EngineError::Gap(error),
    }
}
