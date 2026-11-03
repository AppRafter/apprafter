// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Inbox's typed per-store dedupe identity (B36/B90/B91) over the
//! engine's accepted [`EventDraft`]s: one small, immutable
//! [`EventIdentity`] per draft, carrying the wrapped fact's own target,
//! the draft's own frozen [`InboxKind`] (via `draft.kind()`), and a
//! private, structured subject of the exact source fields the event is
//! about. The D5 overview's B36 key is `(target, actual frozen kind,
//! typed subject + occurrence mark)`; with B90/B91's same-transition
//! rule, two drafts of one episode share a key — so a re-diff of the
//! same transition dedupes while the entry is in the Inbox, while a
//! recurrence (a new raw occurrence mark or counter) stays new.
//!
//! The subject is a structured enum, never a delimiter-concatenated
//! string: typed names, versions, counters and raw marks are intentional
//! key parts, and word-only context (reasons, messages, statuses,
//! polarity, classification, joins, current causes, found_at, read
//! state, modes) is deliberately absent, so it can neither change the
//! key nor leak into its value or `Debug`. Equal raw marks from
//! different channels stay distinct through the channel's own tag.
//!
//! The key is scoped by the CALLER's per-store collection — each store
//! keeps its own set of identities; nothing here is global across
//! stores. `Hash`/`Eq` support in-memory set membership only: no hash
//! digest is exposed, no `DefaultHasher` output becomes a persistent id,
//! and no stability is promised across Rust versions. No id minting, no
//! serialization or `Deserialize`, no filename, store, file, clock,
//! counter recompute, staleness judgment, environment or network lives
//! in this leaf: it derives from `&engine::EventDraft` and nothing else.

use apprafter_desktop_ipc::{GapReason, InboxKind};

use super::applications::OccurrenceSource;
use super::engine::EventDraft;
use super::platform::PlatformFact;

/// The private, structured dedupe subject: the exact source fields of one
/// event family, whole and verbatim — never a concatenated key string.
/// Families follow the emitted drafts; the draft's own frozen kind
/// separates the families that share a subject shape (degraded and
/// recovered CR occurrences; the platform's condition and pressure
/// kinds; the four occurrence-counter kinds).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Subject {
    /// An approval subject: the plan's namespace, name and raw
    /// `creationTimestamp`. Classification and the initial marker are
    /// context, not identity.
    Approval {
        namespace: String,
        name: String,
        created: String,
    },
    /// An app CR occurrence, degraded or recovered: the row's namespace
    /// and name, the PRIOR source channel tag, and the raw occurrence
    /// mark exactly as the cluster wrote it. The current reason,
    /// message, registration, naming state, recovery reason,
    /// remaining-problem flag and `found_at` are context, not identity.
    AppOccurrence {
        namespace: String,
        name: String,
        channel: OccurrenceChannel,
        occurrence: String,
    },
    /// A platform condition occurrence (the `Platform` or `Pressure`
    /// kind its fact carries): the operator's stable condition type and
    /// the raw `lastTransitionTime`. Status, polarity, reason, message,
    /// the `not_current` flag and `found_at` are context, not identity.
    Condition {
        condition_type: String,
        last_transition: String,
    },
    /// An update candidate: Core's verbatim version string — no semver
    /// reclassification, no found time.
    Update { candidate: String },
    /// One persisted occurrence counter (offline, back online, backup
    /// failed, warn): the family's own counter as of the event, never
    /// recomputed. The draft's kind separates the families.
    OccurrenceCounter { occurrences: u64 },
    /// A backup completion: the runner's raw last-success stamp,
    /// verbatim, never normalized or re-spelled.
    Completion { last_success: String },
    /// An integrity-check failure: the raw condition mark verbatim. The
    /// current reason is a word, not identity.
    Integrity { last_transition: String },
    /// A closed check gap: the span's exact persisted bounds and the
    /// captured reason verbatim. The current mode, `found_at` and read
    /// state are context, not identity.
    Gap {
        from: u64,
        to: u64,
        reason: GapReason,
    },
}

/// Which channel an app occurrence mark came from: the exhaustive,
/// private tag of the frozen [`OccurrenceSource`] (which carries no
/// `Hash` of its own) — no wildcard, no default, no DTO change. The tag
/// adds no meaning; it only preserves the mark's origin, so equal held
/// and ledger stamps stay distinct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum OccurrenceChannel {
    /// The held reconcile's raw `lastTransitionTime`.
    Held,
    /// The ledger entry's raw `firstSeen`.
    Ledger,
}

