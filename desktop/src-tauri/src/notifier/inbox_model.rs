// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The store's private entry and state model (WI-791): one immutable
//! [`Entry`] per retained row — minted monotonic sequence, caller append
//! stamp, read flag, the already-sanitized [`CapturedEvent`], the optional
//! ALREADY-CLOSED historical gap it closed and the render-only
//! registration context — plus the loaded [`StoreState`] with its
//! never-reset counter. No raw payload getter, no mutable accessor beyond
//! the read flag, no business serde: the ONLY way out is the accepted
//! render through the record's own factory, and the id renders
//! deterministically as the PRIVATE `inbox-<sequence>` spelling TypeScript
//! never parses. Loading validates the strict on-disk contract: sequences
//! positive, unique and within the counter; identities unique; a gap row
//! always read and never carrying a found-after of itself; a historical
//! gap only for its own target's non-gap row. Nothing here touches a file
//! or a clock.

use std::collections::HashSet;

use apprafter_core::rollup::AppRegistration;
use apprafter_desktop_ipc::{InboxId, InboxItem, InboxKind};

use super::super::gaps::GapFact;
use super::super::identity::EventIdentity;
use super::super::items::RenderContext;
use super::super::record::CapturedEvent;
use super::entry_codec;
use super::InboxError;

/// The PRIVATE id spelling of one sequence: the store's own format.
pub(super) fn id_of(sequence: u64) -> InboxId {
    InboxId(format!("inbox-{sequence}"))
}

/// One explicit append input: borrowed references only — the captured
/// event, the optional ALREADY-CLOSED historical gap it closes and the
/// render-only registration context. Operations never mutate these.
pub struct AppendInput<'a> {
    /// The accepted producer's captured, sanitized record.
    pub event: &'a CapturedEvent,
    /// The closed gap this entry closes: same target, non-gap row only.
    pub after_gap: Option<&'a GapFact>,
    /// The matched registration for recovery display, render-only.
    pub registration: Option<&'a AppRegistration>,
}

/// What one batch row became. A discarded row never carries an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendOutcome {
    /// Newly retained under the minted id (`inbox-<sequence>`, a PRIVATE
    /// format TypeScript never parses).
    Inserted(InboxId),
    /// A duplicate of the already-retained row with this id: no new row.
    /// If that row is not retained in the COMMITTED collection — cap-evicted
    /// within the same batch — the outcome is [`AppendOutcome::Discarded`].
    Duplicate(InboxId),
    /// Referenced or appended, but not retained in the committed
    /// collection: no id is shown.
    Discarded,
}

/// One read's answer: the rendered items, newest first, and the
/// authoritative unread count computed in Rust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxSnapshot {
    /// The rendered wire items, newest `at` then sequence first.
    pub items: Vec<InboxItem>,
    /// The unread rows' own count over the rendered items.
    pub unread: usize,
}

/// One retained inbox entry. `read` is stored state (a new non-gap row is
/// unread; a gap row is always read, B39); every other field is fixed at
/// append or load.
pub(super) struct Entry {
    sequence: u64,
    at: u64,
    read: bool,
    event: CapturedEvent,
    after_gap: Option<GapFact>,
    registration: Option<AppRegistration>,
}

impl Entry {
    /// A newly appended entry: the row's read flag is exactly the gap
    /// semantics — a gap row is never created unread.
    pub(super) fn fresh(
        sequence: u64,
        at: u64,
        event: CapturedEvent,
        after_gap: Option<GapFact>,
        registration: Option<AppRegistration>,
    ) -> Self {
        let read = event.identity().kind() == InboxKind::Gap;
        Self {
            sequence,
            at,
            read,
            event,
            after_gap,
            registration,
        }
    }

