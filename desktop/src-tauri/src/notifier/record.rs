// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Inbox's captured event record (WI-788): one small, immutable
//! [`CapturedEvent`] that freezes an accepted [`EventDraft`]'s ORIGINAL
//! typed [`EventIdentity`] — derived from the raw producer fact BEFORE any
//! word context is sanitized — together with a PRIVATE sanitized typed
//! payload, the input the durable inbox file store a later leaf will read.
//! This leaf captures the EVENT payload only, now through its own private
//! versioned byte codec (`record_codec`, WI-789): the rest of a persisted
//! inbox entry (opaque id, append stamp, read state, historical gap,
//! registration) and the file entry id/read/IO itself stay with the caller
//! and the NEXT leaf — nothing here mints, reads, stores or opens anything.
//!
//! PRIVACY BOUNDARY — FINITE, NOT AN ALL-SECRETS CLAIM: exactly the free
//! word fields the accepted words render through `redact::message_head`
//! (approval classification; degraded reason+message; condition
//! reason/message; the update candidate's display context; the backup
//! -failed reason; the runner stamp; the integrity reason) are stored only
//! as redacted heads of at most 160 Unicode scalars over the FULL input.
//! Every non-free field — typed keys, raw marks, counters, flags, kinds,
//! `found_at`, the payload-free `ReachKind`, registration labels, the
//! captured [`GapFact`] — is cloned verbatim: no key or typed semantic flag
//! is dropped silently and none is invented. The accepted redactor's
//! grammar is finite (ASCII credential labels, `bearer`/JWT/base64 shapes);
//! secrets outside it are not covered here, and no second redactor is
//! copied or hand-written.
//!
//! CROSS-FIELD GUARD: sanitizing `reason` and `message` independently can
//! still leave a bare secret at rest where the words body joins them (a
//! sensitive label in one field, its value in the other). The degraded
//! pair is therefore stored only in a shape whose words join is a fixed
//! point of the accepted redactor: `record_capture` reuses exactly
//! `words::degraded_fragment` through its one `pub(super)` grant and, when
//! the joined individually-cleaned pair still fires, escalates the message
//! — then, if needed, the reason — to the single `[redacted]` marker. A
//! boundary-redacted pair may hide extra benign context at rest and at
//! render; it never restores a tail or a credential.
//!
//! TYPED IDENTITY EXCEPTION: the identity getter answers with the raw B36
//! key parts (target, names, marks, the candidate and runner stamp as
//! identity), which stay verbatim by design and are intentionally NOT
//! covered by any generic credential guarantee; the sanitized payload is
//! separate. Debug derives over sanitized fields only, so the declared
//! joined-field cases carry no bare secret in `Debug`; there is no raw
//! payload getter and no mutable accessor at all.
//!
//! Rendering goes through the accepted projection only: a temporary,
//! already-sanitized `EventDraft` is reconstructed INSIDE the private
//! render child and handed to the existing `items::render_item` with the
//! caller's own [`RenderContext`] — never stored, never serialized, never
//! fed back to the business engine, and never a new producer event. Normal
//! fixtures render identically to the direct projection; no business fact
//! gains `Serialize`/`Deserialize`, and no file, path, clock, environment,
//! id mint, cap, retention or dedupe loop lives here — only the private
//! codec child's own fieldwise DTOs derive serde.

use apprafter_desktop_ipc::InboxItem;

use super::applications::{DegradedFact, RecoveredFact};
use super::approvals::ApprovalFound;
use super::backup_completion::CompletionFact;
use super::backup_health::{BackupFailedFact, WarnFact};
use super::backup_integrity::IntegrityFailedFact;
use super::engine::EventDraft;
use super::gaps::GapFact;
use super::identity::EventIdentity;
use super::items::{RenderContext, RenderError};
use super::platform::{ConditionFact, UpdateFact};
use super::reach::{BackOnlineFact, OfflineFact};

#[path = "record_capture.rs"]
mod capture;

