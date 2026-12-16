// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's item projection (WI-783): one pure render of an ACCEPTED
//! [`EventDraft`] plus a caller-owned context into the frozen wire
//! [`InboxItem`] — the real typed value a later inbox store would carry,
//! with no store, dedupe, clock, TTL, persistence, OS send, tray or UI
//! behind it. Nothing is re-decided here: the kind is the draft's own
//! delegated [`EventDraft::kind`], the target is the wrapped fact's actual
//! target (never a found-at, a date or a store append), and every title and
//! body line delegates whole to the accepted `words` module — no shadow
//! wording, no second redaction, no bypass constructor. Free text keeps
//! flowing through the words' `redact::message_head`; typed identity fields
//! (target, namespace/name, condition type, registration labels, occurrence
//! marks) ride verbatim per the approved patterns and are names and keys,
//! not a generic credential guarantee.
//!
//! The caller's context is preserved exactly: the opaque [`InboxId`], the
//! `at` stamp (`0`/`u64::MAX` and any string bytes included) and the read
//! flag ride untouched — a gap row alone is always `read` (B39, the accepted
//! gap semantics), whatever the caller asked. An optional HISTORICAL
//! [`GapFact`] context — an actual closed gap from the accepted capture and
//! closer, never a current store or lock mode — must answer for the same
//! target as the emitted fact or the whole render refuses with the unit
//! [`RenderError::GapTargetMismatch`]: no partial item, no name and no raw
//! input echo in the error. On a non-gap row the context's own [`CheckGap`]
//! is copied verbatim into `after_gap` and the Rust wording
//! `words::after_gap_words` is appended to the body as its own line (or IS
//! the body when the words named none) — the frozen wire carries only the
//! body and the typed gap, so all found-after wording stays Rust-side. A
//! gap row never shows a found-after of itself: its own span and captured
//! reason are the words, and `after_gap` stays `None`.
//!
//! Sections come from the frozen [`NavigationSection`] map only — approval
//! to Approvals, degraded/recovered to Apps, platform/update to Platform,
//! backup, backup-failed, integrity and warn to Backups, offline,
//! back-online and pressure to Overview, and gap conservatively to Overview
//! (the overview click map does not name gap — a scoped presentation
//! choice, not an owner-ratified business policy). No dynamic section
//! string, new wire field or hidden flag exists. [`EventDraft`] and
//! [`words::Words`] are never serialized or persisted here; only the
//! returned [`InboxItem`] is a wire value, with its existing nine fields
//! exactly. No diagnostic, stderr, report or draft ever rides the item, and
//! the B100 approval notice stays `words`' batch-only helper — no second
//! ending path, no send.

use apprafter_core::rollup::AppRegistration;
use apprafter_desktop_ipc::{InboxId, InboxItem, InboxKind, NavigationSection};

use super::engine::EventDraft;
use super::gaps::GapFact;
use super::platform::PlatformFact;
use super::words;

/// The render's one refusal: the optional historical gap context answered
/// for another target than the emitted fact. Unit-coded — no target name,
/// no raw input echo, and no partial item is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// The gap context's target differs from the fact's own target.
    GapTargetMismatch,
}

/// The caller-owned render context: everything the fact alone cannot know,
/// supplied explicitly and carried verbatim. Never serialized and never
/// stored; holds only borrows plus the caller's own scalar facts — no
/// error payload, report or draft ever enters it.
pub struct RenderContext<'a> {
    /// The opaque inbox id, exactly as the caller owns it (any string
    /// bytes); never minted, parsed or validated here.
    pub id: InboxId,
    /// The append stamp, epoch milliseconds, exactly as given (`0` and
    /// `u64::MAX` included) — never sampled and never a fact's found_at.
    pub at: u64,
    /// The caller's read state, carried unchanged — except a gap row is
    /// always read (B39).
    pub read: bool,
    /// The HISTORICAL closed gap this entry closes, when one exists: an
    /// actual [`GapFact`] from the accepted capture and closer, never a
    /// current store or lock mode.
    pub after_gap: Option<&'a GapFact>,
    /// The existing matched registration for recovery display, render-only
    /// (the recovered fact itself carries none).
    pub registration: Option<&'a AppRegistration>,
}