    /// Restores one decoded entry, refusing every state no store could
    /// produce: an unread gap row, a gap row with a found-after of itself,
    /// or a historical gap answering for another target.
    pub(super) fn restore(
        sequence: u64,
        at: u64,
        read: bool,
        event: CapturedEvent,
        after_gap: Option<GapFact>,
        registration: Option<AppRegistration>,
    ) -> Result<Self, InboxError> {
        let gap_row = event.identity().kind() == InboxKind::Gap;
        if gap_row && (!read || after_gap.is_some()) {
            return Err(InboxError::InvalidState);
        }
        if let Some(gap) = &after_gap {
            if gap.target() != event.identity().target() {
                return Err(InboxError::InvalidState);
            }
        }
        Ok(Self {
            sequence,
            at,
            read,
            event,
            after_gap,
            registration,
        })
    }

    /// The entry's PRIVATE minted id.
    pub(super) fn id(&self) -> InboxId {
        id_of(self.sequence)
    }

    /// The minted sequence (unique, positive, within the counter).
    pub(super) fn sequence(&self) -> u64 {
        self.sequence
    }

    /// The caller's append stamp, exactly as given.
    pub(super) fn at(&self) -> u64 {
        self.at
    }

    /// The stored read flag (a gap row is always read).
    pub(super) fn read(&self) -> bool {
        self.read
    }

    /// The stored event's frozen wire kind.
    pub(super) fn kind(&self) -> InboxKind {
        self.event.identity().kind()
    }

    /// Whether the row is a gap row (never marked unread).
    pub(super) fn is_gap(&self) -> bool {
        self.kind() == InboxKind::Gap
    }

    /// The row's full reconstructed typed identity: the dedupe key.
    pub(super) fn identity(&self) -> &EventIdentity {
        self.event.identity()
    }

    /// The stored sanitized event, for the private entry codec only.
    pub(super) fn event(&self) -> &CapturedEvent {
        &self.event
    }

    /// The closed historical gap this entry closes, render-only.
    pub(super) fn after_gap(&self) -> Option<&GapFact> {
        self.after_gap.as_ref()
    }

    /// The render-only registration context.
    pub(super) fn registration(&self) -> Option<&AppRegistration> {
        self.registration.as_ref()
    }

    /// The one mutable field: the read flag.
    pub(super) fn mark_read(&mut self, read: bool) {
        self.read = read;
    }

    /// The accepted render: the record's own factory over this entry's
    /// stored facts and context. A load-validated entry always renders;
    /// any refusal is the coded invalid state, never a default item.
    pub(super) fn render(&self) -> Result<InboxItem, InboxError> {
        let ctx = RenderContext {
            id: self.id(),
            at: self.at,
            read: self.read,
            after_gap: self.after_gap.as_ref(),
            registration: self.registration.as_ref(),
        };
        self.event
            .render(&ctx)
            .map_err(|_| InboxError::InvalidState)
    }
}

/// The freshly loaded disk state: the monotonic counter and the retained
/// entries in file order. The counter never resets — not at eviction, not
/// at retention, not at an emptied collection.
pub(super) struct StoreState {
    pub(super) next_sequence: u64,
    pub(super) entries: Vec<Entry>,
}

impl StoreState {
    /// The entries' ORIGINAL private texts, encoded whole for the file.
    pub(super) fn entry_texts(&self) -> Result<Vec<String>, InboxError> {
        self.entries.iter().map(entry_codec::encode_entry).collect()
    }
}

/// Hydrates the strict loaded state from the file's ORIGINAL entry texts:
/// each decodes wholly, every sequence is positive, unique and within the
/// counter, and every identity is unique — anything else is the coded
/// invalid state, never a default or a partial store.
pub(super) fn hydrate(next_sequence: u64, texts: &[String]) -> Result<StoreState, InboxError> {
    if texts.len() > super::policy::CAP {
        return Err(InboxError::InvalidState);
    }
    let mut entries = Vec::with_capacity(texts.len());
    let mut sequences = HashSet::new();
    let mut identities = HashSet::new();
    for text in texts {
        let entry = entry_codec::decode_entry(text)?;
        let fresh = entry.sequence() != 0
            && entry.sequence() <= next_sequence
            && sequences.insert(entry.sequence())
            && identities.insert(entry.identity().clone());
        if !fresh {
            return Err(InboxError::InvalidState);
        }
        entries.push(entry);
    }
    Ok(StoreState {
        next_sequence,
        entries,
    })
}
