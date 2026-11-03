// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's backup health diff slice (WI-719, two of WI-716's four backup
//! kinds): a small, caller-owned per-store-target [`BackupHealthTracker`] that
//! turns each borrowed [`Reading`][inputs::Reading]'s `backups` view into this
//! slice's two inbox facts — [`InboxKind::BackupFailed`] and [`InboxKind::Warn`] —
//! and nothing else. The completion and integrity kinds belong to future slices.
//!
//! Core's truth table decides, never prose: [`BackupsView`][apprafter_core::status::BackupsView] and
//! [`BackupHealth`] variants are matched exhaustively, never re-parsed or
//! re-derived, and the report summary is left alone. A missing view is UNKNOWN,
//! not disabled: it changes nothing, emits nothing and is never turned into a
//! warning or a health claim (B30). A known disabled view is known not failing
//! with the history counter preserved; Core's contract keeps `health: None` there,
//! so a contrived `Some` verdict under a disabled flag is ignored as malformed
//! input — the enabled flag is authoritative. Enabled knowledge updates on every
//! `Some` view, even when the health is unknown; failure knowledge stays
//! independent of it, and unknown health (`NotKnown`/`NotReported`/a malformed
//! `None`) retains it — never a false healthy, never a guessed hidden fail or
//! success between reads.
//!
//! First-known rules: the first known [`BackupHealth::Failing`] emits one
//! [`BackupFailedFact`], marked `initial` exactly when no failure knowledge
//! existed before (B38); a repeat stays inside the known failing episode, and raw
//! reason/since/verdict changes alone are never a new entry. [`BackupHealth::Working`]
//! or a disabled view confirms known-not-failing, so the next failing view opens a
//! fresh episode. The warning follows only the enabled flag (B93): a KNOWN
//! `true` → `false` change emits one [`WarnFact`] per occurrence — the first known
//! disabled view warns nothing. The occurrence counter (B91) is one per-target
//! backup-health bookkeeping mark, advanced by [`u64::checked_add`] on EACH emitted
//! fact so repeated toggle occurrences stay distinguishable without a faked
//! timestamp; it counts emitted facts, not server failures. A would-be overflow is
//! a structured [`HealthError::CounterExhausted`] with no fact and the entire
//! state — both knowledge flags and the counter — exactly as it was, because every
//! change is computed on a local draft and committed once at the end.
//!
//! No clock, reader, lock, serde, store, cadence or OS call lives here; every fact
//! carries the caller's exact `found_at` (`0`/`u64::MAX` included, never
//! `checked_at`, never the raw `since` string). The failing fact's
//! reason/since/verdict are Core's verbatim raw context — a short-lived
//! NON-SERIALIZED draft for WI-698's redactor, never tracker state — and no
//! credential-freedom is claimed for it. WI-758 adds the tracker's private
//! checkpoint child beside this slice: it carries exactly the two knowledge
//! flags and the shared occurrence counter out as versioned, key-only bytes
//! and back, leaving every raw failing context and diagnostic payload out of
//! the bytes; the file itself stays the caller's. Unwired like its siblings;
//! the approved `#[path]` harness compiles it.

use apprafter_core::status::BackupHealth;
use apprafter_desktop_ipc::InboxKind;

use super::inputs::Reading;

/// WI-758's checkpoint seam: a private child codec beside this tracker that
/// exports and restores exactly the two knowledge flags and the shared
/// occurrence counter as versioned, key-only bytes; the public error rides
/// out through [`BackupHealthCheckpointError`].
#[path = "backup_health_checkpoint.rs"]
mod backup_health_checkpoint;

pub use backup_health_checkpoint::BackupHealthCheckpointError;

/// One known backup failure fact, fully owned: the actual target, the frozen
/// [`InboxKind::BackupFailed`], the occurrence counter as of this episode's first
/// observed failing view, the `initial` marker (true exactly when no failure
/// knowledge existed before it), Core's verbatim raw context (`reason`, `since`,
/// `check_verdict` — a short-lived draft, deliberately not serializable), and the
/// caller's exact `found_at`. Never an English sentence, title or body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFailedFact {
    pub target: String,
    pub kind: InboxKind,
    pub occurrences: u64,
    pub initial: bool,
    pub reason: String,
    pub since: Option<String>,
    pub check_verdict: bool,
    pub found_at: u64,
}

/// One known enabled → disabled warning fact, fully owned: the actual target, the
/// frozen [`InboxKind::Warn`], the occurrence counter as of this warning, and the
/// caller's exact `found_at`. No free payload: the health of a disabled backup is
/// not claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarnFact {
    pub target: String,
    pub kind: InboxKind,
    pub occurrences: u64,
    pub found_at: u64,
}

/// One reading's backup-health facts: at most one of each, both empty when the
/// reading confirms nothing new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthBatch {
    pub target: String,
    pub backup_failed: Option<BackupFailedFact>,
    pub warn: Option<WarnFact>,
}

