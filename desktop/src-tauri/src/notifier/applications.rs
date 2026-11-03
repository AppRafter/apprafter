// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's application diff and held-reconcile (WI-714): one
//! caller-owned [`AppTracker`] per store and target observes [`Reading`]s
//! and returns the degraded and recovered facts each reading newly
//! introduces, keyed by the application's CR identity (B90) and raw opaque
//! occurrence marks (B91: `held.since`, ledger `firstSeen`). Rules kept
//! whole: unknown (`NotRead`/`NotChecked`) never reads as empty and keeps
//! every last-known row (B30); every provided reading diffs regardless of
//! freshness, and repeats and word-only changes (join, labels, naming
//! failure, cause words, count, `lastSeen`, order) emit nothing (B87); the
//! first comparable read is the baseline, however bad (B38); a hold
//! dominates ledger-only changes, and a ledger mark observed while held is
//! absorbed by that held read — clearing the hold later recovers alone,
//! with no duplicate degradation of the absorbed mark. Recovery is honest
//! and read-time only: `Reached` comparable reads only, `HeldCleared`
//! carries the remaining ledger as `remaining_problem` instead of a
//! full-health claim, `NoLongerReported` asserts nothing but the removal,
//! `HorizonElapsed` needs the prior ledger `lastSeen` strictly past Core's
//! 24 h horizon at THIS reading's own `checked_at` through Core's own time
//! helper; every recovery names the PRIOR channel (`source`: Held/Ledger)
//! its retired occurrence mark came from, since equal held and ledger
//! stamps are legitimate and the raw mark alone cannot carry the origin.
//! A held row never ages out, an undateable stamp or clock never guesses,
//! and no unknown or partial read ever recovers or removes anything —
//! partial reads still process positive facts, deferring removals by
//! retaining missing rows/channels and merging present marks. Unkeyable
//! rows (empty identity, empty mark on a present channel, no channel, a
//! duplicated identity) leave the whole reading explicitly uncomparable:
//! nothing emitted, nothing committed. Facts are typed owned input drafts,
//! deliberately NOT serializable: cause words and join/naming state ride as
//! words only for the later redactor/inbox consumer (WI-698) — never
//! serialized, persisted, logged or stored as state, no title/body/OS
//! notification built. The event time is exactly the caller's `found_at`
//! (`0`/`u64::MAX` included), never the sample stamp, never a clock; no
//! reader, store, scheduler, lock, wire, dependency or persistence change
//! exists here, and the core's verdict and counts are forwarded untouched.

use std::collections::BTreeMap;

use apprafter_core::rollup::{AppRegistration, AppRollup, ProblemApp, PROBLEM_HORIZON_SECS};
use apprafter_desktop_ipc::InboxKind;

use super::inputs::{ReachKind, Reading, SectionFact};
use super::time::age_secs_at;

/// Private key-only codec; the tracker and facts stay unserializable.
#[path = "application_checkpoint.rs"]
mod application_checkpoint;

pub use application_checkpoint::AppCheckpointError;

/// Which channel an occurrence mark came from: the raw mark's actual
/// source, never a classification of the problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceSource {
    /// The held reconcile's raw `lastTransitionTime`.
    Held,
    /// The ledger entry's raw `firstSeen`.
    Ledger,
}

/// Why a row recovered: honest removal reasons only, never a health
/// assertion, never a cause the source never gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryReason {
    /// Still reported, but the operator's hold is gone.
    HeldCleared,
    /// The source no longer lists the row; nothing else is claimed.
    NoLongerReported,
    /// Gone, and its last ledger sighting is strictly past Core's 24 h
    /// horizon at this reading's own `checked_at`.
    HorizonElapsed,
}

/// Why a reading could not be compared at all: reason classes, never
/// diagnostics, counts or stand-in zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UncomparableReason {
    /// The apps section was asked for and refused.
    NotRead,
    /// The apps section was never asked.
    NotChecked,
    /// A row lacked a nonempty namespace or name.
    MissingIdentity,
    /// A present channel had no nonempty mark, or a row had no channel.
    MissingOccurrence,
    /// Two rows carried the same complete CR identity.
    AmbiguousIdentity,
}

