// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The pure B100 approval notice (WI-782): the OS-notification words over
//! ONE accepted, per-target [`ApprovalBatch`]. This module is mounted
//! privately by `words.rs` and re-exported through it — a responsibility
//! split from the full inbox wording (OS-safe approval content), not a
//! second words surface; its `super::super` path names the notifier module
//! the same way in production wiring and in the approved `#[path]` harness.
//! Eligibility comes only from the accepted
//! `ApprovalFound::notification_candidate` marker (initial facts are
//! inbox-only), and zero eligible is quiet — `None`. One notice never
//! merges approvals of different targets: the batch's own `target` group is
//! the notice's whole world, so per-target counts cannot cross. Only the
//! target and the eligible count reach the notice — no plan name,
//! namespace, classification or diagnostic rides on it in any field — and
//! nothing serializes, persists or is sent here: the value is render-time
//! output and sending is a caller's decision, never made in this module.

use super::super::approvals::{ApprovalBatch, ApprovalFound};

/// The pure B100 approval-notice words: only the target and the eligible
/// count reach it — no plan name, namespace, classification or diagnostic
/// rides on it in any field. Sending is a caller's decision, never made here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalNotice {
    /// The target the eligible approvals wait on: the batch's own target.
    pub target: String,
    /// How many non-initial approval facts the accepted batch carried.
    pub eligible: usize,
    /// The notice's fixed title.
    pub title: String,
    /// The notice's body with the natural singular/plural.
    pub body: String,
}

/// The pure B100 approval notice over one accepted per-target approval
/// batch: eligibility comes only from the accepted
/// `ApprovalFound::notification_candidate` marker (initial facts are
/// inbox-only), and zero eligible is quiet — `None`. There is no OS send,
/// no policy permission or lock-state logic, no delivery, and nothing is
/// stored.
pub fn approval_notice(batch: &ApprovalBatch) -> Option<ApprovalNotice> {
    carried_approval_notice(&batch.target, &batch.found)
}

/// WI-977's carried notice over ONE commit's own facts: the same B100 words
/// and the same typed eligibility as [`approval_notice`], over whatever
/// facts the caller hands in — the durable append's genuinely newly
/// persisted ones in the service's own carry. Eligibility still comes only
/// from the accepted `ApprovalFound::notification_candidate` marker (an
/// initial fact stays inbox-only even here), and zero eligible is quiet.
/// Still no OS send, no permission or lock logic, no delivery, no storage.
pub fn carried_approval_notice(target: &str, facts: &[ApprovalFound]) -> Option<ApprovalNotice> {
    let eligible = facts
        .iter()
        .filter(|found| found.notification_candidate())
        .count();
    if eligible == 0 {
        return None;
    }
    Some(notice_of(target, eligible))
}

/// The B100 wording's one home: both entry points render through it, so the
/// title and the singular/plural body exist exactly once.
fn notice_of(target: &str, eligible: usize) -> ApprovalNotice {
    let changes = if eligible == 1 {
        "change waits"
    } else {
        "changes wait"
    };
    ApprovalNotice {
        target: target.to_string(),
        eligible,
        title: "Approval needed".to_string(),
        body: format!("{target}: {eligible} {changes} for your approval"),
    }
}