/// The frozen section map, exhaustive over the thirteen kinds: approval to
/// Approvals; degraded/recovered to Apps; platform/update to Platform;
/// backup, backup-failed, integrity and warn to Backups; offline,
/// back-online and pressure to Overview; gap conservatively to Overview.
/// No `_` arm and no dynamic strings: a new kind must decide its section.
fn section_of(kind: InboxKind) -> NavigationSection {
    match kind {
        InboxKind::Approval => NavigationSection::Approvals,
        InboxKind::Degraded | InboxKind::Recovered => NavigationSection::Apps,
        InboxKind::Platform | InboxKind::Update => NavigationSection::Platform,
        InboxKind::Backup
        | InboxKind::BackupFailed
        | InboxKind::IntegrityFailed
        | InboxKind::Warn => NavigationSection::Backups,
        InboxKind::Offline | InboxKind::BackOnline | InboxKind::Pressure | InboxKind::Gap => {
            NavigationSection::Overview
        }
    }
}

/// The fact's actual target, delegated — never a found_at or a date.
fn target_of(draft: &EventDraft) -> &str {
    match draft {
        EventDraft::Approval(fact) => &fact.target,
        EventDraft::Degraded(fact) => &fact.target,
        EventDraft::Recovered(fact) => &fact.target,
        EventDraft::Platform(PlatformFact::Condition(fact)) => &fact.target,
        EventDraft::Platform(PlatformFact::Update(fact)) => &fact.target,
        EventDraft::Offline(fact) => &fact.target,
        EventDraft::BackOnline(fact) => &fact.target,
        EventDraft::BackupFailed(fact) => &fact.target,
        EventDraft::Warn(fact) => &fact.target,
        EventDraft::Backup(fact) => &fact.target,
        EventDraft::IntegrityFailed(fact) => &fact.target,
        EventDraft::Gap(fact) => fact.target(),
    }
}

/// The words, delegated whole to the accepted `words` module for every
/// kind — no shadow wording and no bypass. The recovered fact carries no
/// registration, so the context's render-only one is handed through.
fn words_of(draft: &EventDraft, registration: Option<&AppRegistration>) -> words::Words {
    match draft {
        EventDraft::Approval(fact) => words::approval_words(fact),
        EventDraft::Degraded(fact) => words::degraded_words(fact),
        EventDraft::Recovered(fact) => words::recovered_words(fact, registration),
        EventDraft::Platform(PlatformFact::Condition(fact)) => words::condition_words(fact),
        EventDraft::Platform(PlatformFact::Update(fact)) => words::update_words(fact),
        EventDraft::Offline(fact) => words::offline_words(fact),
        EventDraft::BackOnline(fact) => words::back_online_words(fact),
        EventDraft::BackupFailed(fact) => words::backup_failed_words(fact),
        EventDraft::Warn(fact) => words::warn_words(fact),
        EventDraft::Backup(fact) => words::completion_words(fact),
        EventDraft::IntegrityFailed(fact) => words::integrity_failed_words(fact),
        EventDraft::Gap(fact) => words::gap_words(fact),
    }
}

/// The one pure projection: an accepted draft plus the caller's context
/// into the frozen nine-field [`InboxItem`]. The cross-target gap refusal
/// runs before anything is constructed; the caller's id/at/read ride
/// verbatim; a gap row forces `read` and drops `after_gap`; every other row
/// copies the historical gap exactly and appends its Rust found-after
/// words. Borrows only — the draft, the words and the context are left
/// exactly as they were, and nothing here serializes them.
pub fn render_item(draft: &EventDraft, ctx: &RenderContext<'_>) -> Result<InboxItem, RenderError> {
    if let Some(gap) = ctx.after_gap {
        if gap.target() != target_of(draft) {
            return Err(RenderError::GapTargetMismatch);
        }
    }
    let kind = draft.kind();
    let words = words_of(draft, ctx.registration);
    let mut body = words.body;
    let mut read = ctx.read;
    let after_gap = match (kind, ctx.after_gap) {
        (InboxKind::Gap, _) | (_, None) => None,
        (_, Some(gap)) => {
            let line = words::after_gap_words(target_of(draft), gap.gap());
            if body.is_empty() {
                body = line;
            } else {
                body.push('\n');
                body.push_str(&line);
            }
            Some(*gap.gap())
        }
    };
    if kind == InboxKind::Gap {
        read = true;
    }
    Ok(InboxItem {
        id: ctx.id.clone(),
        at: ctx.at,
        target: target_of(draft).to_string(),
        kind,
        title: words.title,
        body,
        read,
        section: section_of(kind),
        after_gap,
    })
}
