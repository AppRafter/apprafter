// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's platform diff slice (WI-715, child of WI-709): a small,
//! caller-owned per-store-target tracker that turns each borrowed
//! [`Reading`][inputs::Reading] into this slice's inbox facts — platform
//! conditions, node disk pressure and Core's already-computed update
//! candidate — and nothing else.
//!
//! Core's truth table decides, never UI strings: three frozen [`InboxKind`]s
//! only (`Platform`, `Pressure`, `Update`; backup kinds are WI-716's), no
//! health/count/currentness recomputed, no type catalog duplicated. The
//! provided [`ConditionPolarity`] decides attention — `Positive` bad when not
//! `True`, `Negative` only when `True`, `ReportedElsewhere` said elsewhere,
//! unclassified always shown; `not_current` rides as a fact, never a new
//! warning rule; `NodeDiskPressure=True` alone is `Pressure`, otherwise
//! healthy. Unknown classes stay honest: `NotRead`/`NotChecked` commit nothing
//! and retain state; `Read(None)` is a *known* absent stack, committing the
//! known-empty conditions and known `None` candidate without recovery events.
//!
//! Identities: type + raw `lastTransitionTime` (opaque, never parsed); the
//! update identity is the candidate string — reasons, messages, `not_current`,
//! order and freshness are not identities. First comparable facts baseline
//! silently, even when bad; repeats emit nothing; attention-to-healthy and
//! removals are state-only (no recovery kind here); `Some`→`None` emits
//! nothing. An invalid map — empty type key, unmarked attention row, or a
//! duplicated condition type — is an explicit private uncomparable/ambiguous:
//! no condition facts, state retained, the independent candidate still diffs.
//!
//! No clock, reader, lock, filter, backoff or thread lives here; every fact is
//! stamped with the caller's exact `found_at` (`0`/`u64::MAX` included, never
//! a `checked_at` or condition timestamp). The state keeps only marks and the
//! candidate — no reason, message, status words or report. Facts are owned
//! typed payloads that serialize, log, persist and send nothing: a raw
//! condition message is a short-lived NON-SERIALIZED draft for WI-698's
//! redactor, and no credential-freedom is claimed. Unwired like its siblings;
//! the approved `#[path]` harnesses compile it.

use std::collections::BTreeMap;

use apprafter_core::platform::{ConditionPolarity, ConditionView};
use apprafter_desktop_ipc::InboxKind;

use super::inputs::{Reading, SectionFact};

/// Private key-only codec; the tracker and facts stay unserializable.
#[path = "platform_checkpoint.rs"]
mod platform_checkpoint;

pub use platform_checkpoint::PlatformCheckpointError;

/// One observation's facts: conditions by type, then the update; maybe empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// The facts, possibly empty.
    pub facts: Vec<PlatformFact>,
}

/// One platform fact: no `Serialize` exists — the raw message must never ride one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformFact {
    Condition(ConditionFact),
    Update(UpdateFact),
}

/// One current condition occurrence, its payload carried whole: the target,
/// the frozen `kind` (`Platform`, or `Pressure` for `NodeDiskPressure=True`),
/// the operator's stable `condition_type` and raw opaque `last_transition`,
/// the raw `status`, Core's provided `polarity` (`None` stays unclassified),
/// the verbatim `reason` and `message` — the message a NON-SERIALIZED draft
/// for WI-698's redactor — Core's `not_current` flag, and the caller's exact
/// `found_at` (`0` and `u64::MAX` included, never a derived instant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionFact {
    pub target: String,
    pub kind: InboxKind,
    pub condition_type: String,
    pub last_transition: String,
    pub status: String,
    pub polarity: Option<ConditionPolarity>,
    pub reason: String,
    pub message: String,
    pub not_current: bool,
    pub found_at: u64,
}

/// The update candidate changed: Core's already-computed answer, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFact {
    pub target: String,
    pub kind: InboxKind,
    pub candidate: String,
    pub found_at: u64,
}

/// A reading for another target than this tracker's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMismatch {
    pub expected: String,
    pub actual: String,
}

/// One row's diff state: the attention raw mark, or the healthy marker.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mark {
    Attention { last_transition: String },
    Healthy,
}

/// The last known candidate: unknown, a known absence, or verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KnownCandidate {
    Unknown,
    None,
    Candidate(String),
}

/// The marks the state keeps, plus the rows current facts are built from.
struct ComparableMap<'a> {
    marks: BTreeMap<String, Mark>,
    attention: BTreeMap<String, &'a ConditionView>,
}

/// Why a map is not comparable: an explicit private outcome, never a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MapError {
    Uncomparable,
    Ambiguous,
}

/// Core's provided polarity decides attention; `NodeDiskPressure` is special.
fn classify(condition: &ConditionView) -> Option<InboxKind> {
    if condition.type_ == "NodeDiskPressure" {
        return (condition.status == "True").then_some(InboxKind::Pressure);
    }
    let attention = match condition.polarity {
        Some(ConditionPolarity::Positive) => condition.status != "True",
        Some(ConditionPolarity::Negative) => condition.status == "True",
        Some(ConditionPolarity::ReportedElsewhere) => false,
        None => true,
    };
    attention.then_some(InboxKind::Platform)
}