/// A refused observation, leaving the tracker state untouched: the reading
/// answered for another target, or an emission would overflow the occurrence
/// counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthError {
    /// The reading answered for another target; no fact accompanies it.
    TargetMismatch { expected: String, actual: String },
    /// The occurrence counter could not advance: no fact emitted and no state
    /// change committed.
    CounterExhausted,
}

/// The caller-owned backup health diff for one store and target: build one
/// instance per pair and hand it every latest reading; two trackers share
/// nothing. The state is only the target, the two knowledge flags and the
/// counter — never a raw context, report or error.
#[derive(Debug, Clone)]
pub struct BackupHealthTracker {
    target: String,
    last_known_enabled: Option<bool>,
    last_known_failing: Option<bool>,
    occurrences: u64,
}

impl BackupHealthTracker {
    /// A tracker for exactly this target; no inferred active target exists.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            last_known_enabled: None,
            last_known_failing: None,
            occurrences: 0,
        }
    }

    /// Test-only seed that hands the occurrence counter a starting value so the
    /// overflow boundary is reachable without trillions of real emissions. It
    /// seeds only the counter on a fresh tracker — it is not a full state
    /// restore, and no runtime flag, environment read or persistence exists for it.
    #[cfg(test)]
    pub fn seed_occurrences(target: &str, occurrences: u64) -> Self {
        let mut tracker = Self::new(target);
        tracker.occurrences = occurrences;
        tracker
    }

    /// One diff step: verify the reading answers for this target, then classify
    /// its backups view against the two independent knowledge flags. Every change
    /// lands on a local draft and commits once at the end, so a refused read —
    /// mismatch or counter overflow — leaves nothing half-done.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<HealthBatch, HealthError> {
        if reading.target != self.target {
            return Err(HealthError::TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let Some(view) = reading.backups else {
            // A missing view is UNKNOWN, not disabled: no fact, no knowledge
            // change, no warning — and no baseline for a later one.
            return Ok(self.batch(None, None));
        };
        let mut next = self.clone();
        // Enabled knowledge follows every Some view; the warning is only a KNOWN
        // true -> false change (B93). The first known disabled view warns nothing.
        let enable_flip = next.last_known_enabled == Some(true) && !view.enabled;
        next.last_known_enabled = Some(view.enabled);
        let mut backup_failed = None;
        match view.enabled {
            // Known disabled: known not failing, history counter preserved. The
            // canonical Core contract keeps `health: None` here, so a contrived
            // Some verdict is ignored as malformed input — the enabled flag is
            // authoritative and never becomes a false failure or health claim.
            false => next.last_known_failing = Some(false),
            true => match &view.health {
                // A working backup confirms known-not-failing; no recovery kind
                // lives in this slice.
                Some(BackupHealth::Working { .. }) => next.last_known_failing = Some(false),
                // A known failing view either opens a new observed episode — one
                // fact, `initial` exactly when no failure knowledge existed (B38) —
                // or stays inside the known failing one: repeats and raw context
                // changes alone never duplicate the fact.
                Some(BackupHealth::Failing {
                    reason,
                    since,
                    check_verdict,
                }) => {
                    if next.last_known_failing != Some(true) {
                        let occurrences = next
                            .occurrences
                            .checked_add(1)
                            .ok_or(HealthError::CounterExhausted)?;
                        next.occurrences = occurrences;
                        backup_failed = Some(BackupFailedFact {
                            target: self.target.clone(),
                            kind: InboxKind::BackupFailed,
                            initial: next.last_known_failing.is_none(),
                            occurrences,
                            reason: reason.clone(),
                            since: since.clone(),
                            check_verdict: *check_verdict,
                            found_at,
                        });
                    }
                    next.last_known_failing = Some(true);
                }
                // Unknown health of an enabled backup retains the prior failure
                // knowledge — the facts it may hold are this slice's raw inputs,
                // never state.
                Some(BackupHealth::NotKnown { .. } | BackupHealth::NotReported { .. }) | None => {}
            },
        }
        let mut warn = None;
        if enable_flip {
            // The warning is its own observed occurrence on the same counter.
            let occurrences = next
                .occurrences
                .checked_add(1)
                .ok_or(HealthError::CounterExhausted)?;
            next.occurrences = occurrences;
            warn = Some(WarnFact {
                target: self.target.clone(),
                kind: InboxKind::Warn,
                occurrences,
                found_at,
            });
        }
        *self = next;
        Ok(self.batch(backup_failed, warn))
    }

    /// The batch this tracker answers with, naming only its own target.
    fn batch(
        &self,
        backup_failed: Option<BackupFailedFact>,
        warn: Option<WarnFact>,
    ) -> HealthBatch {
        HealthBatch {
            target: self.target.clone(),
            backup_failed,
            warn,
        }
    }
}