#[path = "record_render.rs"]
mod render;

/// One accepted event's captured, sanitized record: the ORIGINAL
/// [`EventIdentity`] of the raw producer draft plus the private sanitized
/// typed payload. Immutable and `Debug`/`Clone` only — deliberately not
/// `Serialize`/`Deserialize`, and with no accessor for the payload: the
/// only way out is [`CapturedEvent::render`], through the accepted
/// projection.
#[derive(Debug, Clone)]
pub struct CapturedEvent {
    /// The raw producer draft's own identity, derived by
    /// [`EventIdentity::of`] BEFORE any word context was sanitized.
    identity: EventIdentity,
    /// The private sanitized payload: produced typed facts whose free word
    /// fields already passed the accepted redactor boundary.
    payload: Payload,
}

/// The private versioned event codec; business facts remain unserializable.
#[path = "record_codec.rs"]
mod record_codec;

pub use record_codec::RecordCodecError;

impl CapturedEvent {
    /// Captures one accepted emitted draft: the original identity first,
    /// then the sanitized payload of the SAME raw draft. The draft is only
    /// borrowed — nothing here mutates it, reclassifies it or emits a new
    /// event; kind, target, marks and counters stay exactly as produced.
    pub fn capture(draft: &EventDraft) -> Self {
        let identity = EventIdentity::of(draft);
        let payload = capture::capture(draft);
        Self { identity, payload }
    }

    /// The captured draft's original typed identity, verbatim as the raw
    /// producer fact carries it — raw names, versions and marks included
    /// (the explicit B36 typed-identity exception, never a generic
    /// credential guarantee).
    pub fn identity(&self) -> &EventIdentity {
        &self.identity
    }

    /// The one render path: the accepted `items::render_item` factory over
    /// a temporary sanitized draft reconstructed inside the private
    /// projection, with the caller's explicit context (opaque id, append
    /// stamp, read flag, historical gap, render-only registration) carried
    /// exactly as the factory always carried it.
    pub fn render(&self, ctx: &RenderContext<'_>) -> Result<InboxItem, RenderError> {
        render::render(&self.payload, ctx)
    }
}

/// The private sanitized payload: the storage privacy container. Each
/// variant holds an individual clone of the fact the producer actually
/// emitted, captured only AFTER all its free word fields were sanitized;
/// the enum mirrors the draft's own families and never reclassifies,
/// re-verdicts or widens them. No variant stores a ready title/body, an
/// error payload or any raw diagnostic.
#[derive(Debug, Clone)]
enum Payload {
    /// An approval subject: classification sanitized, identity verbatim.
    Approval(ApprovalFound),
    /// An app degradation: reason/message stored as the joined-fixed-point
    /// pair, everything else verbatim.
    Degraded(DegradedFact),
    /// An app recovery: typed only, cloned verbatim.
    Recovered(RecoveredFact),
    /// A platform condition: reason/message sanitized, marks and flags
    /// verbatim.
    Condition(ConditionFact),
    /// An update candidate: display context sanitized, version-key
    /// identity stays raw in [`CapturedEvent::identity`].
    Update(UpdateFact),
    /// The confirmed offline: payload-free reach kind, verbatim.
    Offline(OfflineFact),
    /// The confirmed return: payload-free reach kind, verbatim.
    BackOnline(BackOnlineFact),
    /// A failing backup episode: reason sanitized, counter and marks
    /// verbatim.
    BackupFailed(BackupFailedFact),
    /// The enabled-to-disabled flip: typed only, cloned verbatim.
    Warn(WarnFact),
    /// A newer last-success stamp: the stamp's display copy sanitized;
    /// its raw key value stays in the identity.
    Backup(CompletionFact),
    /// An integrity failure: reason sanitized (the words render none),
    /// kept so no field is dropped silently.
    Integrity(IntegrityFailedFact),
    /// A closed gap: the captured fact cloned whole — typed span, bounds
    /// and reason only, no ctor change needed in this leaf.
    Gap(GapFact),
}