/// How a reading compared: a comparable reading may emit facts and commit;
/// an uncomparable one never touches the tracker's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Comparable {
        /// Whether no prior comparable read had happened (the baseline).
        first_comparable: bool,
        /// Whether the reading reached the cluster: only a reached,
        /// comparable read runs removal/recovery comparisons.
        reached: bool,
    },
    Uncomparable {
        /// Why the reading could not be compared.
        reason: UncomparableReason,
    },
}

/// One degradation fact, fully owned: the actual target, the row's CR
/// identity, the occurrence that fired (source plus raw mark verbatim),
/// the current cause's words and join as context, the caller's exact
/// `found_at` (`0`/`u64::MAX` included), and the actual frozen
/// [`InboxKind::Degraded`] — not a shadow kind. Word fields are raw
/// short-lived input for a later redactor consumer, never serialized,
/// persisted, logged or stored as state here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedFact {
    pub target: String,
    pub namespace: String,
    pub name: String,
    /// Which channel fired the fact.
    pub source: OccurrenceSource,
    /// The raw occurrence mark, exactly as the cluster wrote it.
    pub occurrence: String,
    /// The current core cause's words, drafts only.
    pub reason: String,
    pub message: String,
    /// The current join/naming state, words only; changes emit nothing.
    pub registration: Option<AppRegistration>,
    pub naming_failed: bool,
    pub found_at: u64,
    /// The frozen wire kind of every degraded fact.
    pub kind: InboxKind,
}

/// One recovery fact, fully owned: the removal this reached, comparable
/// reading established, the prior occurrence mark it retires — together
/// with the PRIOR channel (`source`) that mark came from, since equal held
/// and ledger stamps are legitimate and only the channel preserves the
/// origin — the honest reason, and `remaining_problem` keeping a
/// still-present ledger from reading as full health. Carries
/// [`InboxKind::Recovered`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredFact {
    pub target: String,
    pub namespace: String,
    pub name: String,
    /// Which PRIOR channel the retired occurrence mark came from.
    pub source: OccurrenceSource,
    pub occurrence: String,
    pub reason: RecoveryReason,
    pub remaining_problem: bool,
    pub found_at: u64,
    pub kind: InboxKind,
}

/// One reading's outcome. Recoveries come first, in the retained rows' key
/// order; degradations follow, in the current rows' key order — a caller
/// appending recovered before degraded gets recovery before degradation
/// per row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppBatch {
    pub target: String,
    pub degraded: Vec<DegradedFact>,
    pub recovered: Vec<RecoveredFact>,
    pub comparison: Comparison,
}

/// A refused observation: the reading answered for another target; no
/// event and no state change accompanies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMismatch {
    pub expected: String,
    pub actual: String,
}

/// One row's stable identity (B90): the application's own namespace and
/// name — never the join, the words or an age.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AppKey {
    namespace: String,
    name: String,
}

/// One row's last-known occurrence channels: raw marks only, never parsed,
/// normalized or aged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RowMarks {
    held_since: Option<String>,
    ledger_first_seen: Option<String>,
    ledger_last_seen: Option<String>,
}

/// The caller-owned application diff for one store and target: build one
/// instance per pair and hand it every latest enabled-target reading; two
/// trackers share nothing.
#[derive(Debug, Clone)]
pub struct AppTracker {
    /// This tracker's one target, exactly as the caller stated it.
    target: String,
    /// The last-known comparable row map. `None` is only never-comparable:
    /// unknown and unkeyable readings never clear it, and a known-empty
    /// read stores an empty map, not `None`.
    state: Option<BTreeMap<AppKey, RowMarks>>,
}