impl OccurrenceChannel {
    /// The lossless tag of the fact's own source channel, exhaustively.
    fn of(source: OccurrenceSource) -> Self {
        match source {
            OccurrenceSource::Held => Self::Held,
            OccurrenceSource::Ledger => Self::Ledger,
        }
    }
}

/// The typed dedupe identity of one emitted event draft (B36): the fact's
/// own target, the draft's own frozen [`InboxKind`], and the private
/// structured [`Subject`]. Immutable, `Eq` + `Hash`, and derived only
/// from a shared `&engine::EventDraft`. Two identities are equal exactly
/// when every identity part matches; word-only context never takes part.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventIdentity {
    /// The target the wrapped fact answers for, verbatim.
    target: String,
    /// The frozen wire kind, taken from the draft itself.
    kind: InboxKind,
    /// The private structured subject: exact source fields only.
    subject: Subject,
}

impl EventIdentity {
    /// The identity of one accepted emitted draft — the only constructor,
    /// so an identity always mirrors an actual producer's fact.
    pub fn of(draft: &EventDraft) -> Self {
        let kind = draft.kind();
        let (target, subject) = match draft {
            EventDraft::Approval(fact) => (
                fact.target.as_str(),
                Subject::Approval {
                    namespace: fact.namespace.clone(),
                    name: fact.name.clone(),
                    created: fact.created.clone(),
                },
            ),
            EventDraft::Degraded(fact) => (
                fact.target.as_str(),
                Subject::AppOccurrence {
                    namespace: fact.namespace.clone(),
                    name: fact.name.clone(),
                    channel: OccurrenceChannel::of(fact.source),
                    occurrence: fact.occurrence.clone(),
                },
            ),
            EventDraft::Recovered(fact) => (
                fact.target.as_str(),
                Subject::AppOccurrence {
                    namespace: fact.namespace.clone(),
                    name: fact.name.clone(),
                    channel: OccurrenceChannel::of(fact.source),
                    occurrence: fact.occurrence.clone(),
                },
            ),
            EventDraft::Platform(PlatformFact::Condition(fact)) => (
                fact.target.as_str(),
                Subject::Condition {
                    condition_type: fact.condition_type.clone(),
                    last_transition: fact.last_transition.clone(),
                },
            ),
            EventDraft::Platform(PlatformFact::Update(fact)) => (
                fact.target.as_str(),
                Subject::Update {
                    candidate: fact.candidate.clone(),
                },
            ),
            EventDraft::Offline(fact) => (
                fact.target.as_str(),
                Subject::OccurrenceCounter {
                    occurrences: fact.occurrences,
                },
            ),
            EventDraft::BackOnline(fact) => (
                fact.target.as_str(),
                Subject::OccurrenceCounter {
                    occurrences: fact.occurrences,
                },
            ),
            EventDraft::BackupFailed(fact) => (
                fact.target.as_str(),
                Subject::OccurrenceCounter {
                    occurrences: fact.occurrences,
                },
            ),
            EventDraft::Warn(fact) => (
                fact.target.as_str(),
                Subject::OccurrenceCounter {
                    occurrences: fact.occurrences,
                },
            ),
            EventDraft::Backup(fact) => (
                fact.target.as_str(),
                Subject::Completion {
                    last_success: fact.last_success.clone(),
                },
            ),
            EventDraft::IntegrityFailed(fact) => (
                fact.target.as_str(),
                Subject::Integrity {
                    last_transition: fact.last_transition.clone(),
                },
            ),
            EventDraft::Gap(fact) => {
                let gap = fact.gap();
                (
                    fact.target(),
                    Subject::Gap {
                        from: gap.from,
                        to: gap.to,
                        reason: gap.reason,
                    },
                )
            }
        };
        Self {
            target: target.to_string(),
            kind,
            subject,
        }
    }

    /// The target the identity is about, verbatim.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The frozen wire kind of the identity's event.
    pub fn kind(&self) -> InboxKind {
        self.kind
    }

    /// The private structured subject: match it exhaustively, never
    /// stringify it.
    pub(crate) fn subject(&self) -> &Subject {
        &self.subject
    }
}