/// Builds the comparable map, or refuses it explicitly: an empty key or an
/// unmarked attention row is [`MapError::Uncomparable`]; a duplicate is
/// [`MapError::Ambiguous`]. Healthy rows need no mark.
fn comparable_map(conditions: &[ConditionView]) -> Result<ComparableMap<'_>, MapError> {
    let mut map = ComparableMap {
        marks: BTreeMap::new(),
        attention: BTreeMap::new(),
    };
    for condition in conditions {
        if condition.type_.is_empty() {
            return Err(MapError::Uncomparable);
        }
        if map.marks.contains_key(&condition.type_) {
            return Err(MapError::Ambiguous);
        }
        if classify(condition).is_none() {
            map.marks.insert(condition.type_.clone(), Mark::Healthy);
            continue;
        }
        let mark = condition.last_transition.as_deref().unwrap_or_default();
        if mark.is_empty() {
            return Err(MapError::Uncomparable);
        }
        let occurrence = Mark::Attention {
            last_transition: mark.to_string(),
        };
        map.marks.insert(condition.type_.clone(), occurrence);
        map.attention.insert(condition.type_.clone(), condition);
    }
    Ok(map)
}

/// One store-target's platform diff state, owned by the caller: `target` the
/// one target it diffs, `conditions` the marks known so far (`None` until the
/// first comparable map), `candidate` the last known candidate, independent
/// of the condition states.
#[derive(Debug, Clone)]
pub struct PlatformTracker {
    target: String,
    conditions: Option<BTreeMap<String, Mark>>,
    candidate: KnownCandidate,
}

impl PlatformTracker {
    /// A tracker for exactly one target; the caller owns one per store target.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            conditions: None,
            candidate: KnownCandidate::Unknown,
        }
    }

    /// Diffs one reading; a foreign one is refused before any state changes.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<Batch, TargetMismatch> {
        if reading.target != self.target {
            return Err(TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let mut facts = Vec::new();
        match reading.platform {
            // The unknown classes diff nothing and retain both known states.
            SectionFact::NotRead | SectionFact::NotChecked => {}
            // A known absent stack commits the known-empty conditions and the
            // known `None` candidate, without removal or recovery facts.
            SectionFact::Read(None) => {
                self.conditions = Some(BTreeMap::new());
                self.candidate = KnownCandidate::None;
            }
            SectionFact::Read(Some(view)) => {
                // An invalid map leaves the condition state whole.
                if let Ok(map) = comparable_map(&view.conditions) {
                    facts.extend(self.diff_conditions(map, found_at));
                }
                // The candidate is independent of the condition map's fate.
                facts.extend(
                    self.diff_candidate(reading.summary.upgrade_available.as_deref(), found_at),
                );
            }
        }
        Ok(Batch { facts })
    }

    /// Emits this map's new occurrences against the last known marks, in
    /// deterministic type order, then commits the map. A first map, a healthy
    /// turn and a removal are state-only: no recovery kind exists here.
    fn diff_conditions(&mut self, map: ComparableMap<'_>, found_at: u64) -> Vec<PlatformFact> {
        let mut facts = Vec::new();
        if let Some(known) = &self.conditions {
            for (type_, mark) in &map.marks {
                let Mark::Attention { last_transition } = mark else {
                    continue;
                };
                let fresh = match known.get(type_) {
                    None | Some(Mark::Healthy) => true,
                    Some(Mark::Attention {
                        last_transition: previous,
                    }) => previous != last_transition,
                };
                if fresh {
                    let row = map.attention[type_];
                    facts.push(PlatformFact::Condition(ConditionFact {
                        target: self.target.clone(),
                        kind: attention_kind(type_),
                        condition_type: type_.clone(),
                        last_transition: last_transition.clone(),
                        status: row.status.clone(),
                        polarity: row.polarity,
                        reason: row.reason.clone(),
                        message: row.message.clone(),
                        not_current: row.not_current,
                        found_at,
                    }));
                }
            }
        }
        self.conditions = Some(map.marks);
        facts
    }

    /// Diffs Core's already-computed candidate against the last known one. A
    /// first comparable candidate baselines even when `Some`; `None` commits
    /// the known absence without an event; an empty candidate is a private
    /// uncomparable that retains the prior; a changed candidate is one fact.
    fn diff_candidate(&mut self, candidate: Option<&str>, found_at: u64) -> Vec<PlatformFact> {
        let Some(candidate) = candidate else {
            self.candidate = KnownCandidate::None;
            return Vec::new();
        };
        if candidate.is_empty() {
            return Vec::new();
        }
        let previous = std::mem::replace(
            &mut self.candidate,
            KnownCandidate::Candidate(candidate.to_string()),
        );
        let changed = match previous {
            KnownCandidate::Unknown => return Vec::new(),
            KnownCandidate::None => true,
            KnownCandidate::Candidate(previous) => previous != candidate,
        };
        if !changed {
            return Vec::new();
        }
        vec![PlatformFact::Update(UpdateFact {
            target: self.target.clone(),
            kind: InboxKind::Update,
            candidate: candidate.to_string(),
            found_at,
        })]
    }
}

/// The frozen kind of an attention row: only `NodeDiskPressure` is `Pressure`.
fn attention_kind(type_: &str) -> InboxKind {
    if type_ == "NodeDiskPressure" {
        InboxKind::Pressure
    } else {
        InboxKind::Platform
    }
}