/// One row validated into its stable key and state marks, or the reason
/// the whole reading is uncomparable: a present channel must carry a
/// nonempty mark and a row must carry a channel.
fn keyed_marks(row: &ProblemApp) -> Result<(AppKey, RowMarks), UncomparableReason> {
    // The nonempty raw mark of one channel, or the uncomparable reason.
    let mark =
        |channel: Option<&str>| nonempty(channel).ok_or(UncomparableReason::MissingOccurrence);
    let key = AppKey {
        namespace: nonempty(row.namespace.as_deref()).ok_or(UncomparableReason::MissingIdentity)?,
        name: nonempty(row.name.as_deref()).ok_or(UncomparableReason::MissingIdentity)?,
    };
    let held_since = row
        .held
        .as_ref()
        .map(|held| mark(held.since.as_deref()))
        .transpose()?;
    let ledger = row
        .newest
        .as_ref()
        .map(|ledger| {
            Ok((
                mark(ledger.first_seen.as_deref())?,
                mark(Some(ledger.last_seen.as_str()))?,
            ))
        })
        .transpose()?;
    if held_since.is_none() && ledger.is_none() {
        return Err(UncomparableReason::MissingOccurrence);
    }
    Ok((
        key,
        RowMarks {
            held_since,
            ledger_first_seen: ledger.as_ref().map(|(first, _)| first.clone()),
            ledger_last_seen: ledger.as_ref().map(|(_, last)| last.clone()),
        },
    ))
}

