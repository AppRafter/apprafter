// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The store's private entry and state model (WI-791): one immutable
//! [`Entry`] per retained row — minted monotonic sequence, caller append
//! stamp, read flag, the already-sanitized [`CapturedEvent`], the optional
//! ALREADY-CLOSED historical gap it closed, the render-only registration
//! context and — on a WI-797 reach-episode row — the bounded flap
//! aggregate — plus the loaded [`StoreState`] with its never-reset
//! counter. No raw payload getter, and no mutable accessor beyond the
//! read flag and the episode fold's own event-and-stamp swap: the ONLY way
//! out is the accepted render through the record's own factory, and the id
//! renders deterministically as the PRIVATE `inbox-<sequence>` spelling TypeScript
//! never parses. Loading validates the strict on-disk contract: sequences
//! positive, unique and within the counter; identities unique; a gap row
//! always read and never carrying a found-after of itself; a historical
//! gap only for its own target's non-gap row; an aggregate only on a row
//! whose current fact is the reach fact at an edge of its absorbed
//! interval. Nothing here touches a file or a clock.

use std::collections::{BTreeMap, HashSet};

use apprafter_core::rollup::AppRegistration;
use apprafter_desktop_ipc::{InboxId, InboxItem, InboxKind};

use super::super::gaps::GapFact;
use super::super::identity::EventIdentity;
use super::super::items::RenderContext;
use super::super::record::CapturedEvent;
use super::entry_codec;
use super::flap;
use super::observation_state::{self, SavedObservation};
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
    /// Folded into the already-retained open reach-episode row with this
    /// id (WI-797): no new row and no new id minted — the row's episode
    /// count, current state and read flag carried the fold. If that row is
    /// not retained in the COMMITTED collection — cap-evicted within the
    /// same batch — the outcome is [`AppendOutcome::Discarded`].
    Absorbed(InboxId),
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
/// append or load — except the WI-797 reach-episode fold, where the stored
/// event and stamp become the latest folded fact's own. An episode row
/// additionally carries the bounded [`flap::Aggregate`].
pub(super) struct Entry {
    sequence: u64,
    at: u64,
    read: bool,
    event: CapturedEvent,
    after_gap: Option<GapFact>,
    registration: Option<AppRegistration>,
    flap: Option<flap::Aggregate>,
}

impl Entry {
    /// A newly appended entry: the row's read flag is exactly the gap
    /// semantics — a gap row is never created unread. A reach-episode
    /// opener carries its fresh aggregate; every other row `None`.
    pub(super) fn fresh(
        sequence: u64,
        at: u64,
        event: CapturedEvent,
        after_gap: Option<GapFact>,
        registration: Option<AppRegistration>,
        flap: Option<flap::Aggregate>,
    ) -> Self {
        let read = event.identity().kind() == InboxKind::Gap;
        Self {
            sequence,
            at,
            read,
            event,
            after_gap,
            registration,
            flap,
        }
    }

