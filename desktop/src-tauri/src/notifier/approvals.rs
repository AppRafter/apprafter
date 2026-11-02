// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's first real approval diff (WI-707): one caller-owned
//! [`ApprovalTracker`] per store and target, observing [`Reading`]s and
//! returning the approval facts each reading newly introduces.
//!
//! The authority's own rules, kept whole:
//!
//! * Identity (B36/B91): one plan instance is `namespace/name` plus the raw,
//!   opaque `creationTimestamp` — nothing else. A classification is a fact to
//!   forward, never an identity field, so its changes emit nothing; ages are
//!   not keys and no timestamp is parsed, normalized or aged here.
//! * Known vs unknown (B30): a `NotRead`/`NotChecked` plans section is
//!   unknown — never empty. It emits nothing and keeps the last-known set
//!   exact, so known-to-unknown compares nothing and unknown-to-known
//!   compares against last known.
//! * Diff (B87): every provided reading is diffed, regardless of its source
//!   or freshness — a cached foreground reading diffs exactly like a fresh
//!   one, and a repeated snapshot emits no duplicates.
//! * First comparable read (B93): plans first seen on the very first
//!   comparable read are initial markers — inbox-only facts, never
//!   notification candidates. A known-empty baseline read makes later plans
//!   new.
//!
//! Conservative guard for unkeyable data: a plan without a nonempty
//! namespace, name and creation mark cannot form a B36 subject, and two plans
//! with the same complete identity are ambiguous — either way the whole
//! reading is explicitly uncomparable, nothing is emitted, and the last-known
//! set is preserved (never reset, never an invented count).
//!
//! Scope: this leaf emits approval facts only. Removal updates the state and
//! emits nothing (D.5 defines no approval-cleared kind); the tracker owns no
//! clock, store, reader, OS notification, wire type or persistence, does no
//! I/O, and stores nothing but its last-known subject set — no diagnostic,
//! message, classification or report text is kept as diff state. The event
//! time is exactly the caller's `found_at`, with no arithmetic applied to it.
//!
//! WI-747 adds one private seam beside this tracker: a checkpoint codec
//! (`approval_checkpoint`) that exports and restores exactly the last-known
//! subject set as versioned, key-only bytes — the facts and the tracker
//! themselves stay unserializable, and the bytes' file I/O stays with the
//! caller.

use std::collections::{BTreeMap, BTreeSet};

use apprafter_core::migration::PendingPlans;
use apprafter_desktop_ipc::InboxKind;

use super::inputs::{Reading, SectionFact};

/// WI-747's checkpoint seam: a private child codec beside this tracker that
/// exports and restores exactly the last-known subject set as versioned,
/// key-only bytes; the public error rides out through
/// [`ApprovalCheckpointError`].
#[path = "approval_checkpoint.rs"]
mod approval_checkpoint;

pub use approval_checkpoint::ApprovalCheckpointError;

/// One approval subject's identity (B36/B91): the namespace, the name and the
/// raw, nonempty creation mark exactly as the cluster wrote it — opaque and
/// never parsed. The derived order is this tuple's own, so emitted facts and
/// stored state are deterministic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlanSubject {
    namespace: String,
    name: String,
    created: String,
}

/// Why one reading could not be compared at all: reason classes, never
/// diagnostics, counts or stand-in zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UncomparableReason {
    /// The plans section was asked for and refused (`NotRead`).
    NotRead,
    /// The plans section was never asked (`NotChecked`).
    NotChecked,
    /// At least one plan lacked a nonempty namespace, name or creation mark,
    /// so no B36 subject can be formed for it.
    MissingIdentity,
    /// Two plans carried the same complete identity, so which one is meant is
    /// ambiguous.
    AmbiguousIdentity,
}

/// How a reading compared. A comparable reading may emit facts and commits
/// its subject set; an uncomparable one never touches the tracker's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// The reading formed a complete, unambiguous subject set.
    /// `first_comparable` is true only when this tracker had no prior
    /// comparable read (B93's initial marker).
    Comparable {
        /// Whether no prior comparable read had happened.
        first_comparable: bool,
    },
    /// The reading established nothing; the last-known state was kept exact.
    Uncomparable {
        /// Why the reading could not be compared.
        reason: UncomparableReason,
    },
}

/// One newly introduced approval subject, fully owned: the actual target, the
/// plan's identity pieces and classification verbatim, the caller's exact
/// `found_at`, and the initial flag. `kind` is the actual frozen
/// [`InboxKind::Approval`] — not a shadow kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalFound {
    /// The target the reading answered for, verbatim.
    pub target: String,
    /// The plan's `metadata.namespace`, verbatim.
    pub namespace: String,
    /// The plan's `metadata.name`, verbatim.
    pub name: String,
    /// The plan's `metadata.creationTimestamp`, raw and opaque, verbatim.
    pub created: String,
    /// The plan's risk classification, exactly as the core carried it.
    pub classification: Option<String>,
    /// The caller's instant of this observation, exactly as given (`0` and
    /// `u64::MAX` included). Never the plan's creation time and never the
    /// reading's own sample stamp.
    pub found_at: u64,
    /// True only when this fact belongs to the tracker's first comparable
    /// read (B93): an initial marker, inbox-only.
    pub initial: bool,
    /// The frozen wire kind of every fact this tracker emits.
    pub kind: InboxKind,
}

