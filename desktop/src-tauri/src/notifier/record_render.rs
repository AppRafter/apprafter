// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The render half of the WI-788 record, mounted privately by `record.rs`
//! (its `super::super` names the notifier module the same way in production
//! wiring and in the approved `#[path]` harness). The record's ONLY way out
//! of its private payload: the already-sanitized fact clones are
//! reconstructed into a temporary [`EventDraft`] INSIDE this projection —
//! never stored on the record, never serialized, never handed back to the
//! business engine, and never emitted as a new producer event — and handed
//! to the accepted `items::render_item` factory with the caller's explicit
//! [`RenderContext`], whose opaque id, append stamp, read flag, historical
//! gap and render-only registration the factory carries exactly as it
//! always did (a cross-target gap context still refuses there, a gap row
//! still forces read, and the caller's values ride verbatim).
//!
//! Reconstruction is the inverse of the capture's verbatim clones: every
//! non-free field is already the producer's own value and every free field
//! is already its sanitized head, so the words the factory renders are the
//! words of the STORED facts — normal fixtures render identically to the
//! direct projection, and a boundary-redacted pair may only hide extra
//! benign context, never restore a tail or a credential. Nothing here
//! serializes, mutates or persists; no second renderer and no shadow
//! wording exists.

use apprafter_desktop_ipc::InboxItem;

use super::super::engine::EventDraft;
use super::super::items::{render_item, RenderContext, RenderError};
use super::super::platform::PlatformFact;

use super::Payload;

/// The temporary sanitized draft for the accepted projection: the payload's
/// own fact clones, re-wrapped in the draft's original family shape — same
/// kinds, same verdicts, no new business facts, keys or events minted.
fn draft_of(payload: &Payload) -> EventDraft {
    match payload {
        Payload::Approval(fact) => EventDraft::Approval(fact.clone()),
        Payload::Degraded(fact) => EventDraft::Degraded(fact.clone()),
        Payload::Recovered(fact) => EventDraft::Recovered(fact.clone()),
        Payload::Condition(fact) => EventDraft::Platform(PlatformFact::Condition(fact.clone())),
        Payload::Update(fact) => EventDraft::Platform(PlatformFact::Update(fact.clone())),
        Payload::Offline(fact) => EventDraft::Offline(fact.clone()),
        Payload::BackOnline(fact) => EventDraft::BackOnline(fact.clone()),
        Payload::BackupFailed(fact) => EventDraft::BackupFailed(fact.clone()),
        Payload::Warn(fact) => EventDraft::Warn(fact.clone()),
        Payload::Backup(fact) => EventDraft::Backup(fact.clone()),
        Payload::Integrity(fact) => EventDraft::IntegrityFailed(fact.clone()),
        Payload::Gap(fact) => EventDraft::Gap(fact.clone()),
    }
}

/// The one render path: the accepted factory over the temporary sanitized
/// draft and the caller's own context. Every factory rule (cross-target gap
/// refusal before anything is built, verbatim id/at/read, gap-row read
/// forcing, found-after wording) runs unchanged in `items::render_item`.
pub(super) fn render(payload: &Payload, ctx: &RenderContext<'_>) -> Result<InboxItem, RenderError> {
    render_item(&draft_of(payload), ctx)
}
