// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's backup integrity diff slice (WI-723, WI-716's remaining backup
//! kind): a small, caller-owned per-store-target [`BackupIntegrityTracker`] that
//! turns each borrowed [`Reading`][inputs::Reading]'s `backups` view into this
//! slice's one inbox fact — [`InboxKind::IntegrityFailed`] — and nothing else. The
//! failure and warning kinds belong to WI-719's slice and are never minted here,
//! and no initial-integrity event duplicates the already-emitted backup failure.
//!
//! Core's truth table decides, never prose. The predicate is Core's own: an enabled
//! view is an integrity failure exactly when [`BackupHealth::Failing`] carries
//! `check_verdict: true` (the flag `status.rs` already computes) with a non-empty
//! raw `since` as the occurrence mark — the condition's last-transition time. A
//! `check_verdict: false` is known not-check-failing whatever its reason says, and
//! reason words are never parsed, ranked or stored.
//!
//! Occurrence key (B91): the raw mark, compared as an exact string, with no age
//! gate and no guessed clock. A keyed bad on a tracker without knowledge becomes
//! the silent BASELINE — its mark is saved, no event: the failure it reports is
//! already present, not news. A later keyed bad with a different raw mark is one
//! new occurrence; the same raw mark is the same occurrence, even across
//! known-false stretches, which retain the last bad mark rather than minting a new
//! condition event from the same raw transition.
//!
//! Unknown shapes — a missing view, an enabled `None`/`NotKnown`/`NotReported`
//! health, and a keyed-class bad whose `since` is absent or empty — mutate nothing
//! at all: no fact, no baseline invention, no mark clear. A known-false shape (a
//! disabled view — the enabled flag is authoritative, any verdict under it ignored
//! — a `Working` view, or a `check_verdict: false`) sets the baseline and retains
//! the mark. Unknown before the first keyed bad does not invent a baseline, so the
//! first keyed bad after it is still the silent one.
//!
//! State is only the target, the `baseline_known` flag and the last known bad
//! mark — never a raw reason, report, error or clock, and nothing persisted. The
//! only refusal is a foreign target, checked before anything mutates, so it leaves
//! the full state exactly as it was; every other accepted read classifies first
//! and mutates only on a known verdict. Every fact carries the caller's exact
//! `found_at` (`0`/`u64::MAX` included, never `checked_at`, never the mark) and
//! Core's verbatim raw mark and reason — a short-lived NON-SERIALIZED draft for
//! WI-698's redactor, deliberately given no serialization derive, never an English
//! sentence. No credential-freedom is claimed for it. Unwired like its siblings;
//! the approved `#[path]` harness compiles it.

use apprafter_core::status::{BackupHealth, BackupsView};
use apprafter_desktop_ipc::InboxKind;

use super::inputs::Reading;

/// WI-761's checkpoint seam: a private child codec beside this tracker that
/// exports and restores exactly the baseline flag and the last known bad
/// mark as a versioned, key-only capsule; the public error rides out
/// through [`BackupIntegrityCheckpointError`].
#[path = "backup_integrity_checkpoint.rs"]
mod backup_integrity_checkpoint;

pub use backup_integrity_checkpoint::BackupIntegrityCheckpointError;

/// One known integrity-check failure fact, fully owned: the actual target, the
/// frozen [`InboxKind::IntegrityFailed`], the raw condition mark (Core's `since`
/// string, verbatim), Core's verbatim raw `reason` — a short-lived draft for
/// WI-698's redactor, deliberately not serializable — and the caller's exact
/// `found_at`. Never an English sentence, title or body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrityFailedFact {
    pub target: String,
    pub kind: InboxKind,
    pub last_transition: String,
    pub reason: String,
    pub found_at: u64,
}

/// One reading's integrity fact: empty when the reading confirms nothing new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrityBatch {
    pub target: String,
    pub integrity_failed: Option<IntegrityFailedFact>,
}

/// A refused observation, leaving the tracker state untouched: the reading
/// answered for another target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMismatch {
    pub expected: String,
    pub actual: String,
}