impl ApprovalFound {
    /// Whether this fact is a candidate for an OS notification: the first
    /// comparable read's markers are not. Whether a candidate actually
    /// notifies — lock, permission and caller policy — is a later leaf's
    /// decision, never made here.
    pub fn notification_candidate(&self) -> bool {
        !self.initial
    }
}

/// One reading's approval outcome: the newly introduced facts, in the
/// deterministic (namespace, name, creation mark) order, plus how the reading
/// compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalBatch {
    /// The target the reading answered for, verbatim.
    pub target: String,
    /// The approval subjects this reading newly introduces; empty when
    /// nothing was newly introduced or the read was uncomparable.
    pub found: Vec<ApprovalFound>,
    /// How the reading compared.
    pub comparison: Comparison,
}

/// A refused observation: the reading answered for another target than the
/// tracker's own. No event and no state change accompanies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMismatch {
    /// The target the tracker was built for, verbatim.
    pub expected: String,
    /// The target the reading actually carried, verbatim.
    pub actual: String,
}

/// The caller-owned approval diff for one store and target: build one
/// instance per pair and hand it every latest enabled-target reading. No
/// static or global state exists anywhere; two trackers share nothing.
#[derive(Debug, Clone)]
pub struct ApprovalTracker {
    /// This tracker's one target, exactly as the caller stated it.
    target: String,
    /// The last-known comparable subject set. `None` is only never-comparable:
    /// unknown and unkeyable readings never clear it, and a known-empty read
    /// stores an empty set, not `None`.
    last_known: Option<BTreeSet<PlanSubject>>,
}

impl ApprovalTracker {
    /// A tracker for exactly this target; no inferred active target and no
    /// default store exist.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            last_known: None,
        }
    }

    /// The one diff step (B87): validate the reading answers for this target,
    /// then compare its plans section against the last-known set. A refused
    /// target, an unknown section or unkeyable data returns without any state
    /// change; a comparable reading commits its subject set after the diff
    /// and emits exactly the subjects that were not known.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<ApprovalBatch, TargetMismatch> {
        // B36 identity first: a foreign target is refused before any state is
        // touched.
        if reading.target != self.target {
            return Err(TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let batch = match &reading.plans {
            SectionFact::NotRead => self.uncomparable(UncomparableReason::NotRead),
            SectionFact::NotChecked => self.uncomparable(UncomparableReason::NotChecked),
            SectionFact::Read(plans) => self.diff(plans, found_at),
        };
        Ok(batch)
    }

    /// An uncomparable reading: no facts, the reason class, and the state
    /// kept exactly as it was — never reset, never emptied.
    fn uncomparable(&self, reason: UncomparableReason) -> ApprovalBatch {
        ApprovalBatch {
            target: self.target.clone(),
            found: Vec::new(),
            comparison: Comparison::Uncomparable { reason },
        }
    }

    /// One known plans section: validate the whole keyset first, then diff
    /// against last known, then commit. A `None` last-known set acts as empty
    /// for presence only — its subjects are all new and initial (B93).
    fn diff(&mut self, plans: &PendingPlans, found_at: u64) -> ApprovalBatch {
        let mut current: BTreeMap<PlanSubject, Option<String>> = BTreeMap::new();
        for plan in &plans.plans {
            let (Some(namespace), Some(name), Some(created)) = (
                nonempty(plan.namespace.as_deref()),
                nonempty(plan.name.as_deref()),
                nonempty(plan.created.as_deref()),
            ) else {
                // One unkeyable plan makes the whole read uncomparable; the
                // last-known set is retained and nothing is emitted.
                return self.uncomparable(UncomparableReason::MissingIdentity);
            };
            current.insert(
                PlanSubject {
                    namespace,
                    name,
                    created,
                },
                plan.classification.clone(),
            );
        }
        if current.len() != plans.plans.len() {
            // Duplicate complete identities: which plan is meant is ambiguous,
            // so none is picked; the last-known set is retained.
            return self.uncomparable(UncomparableReason::AmbiguousIdentity);
        }
        let first_comparable = self.last_known.is_none();
        let known = self.last_known.clone().unwrap_or_default();
        let found = current
            .iter()
            .filter(|(subject, _)| !known.contains(subject))
            .map(|(subject, classification)| ApprovalFound {
                target: self.target.clone(),
                namespace: subject.namespace.clone(),
                name: subject.name.clone(),
                created: subject.created.clone(),
                classification: classification.clone(),
                found_at,
                initial: first_comparable,
                kind: InboxKind::Approval,
            })
            .collect();
        // Commit only after the whole keyset validated: a known-empty read
        // stores an empty set, not `None`, so the next plans compare against
        // a real baseline.
        self.last_known = Some(current.into_keys().collect());
        ApprovalBatch {
            target: self.target.clone(),
            found,
            comparison: Comparison::Comparable { first_comparable },
        }
    }
}

/// The string when it is nonempty: an empty identity component is no identity.
fn nonempty(value: Option<&str>) -> Option<String> {
    value.filter(|text| !text.is_empty()).map(str::to_string)
}