impl AppTracker {
    /// A tracker for exactly this target; no inferred active target and no
    /// default store exist.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            state: None,
        }
    }

    /// The one diff step (B87): validate the reading answers for this
    /// target, then compare its apps section; a refused target, an unknown
    /// section or unkeyable rows return without any state change.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<AppBatch, TargetMismatch> {
        if reading.target != self.target {
            return Err(TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let batch = match &reading.apps {
            SectionFact::NotRead => self.uncomparable(UncomparableReason::NotRead),
            SectionFact::NotChecked => self.uncomparable(UncomparableReason::NotChecked),
            SectionFact::Read(rollup) => {
                self.diff(rollup, reading.reach, reading.checked_at, found_at)
            }
        };
        Ok(batch)
    }

    /// An uncomparable reading: no facts, and the state kept exactly as it
    /// was — never reset, never emptied.
    fn uncomparable(&self, reason: UncomparableReason) -> AppBatch {
        AppBatch {
            target: self.target.clone(),
            degraded: Vec::new(),
            recovered: Vec::new(),
            comparison: Comparison::Uncomparable { reason },
        }
    }

    /// One known apps section: validate the whole current problem map
    /// before anything changes, then emit against the last-known state,
    /// then commit. A `Reached` read replaces the state with the current
    /// keys; any other comparable read retains the rows and channels the
    /// current section lacks and merges the marks it carries.
    fn diff(
        &mut self,
        rollup: &AppRollup,
        reach: ReachKind,
        checked_at: u64,
        found_at: u64,
    ) -> AppBatch {
        let mut current: BTreeMap<AppKey, (RowMarks, &ProblemApp)> = BTreeMap::new();
        for row in &rollup.problems {
            let (key, marks) = match keyed_marks(row) {
                Ok(pair) => pair,
                Err(reason) => return self.uncomparable(reason),
            };
            if current.contains_key(&key) {
                return self.uncomparable(UncomparableReason::AmbiguousIdentity);
            }
            current.insert(key, (marks, row));
        }
        let first_comparable = self.state.is_none();
        let prior = self.state.clone().unwrap_or_default();
        let reached = reach == ReachKind::Reached;
        let mut batch = AppBatch {
            target: self.target.clone(),
            degraded: Vec::new(),
            recovered: Vec::new(),
            comparison: Comparison::Comparable {
                first_comparable,
                reached,
            },
        };
        // Recoveries first, in the retained rows' own key order — and only
        // when this reading was Reached: nothing ever recovers on an
        // unknown or partial read. `source` names the PRIOR channel the
        // retired mark came from, so an equal held/ledger stamp keeps its
        // origin.
        if reached && !first_comparable {
            for (key, old) in &prior {
                let recovery = match current.get(key).map(|(marks, _)| marks) {
                    // Still listed; the operator's hold is gone.
                    Some(cur) if old.held_since.is_some() && cur.held_since.is_none() => Some((
                        RecoveryReason::HeldCleared,
                        OccurrenceSource::Held,
                        old.held_since.clone().unwrap_or_default(),
                        cur.ledger_first_seen.is_some(),
                    )),
                    // Gone entirely: a held row never ages out and an
                    // undateable stamp or clock is never an age guess.
                    None => {
                        let horizon_passed = matches!(
                            match (old.held_since.as_deref(), old.ledger_last_seen.as_deref()) {
                                (None, Some(last_seen)) => age_secs_at(last_seen, checked_at),
                                _ => None,
                            },
                            Some(age) if age > PROBLEM_HORIZON_SECS
                        );
                        let source = if old.held_since.is_some() {
                            OccurrenceSource::Held
                        } else {
                            OccurrenceSource::Ledger
                        };
                        Some((
                            if horizon_passed {
                                RecoveryReason::HorizonElapsed
                            } else {
                                RecoveryReason::NoLongerReported
                            },
                            source,
                            old.held_since
                                .clone()
                                .or_else(|| old.ledger_first_seen.clone())
                                .unwrap_or_default(),
                            false,
                        ))
                    }
                    _ => None,
                };
                if let Some((reason, source, occurrence, remaining_problem)) = recovery {
                    batch.recovered.push(RecoveredFact {
                        target: self.target.clone(),
                        namespace: key.namespace.clone(),
                        name: key.name.clone(),
                        source,
                        occurrence,
                        reason,
                        remaining_problem,
                        found_at,
                        kind: InboxKind::Recovered,
                    });
                }
            }
        }
        // Degradations next, in the current rows' own key order; the first
        // comparable read is the baseline and emits nothing (B38). A ledger
        // mark that changes on the SAME read a hold clears is new on THIS
        // reading and degrades; a ledger mark already observed on an
        // earlier held read was absorbed into the state there (held
        // dominates), so the later clearance must not re-degrade it.
        if !first_comparable {
            for (key, (marks, row)) in &current {
                let old_hold = prior.get(key).and_then(|old| old.held_since.as_deref());
                let old_first = prior
                    .get(key)
                    .and_then(|old| old.ledger_first_seen.as_deref());
                let cause = if let Some(held) = row.held.as_ref() {
                    // A new or changed hold outranks any ledger channel.
                    (old_hold != marks.held_since.as_deref()).then(|| {
                        (
                            OccurrenceSource::Held,
                            held.since.as_deref().unwrap_or_default(),
                            held.reason.as_str(),
                            held.message.as_str(),
                        )
                    })
                } else if let Some(ledger) = row.newest.as_ref() {
                    // Not held: a new or changed ledger firstSeen fires.
                    (old_first != marks.ledger_first_seen.as_deref()).then(|| {
                        (
                            OccurrenceSource::Ledger,
                            ledger.first_seen.as_deref().unwrap_or_default(),
                            ledger.reason.as_str(),
                            ledger.message.as_str(),
                        )
                    })
                } else {
                    None // unreachable: every validated row carries a channel
                };
                if let Some((source, occurrence, reason, message)) = cause {
                    batch.degraded.push(DegradedFact {
                        target: self.target.clone(),
                        namespace: key.namespace.clone(),
                        name: key.name.clone(),
                        source,
                        occurrence: occurrence.to_string(),
                        reason: reason.to_string(),
                        message: message.to_string(),
                        registration: row.registration.clone(),
                        naming_failed: rollup.naming_failed,
                        found_at,
                        kind: InboxKind::Degraded,
                    });
                }
            }
        }
        // Commit only after the whole map validated and emitted: a Reached
        // read replaces the state with the current keys; any other read
        // retains the rows and channels the current section lacks (removals
        // defer to the next Reached read) and merges the marks it carries,
        // so repeated positive facts never duplicate.
        let mut committed = if reached { BTreeMap::new() } else { prior };
        for (key, (marks, _)) in current {
            if reached {
                committed.insert(key, marks);
            } else {
                let stored = committed.entry(key).or_default();
                if marks.held_since.is_some() {
                    stored.held_since = marks.held_since;
                }
                if marks.ledger_first_seen.is_some() {
                    stored.ledger_first_seen = marks.ledger_first_seen;
                }
                if marks.ledger_last_seen.is_some() {
                    stored.ledger_last_seen = marks.ledger_last_seen;
                }
            }
        }
        self.state = Some(committed);
        batch
    }
}

/// The string when it is nonempty: an empty mark is no occurrence, an
/// empty identity component is no identity.
fn nonempty(value: Option<&str>) -> Option<String> {
    value.filter(|text| !text.is_empty()).map(str::to_string)
}
