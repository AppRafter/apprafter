// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The capture half of the WI-788 record, mounted privately by `record.rs`
//! (its `super::super` names the notifier module the same way in production
//! wiring and in the approved `#[path]` harness). Turns one accepted
//! [`EventDraft`] into the record's private [`Payload`] at the words
//! boundary: every free word field passes through the accepted
//! `redact::message_head` exactly once — full-input redaction, Unicode
//! whitespace collapse, at most 160 scalars — and every non-free field is
//! cloned verbatim from the producer's fact, so no key, mark, counter,
//! flag, kind or `found_at` is dropped, defaulted or invented.
//!
//! The degraded pair is the one place where two fields render as ONE body:
//! `words::degraded_fragment` joins reason and message, so independently
//! cleaned fields can still leak at rest through the join (label in one
//! field, bare value in the other). The pair is therefore stored only when
//! its join is a fixed point of the accepted `redact` — redaction is
//! idempotent on its own output, so an identity answer means the words
//! body re-rendered from the stored pair can never fire anew. An unstable
//! pair escalates conservatively: first the message becomes the single
//! `[redacted]` marker, then, only if the join still fires, the reason.
//! The grammar stays the accepted redactor's own finite one — no copied
//! policy, no hand-written credential classifier, and no all-secrets
//! claim; typed identity fields (candidate, stamp) are sanitized as
//! display copies while their raw values stay in the record's identity,
//! which is the explicit B36 exception, not a generic guarantee.
//!
//! Nothing here serializes, mutates the draft, touches a file, samples a
//! clock or reads the environment; the identity must already have been
//! derived from the same raw draft by the caller before this runs.

use super::super::applications::DegradedFact;
use super::super::approvals::ApprovalFound;
use super::super::backup_completion::CompletionFact;
use super::super::backup_health::BackupFailedFact;
use super::super::backup_integrity::IntegrityFailedFact;
use super::super::engine::EventDraft;
use super::super::platform::{ConditionFact, PlatformFact, UpdateFact};
use super::super::redact::{message_head, redact, REDACTED};
// The ONE authorized visibility grant: `words::degraded_fragment` is
// `pub(super)` for exactly this reuse — the same join the words body
// renders — so the stored pair and the rendered words can never drift.
use super::super::words::degraded_fragment;

use super::Payload;

/// Whether the words join of `reason` and `message` is already a fixed
/// point of the accepted redactor: `redact` is idempotent on its outputs,
/// so an identity answer proves the joined body re-rendered from the
/// stored pair redacts nothing new.
fn join_is_stable(reason: &str, message: &str) -> bool {
    let fragment = degraded_fragment(reason, message);
    redact(&fragment) == fragment
}

/// The degraded pair's stored shape: each field through the accepted
/// `message_head`, then the joined fixed-point check — an unstable pair
/// escalates the message, then the reason, to the single marker. The
/// escalation is bounded by construction: both fields at the marker join
/// to a redactor identity, so the stored pair always ends stable.
fn stored_pair(reason: &str, message: &str) -> (String, String) {
    let mut stored_reason = message_head(reason);
    let mut stored_message = message_head(message);
    if !join_is_stable(&stored_reason, &stored_message) {
        stored_message = REDACTED.to_string();
    }
    if !join_is_stable(&stored_reason, &stored_message) {
        stored_reason = REDACTED.to_string();
    }
    (stored_reason, stored_message)
}

/// Captures the draft's produced facts into the private payload. The
/// caller derives the record's identity from this same raw draft FIRST;
/// here every free word field is sanitized at the boundary and every
/// other field rides the verbatim clone.
pub(super) fn capture(draft: &EventDraft) -> Payload {
    match draft {
        EventDraft::Approval(fact) => Payload::Approval(ApprovalFound {
            classification: fact.classification.as_deref().map(message_head),
            ..fact.clone()
        }),
        EventDraft::Degraded(fact) => {
            let (reason, message) = stored_pair(&fact.reason, &fact.message);
            Payload::Degraded(DegradedFact {
                reason,
                message,
                ..fact.clone()
            })
        }
        EventDraft::Recovered(fact) => Payload::Recovered(fact.clone()),
        EventDraft::Platform(PlatformFact::Condition(fact)) => Payload::Condition(ConditionFact {
            reason: message_head(&fact.reason),
            message: message_head(&fact.message),
            ..fact.clone()
        }),
        EventDraft::Platform(PlatformFact::Update(fact)) => Payload::Update(UpdateFact {
            candidate: message_head(&fact.candidate),
            ..fact.clone()
        }),
        EventDraft::Offline(fact) => Payload::Offline(fact.clone()),
        EventDraft::BackOnline(fact) => Payload::BackOnline(fact.clone()),
        EventDraft::BackupFailed(fact) => Payload::BackupFailed(BackupFailedFact {
            reason: message_head(&fact.reason),
            ..fact.clone()
        }),
        EventDraft::Warn(fact) => Payload::Warn(fact.clone()),
        EventDraft::Backup(fact) => Payload::Backup(CompletionFact {
            last_success: message_head(&fact.last_success),
            ..fact.clone()
        }),
        EventDraft::IntegrityFailed(fact) => Payload::Integrity(IntegrityFailedFact {
            reason: message_head(&fact.reason),
            ..fact.clone()
        }),
        EventDraft::Gap(fact) => Payload::Gap(fact.clone()),
    }
}