    /// Restores one decoded entry, refusing every state no store could
    /// produce: an unread gap row, a gap row with a found-after of itself,
    /// a historical gap answering for another target, or an aggregate on
    /// anything but the row's own current reach fact whose bound does not
    /// match that fact's own occurrence counter.
    pub(super) fn restore(
        sequence: u64,
        at: u64,
        read: bool,
        event: CapturedEvent,
        after_gap: Option<GapFact>,
        registration: Option<AppRegistration>,
        flap: Option<flap::Aggregate>,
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
        if let Some(aggregate) = &flap {
            match flap::classify(event.identity()) {
                // The stored event is the episode's LAST fold: its counter
                // sits at an edge of the absorbed interval (normally the
                // upper one; a re-entered counter below the old interval
                // stamps the lower edge).
                Some((kind, occurrences))
                    if occurrences == aggregate.max_occurrences()
                        || occurrences == aggregate.min_occurrences() =>
                {
                    // A lone episode is its opening offline alone: its
                    // interval stays that single counter until a RECOVERY
                    // widens it — and stores itself. An offline sitting at
                    // the LOWER edge of an already-wider interval with no
                    // second offline counted is a shape no store could
                    // write.
                    if kind == flap::FlapKind::Offline
                        && occurrences == aggregate.min_occurrences()
                        && aggregate.min_occurrences() < aggregate.max_occurrences()
                        && aggregate.episodes() == 1
                    {
                        return Err(InboxError::InvalidState);
                    }
                }
                _ => return Err(InboxError::InvalidState),
            }
            // Structurally unwritable metadata: every offline fold raises
            // the count no faster than the interval widens (absorbed
            // offline counters are distinct values inside it, so the
            // count fits the interval's capacity), and a fold only ever
            // stamps the row forward from its anchor — a store could
            // never have written any of these, so the load refuses the
            // file.
            if aggregate.episodes() > aggregate.max_occurrences()
                || aggregate.first_at() > at
                || aggregate.episodes()
                    > aggregate.max_occurrences() - aggregate.min_occurrences() + 1
            {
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
            flap,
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

    /// The bounded reach-episode aggregate, when this row is an episode
    /// row (WI-797).
    pub(super) fn flap(&self) -> Option<&flap::Aggregate> {
        self.flap.as_ref()
    }

    /// The aggregate, mutably, for the fold path's checked counters and
    /// gap closure.
    pub(super) fn flap_mut(&mut self) -> Option<&mut flap::Aggregate> {
        self.flap.as_mut()
    }

    /// The one mutable field: the read flag.
    pub(super) fn mark_read(&mut self, read: bool) {
        self.read = read;
    }

    /// Folds one later same-target reach fact into this episode row: the
    /// row now displays — and dedupes — as the CURRENT state's own event,
    /// stamped at the fold's append time. Only the stored event and stamp
    /// change here; the counters and the read flag are the caller's policy
    /// over the aggregate.
    pub(super) fn absorb_event(&mut self, event: CapturedEvent, at: u64) {
        self.event = event;
        self.at = at;
    }

    /// The accepted render: the record's own factory over this entry's
    /// stored facts and context — the CURRENT state's words for an episode
    /// row — with the bounded episode count joined on top. A load-validated
    /// entry always renders; any refusal is the coded invalid state, never
    /// a default item.
    pub(super) fn render(&self) -> Result<InboxItem, InboxError> {
        let ctx = RenderContext {
            id: self.id(),
            at: self.at,
            read: self.read,
            after_gap: self.after_gap.as_ref(),
            registration: self.registration.as_ref(),
        };
        let mut item = self
            .event
            .render(&ctx)
            .map_err(|_| InboxError::InvalidState)?;
        if let Some(aggregate) = &self.flap {
            flap::overlay(&mut item, aggregate);
        }
        Ok(item)
    }
}

/// The freshly loaded disk state: the monotonic counter, the retained
/// entries in file order and the per-target saved engine observations
/// (WI-803) keyed by their own target. The counter never resets — not at
/// eviction, not at retention, not at an emptied collection — and the
/// observations ride every plain mutation unchanged.
pub(super) struct StoreState {
    pub(super) next_sequence: u64,
    pub(super) entries: Vec<Entry>,
    pub(super) observations: BTreeMap<String, SavedObservation>,
}

impl StoreState {
    /// The entries' ORIGINAL private texts, encoded whole for the file.
    pub(super) fn entry_texts(&self) -> Result<Vec<String>, InboxError> {
        self.entries.iter().map(entry_codec::encode_entry).collect()
    }
}

/// The target's retained episode row that already absorbed a fact with
/// this occurrence counter — regardless of that row's open flag or
/// window. Genuine absorbed membership decides: the counter must sit
/// INSIDE a retained row's absorbed interval; a counter below every
/// retained interval belongs to a DEPARTED (evicted or expired) episode
/// and re-enters as genuinely new, like departed plain identities. Rows
/// ascend by interval, so the first retained row of the target containing
/// the counter is the row that absorbed it, and the fact replays as its
/// no-op duplicate. The known map answers only each row's CURRENT stored
/// event; the interval answers the whole absorbed range. The producer
/// appends every emitted fact, so one generation's absorbed counters are
/// a contiguous run; a within-interval counter never appended cannot
/// arise from the real wiring.
pub(super) fn retained_replay_index(
    entries: &[Entry],
    identity: &EventIdentity,
    occurrences: u64,
) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .find(|(_, entry)| {
            entry.identity().target() == identity.target()
                && entry
                    .flap()
                    .is_some_and(|aggregate| aggregate.contains(occurrences))
        })
        .map(|(index, _)| index)
}

/// The target's open episode row to fold into: the newest retained row
/// with an OPEN aggregate for exactly this target whose window still
/// holds at `now_ms`. Only offline facts open episodes, so a match is
/// always an offline-anchored row.
pub(super) fn episode_index(
    entries: &[Entry],
    identity: &EventIdentity,
    now_ms: u64,
) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.identity().target() == identity.target()
                && entry
                    .flap()
                    .is_some_and(|aggregate| aggregate.is_open() && aggregate.in_window(now_ms))
        })
        .max_by_key(|(_, entry)| entry.sequence())
        .map(|(index, _)| index)
}

/// Closes every open episode of one target — the observation-gap rule —
/// answering whether anything changed. The gap row itself is the caller's
/// ordinary insert; this only ends the folding.
pub(super) fn close_target(entries: &mut [Entry], target: &str) -> bool {
    let mut closed = false;
    for entry in entries {
        if entry.identity().target() != target {
            continue;
        }
        if let Some(aggregate) = entry.flap_mut() {
            if aggregate.is_open() {
                aggregate.close();
                closed = true;
            }
        }
    }
    closed
}

/// Hydrates the strict loaded state from the file's ORIGINAL entry texts
/// and decoded observation frames: each entry decodes wholly, every
/// sequence is positive, unique and within the counter, every identity is
/// unique, and the observations pass the state leaf's own whole-map rules —
/// anything else is the coded invalid state, never a default or a partial
/// store.
pub(super) fn hydrate(
    next_sequence: u64,
    texts: &[String],
    observations: Vec<SavedObservation>,
) -> Result<StoreState, InboxError> {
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
        observations: observation_state::hydrate(observations)?,
    })
}
