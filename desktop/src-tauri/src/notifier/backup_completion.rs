// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's backup completion diff (WI-721): one caller-owned
//! [`BackupCompletionTracker`] per store and target observes [`Reading`]s and
//! emits one backup-completed fact each time the core's own runner last-success
//! stamp strictly advances as a full RFC 3339 instant.
//!
//! The only success source is the existing immutable Core verdict
//! `status::BackupHealth::Working { last_success: Option<String> }`; `Failing`
//! carries no last-success and none is invented here. Everything else is
//! unknown for the success cursor and never clears it (B30): a missing
//! section, a disabled view, a `health` of `None`, `Failing`, `NotKnown`,
//! `NotReported`, a `Working` stamp that is `None`, empty or undateable.
//! Disabled never completes even with a contrived `Working` stamp, and
//! disabled is never read as healthy. The first VALID success observation is
//! the explicit per-channel baseline: it stores the cursor and emits nothing —
//! a missing first stamp is never guessed to be an absence of backups (B38).
//! After the baseline, only a stamp strictly newer as an instant than the
//! highest known valid success emits one fact and becomes the new highest
//! (B36: the subject is the runner's `lastSuccess`; B91: each occurrence is
//! its own raw mark, never an age or count); equal instants — even spelled
//! with a different offset — and older stamps emit nothing and never rewrite
//! the cursor, so a gap of unknown readings diffs from the retained highest
//! (B87: every provided reading diffs, with no freshness, reach or TTL gate).
//! Comparison goes through the existing `time::compare_stamps`, so offsets
//! that name the same moment compare equal and fractions inside one second
//! stay distinct — the output stamp is never normalized.
//!
//! The fact is a typed owned draft: the actual frozen [`InboxKind::Backup`],
//! the target, the raw Core stamp verbatim and the caller's exact `found_at`
//! (`0`/`u64::MAX` included) — never a clock sample, never `checked_at`.
//! Deliberately NOT serializable: no title/body/word policy, no log, no
//! persistence, no raw-report clone. No OS, thread, store, network or product
//! CLI exists here; readings are borrowed and immutable, trackers share no
//! state, and a refused target changes nothing at all. Completion keys on the
//! raw last-success mark alone; the owned restart codec is WI-711's, not this
//! leaf's.

use std::cmp::Ordering;

use apprafter_core::status::BackupHealth;
use apprafter_desktop_ipc::InboxKind;

use super::inputs::Reading;
use super::time::compare_stamps;

/// WI-760's checkpoint seam: a private child codec beside this tracker that
/// exports and restores exactly the target and the raw highest success
/// instant as versioned, key-only bytes; the public error rides out through
/// [`BackupCompletionCheckpointError`].
#[path = "backup_completion_checkpoint.rs"]
mod backup_completion_checkpoint;

pub use backup_completion_checkpoint::BackupCompletionCheckpointError;

/// One backup-completed fact, fully owned: the actual target, the runner's raw
/// last-success stamp exactly as the core wrote it (the occurrence mark, never
/// normalized or re-spelled), the caller's exact `found_at`, and the frozen
/// wire kind of every completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionFact {
    pub target: String,
    /// The raw valid stamp that advanced, verbatim from the core's verdict.
    pub last_success: String,
    pub found_at: u64,
    /// The frozen wire kind of every completion fact.
    pub kind: InboxKind,
}

/// One reading's outcome: zero or one completion, for this tracker's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionBatch {
    pub target: String,
    pub completions: Vec<CompletionFact>,
}

/// A refused observation: the reading answered for another target; no event
/// and no state change accompanies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMismatch {
    pub expected: String,
    pub actual: String,
}

/// The caller-owned completion diff for one store and target: build one
/// instance per pair and hand it every latest reading of that target; two
/// trackers share nothing. State is the target plus the last known valid
/// highest success stamp only — no reports, reasons, health classes or ages
/// are kept.
#[derive(Debug, Clone)]
pub struct BackupCompletionTracker {
    /// This tracker's one target, exactly as the caller stated it.
    target: String,
    /// The highest known VALID success instant, kept in its raw spelling.
    /// `None` is only never-baselined: unknown readings never clear it.
    highest: Option<String>,
}

/// The reading's success stamp for the cursor, or `None` when the reading is
/// unknown for it: the enabled gate reads first, then the verdict must be the
/// core's `Working`, then the stamp must be nonempty and dateable — proven by
/// comparing the stamp with itself through [`compare_stamps`] (an unparseable
/// stamp has no order, so no custom parse grows here).
fn success_stamp<'a>(reading: &'a Reading<'a>) -> Option<&'a str> {
    let view = reading.backups?;
    if !view.enabled {
        return None;
    }
    let stamp = match view.health.as_ref()? {
        BackupHealth::Working { last_success } => last_success.as_deref()?,
        _ => return None,
    };
    if stamp.is_empty() {
        return None;
    }
    match compare_stamps(stamp, stamp) {
        Some(Ordering::Equal) => Some(stamp),
        _ => None,
    }
}

impl BackupCompletionTracker {
    /// A tracker for exactly this target; no inferred active target and no
    /// default store exist.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            highest: None,
        }
    }

    /// The one diff step: refuse another target before any mutation, then read
    /// the success cursor — unknown readings return with the state untouched —
    /// then either plant the first-valid baseline silently or emit the one
    /// fact a strict instant advance introduces.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<CompletionBatch, TargetMismatch> {
        if reading.target != self.target {
            return Err(TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let mut batch = CompletionBatch {
            target: self.target.clone(),
            completions: Vec::new(),
        };
        let Some(stamp) = success_stamp(reading) else {
            return Ok(batch); // unknown: the cursor is retained, never cleared
        };
        let advanced = match self.highest.as_deref() {
            // First valid success: the explicit baseline, however many
            // unknown readings came before it. It emits nothing.
            None => {
                self.highest = Some(stamp.to_string());
                None
            }
            // Only a full-instant Greater advances; Equal (any offset
            // spelling) and Less emit nothing and rewrite nothing.
            Some(highest) => match compare_stamps(stamp, highest) {
                Some(Ordering::Greater) => Some(stamp),
                _ => None,
            },
        };
        if let Some(stamp) = advanced {
            self.highest = Some(stamp.to_string());
            batch.completions.push(CompletionFact {
                target: self.target.clone(),
                last_success: stamp.to_string(),
                found_at,
                kind: InboxKind::Backup,
            });
        }
        Ok(batch)
    }
}