/// What one classified view asks of the tracker; a private intermediate, never
/// state.
#[derive(Debug, Clone, Copy)]
enum Verdict<'a> {
    /// The read answers nothing usable: no mutation, no fact.
    Unknown,
    /// Known not-check-failing: the baseline is set, the mark retained.
    KnownFalse,
    /// A keyed integrity failure: this raw mark and reason, verbatim.
    KeyedBad { mark: &'a str, reason: &'a str },
}

/// The classified view, by Core's own predicate alone: the enabled flag first (a
/// disabled view is known-false, any verdict under it ignored as contrived), then
/// the health variant, then — for a failing verdict — Core's own `check_verdict`
/// flag and the raw mark's usability. Never a prose read.
fn classify(view: &BackupsView) -> Verdict<'_> {
    if !view.enabled {
        return Verdict::KnownFalse;
    }
    match &view.health {
        None | Some(BackupHealth::NotKnown { .. } | BackupHealth::NotReported { .. }) => {
            Verdict::Unknown
        }
        Some(BackupHealth::Working { .. }) => Verdict::KnownFalse,
        Some(BackupHealth::Failing {
            reason,
            since,
            check_verdict,
        }) => {
            if !*check_verdict {
                Verdict::KnownFalse
            } else {
                match since.as_deref() {
                    None | Some("") => Verdict::Unknown,
                    Some(mark) => Verdict::KeyedBad { mark, reason },
                }
            }
        }
    }
}

/// The caller-owned backup integrity diff for one store and target: build one
/// instance per pair and hand it every latest reading; two trackers share nothing.
/// The state is only the target, the baseline flag and the last known bad mark —
/// never a raw reason, report or error.
#[derive(Debug, Clone)]
pub struct BackupIntegrityTracker {
    target: String,
    baseline_known: bool,
    last_known_bad_mark: Option<String>,
}

impl BackupIntegrityTracker {
    /// A tracker for exactly this target; no inferred active target exists.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            baseline_known: false,
            last_known_bad_mark: None,
        }
    }

    /// One diff step: verify the reading answers for this target, then classify its
    /// backups view by Core's predicate. An unknown read mutates nothing at all; a
    /// known-false read sets the baseline and retains the mark; a keyed bad either
    /// becomes the silent baseline, repeats the saved mark silently, or — on a
    /// genuinely different raw mark — emits exactly one integrity-failed fact.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<IntegrityBatch, TargetMismatch> {
        if reading.target != self.target {
            return Err(TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let Some(view) = reading.backups else {
            // A missing view is UNKNOWN: no fact, no mutation, no baseline.
            return Ok(self.batch(None));
        };
        match classify(view) {
            Verdict::Unknown => Ok(self.batch(None)),
            Verdict::KnownFalse => {
                self.baseline_known = true;
                Ok(self.batch(None))
            }
            Verdict::KeyedBad { mark, reason } => {
                if !self.baseline_known {
                    // The first keyed bad is the silent baseline, not an event.
                    self.baseline_known = true;
                    self.last_known_bad_mark = Some(mark.to_string());
                    return Ok(self.batch(None));
                }
                if self.last_known_bad_mark.as_deref() != Some(mark) {
                    // A genuinely different raw mark: one new occurrence.
                    self.last_known_bad_mark = Some(mark.to_string());
                    return Ok(self.batch(Some(IntegrityFailedFact {
                        target: self.target.clone(),
                        kind: InboxKind::IntegrityFailed,
                        last_transition: mark.to_string(),
                        reason: reason.to_string(),
                        found_at,
                    })));
                }
                // The same raw mark, however the words around it moved: the same
                // occurrence, already reported or held, never a duplicate.
                Ok(self.batch(None))
            }
        }
    }

    /// The batch this tracker answers with, naming only its own target.
    fn batch(&self, integrity_failed: Option<IntegrityFailedFact>) -> IntegrityBatch {
        IntegrityBatch {
            target: self.target.clone(),
            integrity_failed,
        }
    }
}
