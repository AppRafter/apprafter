// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The saved Inbox's bounded reach-flap folding (WI-797, owner policy
//! NOTE1216): the two reach fact kinds an actual tracker emits —
//! [`InboxKind::Offline`] and [`InboxKind::BackOnline`] — no longer each
//! persist their own row. The FIRST offline of an episode opens ONE
//! persisted aggregate row, anchored at that offline's own append stamp,
//! and every later same-target reach fact within the FIXED ten-minute
//! window folds into it: an offline adds one to the offline-episode count
//! and resets the row to unread, a back-online updates only the current
//! state (it never re-unreads and never marks read), and the row's stored
//! event and stamp become the folded fact's own, so the accepted render
//! always speaks the CURRENT state's own words and retention follows the
//! row's latest activity. The initial offline still persists immediately —
//! nothing waits for a recovery, and a lone offline (one episode, never
//! recovered) renders exactly the plain words it always did.
//!
//! Two facts never fold into one row: an observation gap — a historical
//! [`InboxKind::Gap`] row for the target closes every open episode of
//! that target, so the first post-gap offline starts a new row — and the
//! window boundary: at [`WINDOW_MS`] or more since the anchor the episode
//! no longer matches, and the next offline opens a new row (a back-online
//! with no open episode stays a plain row; only an offline anchors one).
//! Targets are matched exactly, so different targets never combine.
//!
//! Replay safety rides the accepted typed identities: a fact whose full
//! identity equals a retained row's is the existing dedupe; a fact whose
//! occurrence counter sits INSIDE any retained episode's absorbed interval
//! is that episode's OWN bookkeeping replay (each generation's absorbed
//! counters are a contiguous run, so the oldest retained row whose
//! interval contains the counter is the row that absorbed it) — a no-op:
//! never a count, a re-unread or a fresh row, open, window-expired,
//! gap-closed or superseded alike, across restarts and published-but-
//! errored durable replaces, because the whole aggregate persists with
//! the row. A counter BELOW every retained interval belongs to a departed
//! (evicted or expired) episode and re-enters as genuinely new, like
//! departed plain identities. After a tracker generation resets, a fresh
//! counter can coincide with an absorbed one: the same-identity dedupe
//! retained rows already answer, not a new rule.
//!
//! The metadata is bounded: five scalars per row regardless of how many
//! facts fold. Counter arithmetic is checked — an episode-count overflow
//! refuses the whole batch as the coded invalid state, and a loaded
//! aggregate with a zero counter or inverted interval refuses the load —
//! never a panic, a wrap or a lossy cast. No clock, file, store or OS
//! fact lives here: every function answers on plain values handed to it.

use apprafter_desktop_ipc::{InboxItem, InboxKind};

use super::super::identity::{EventIdentity, Subject};
use super::model::Entry;

/// The fixed folding window: ten minutes in milliseconds, anchored at the
/// episode's FIRST offline stamp; an event at or past it starts a new row.
pub(super) const WINDOW_MS: u64 = 10 * 60 * 1000;

/// Which reach fact kind a folding event carries: the offline half counts
/// episodes and re-unreads, the back-online half only moves the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlapKind {
    /// A confirmed [`InboxKind::Offline`] fact.
    Offline,
    /// A confirmed [`InboxKind::BackOnline`] fact.
    BackOnline,
}

/// The episode-count overflow: the aggregate is bounded, and a count that
/// cannot advance refuses instead of wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EpisodeOverflow;

/// One persisted episode's aggregate: the anchor stamp, the offline
/// episode count, the ABSORBED OCCURRENCE INTERVAL of the folded facts,
/// and the open flag an observation gap clears — fixed size regardless of
/// flap count. The interval, not a lone upper bound, answers replay
/// membership: a counter inside a retained row's interval was absorbed by
/// THAT row; a counter below a newer row's interval belongs to a departed
/// (evicted or expired) episode and re-enters as genuinely new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Aggregate {
    /// The FIRST offline's append stamp: the window's anchor.
    first_at: u64,
    /// Offline episodes folded so far (the opening offline included).
    episodes: u64,
    /// The lowest absorbed occurrence counter.
    min: u64,
    /// The highest absorbed occurrence counter.
    max: u64,
    /// Open until a same-target observation gap closes the episode.
    open: bool,
}

impl Aggregate {
    /// The aggregate of a newly opened episode: one offline episode, the
    /// opening fact's counter as the whole interval, anchored at its stamp.
    pub(super) fn open(first_offline_at: u64, occurrences: u64) -> Self {
        Self {
            first_at: first_offline_at,
            episodes: 1,
            min: occurrences,
            max: occurrences,
            open: true,
        }
    }

    /// Restores one loaded aggregate, refusing unwritable counters — zero
    /// episodes, zero bounds, an inverted interval — as `None`.
    pub(super) fn restore(
        first_at: u64,
        episodes: u64,
        min: u64,
        max: u64,
        open: bool,
    ) -> Option<Self> {
        if episodes == 0 || min == 0 || max == 0 || min > max {
            return None;
        }
        Some(Self {
            first_at,
            episodes,
            min,
            max,
            open,
        })
    }

    /// The offline episode count the row displays.
    pub(super) fn episodes(&self) -> u64 {
        self.episodes
    }

    /// The lowest absorbed occurrence counter.
    pub(super) fn min_occurrences(&self) -> u64 {
        self.min
    }

    /// The highest absorbed occurrence counter.
    pub(super) fn max_occurrences(&self) -> u64 {
        self.max
    }

    /// The window's anchor: the first offline's append stamp.
    pub(super) fn first_at(&self) -> u64 {
        self.first_at
    }

    /// Whether the episode still folds (an observation gap closes it).
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Closes the episode: an observation gap ended the folding.
    pub(super) fn close(&mut self) {
        self.open = false;
    }

    /// Whether this row's episode already absorbed a fact with exactly
    /// this occurrence counter: genuine absorbed membership.
    pub(super) fn contains(&self, occurrences: u64) -> bool {
        self.min <= occurrences && occurrences <= self.max
    }

    /// Folds one fresh reach fact into the aggregate: an offline adds one
    /// checked episode and asks the row to re-unread, a back-online leaves
    /// count and read flag alone; both widen the interval. The caller has
    /// filtered replays, so the counter sits outside the interval. Overflow
    /// refuses with the state untouched.
    pub(super) fn absorb(
        &mut self,
        kind: FlapKind,
        occurrences: u64,
    ) -> Result<bool, EpisodeOverflow> {
        let re_unread = kind == FlapKind::Offline;
        if re_unread {
            self.episodes = self.episodes.checked_add(1).ok_or(EpisodeOverflow)?;
        }
        if occurrences < self.min {
            self.min = occurrences;
        }
        if occurrences > self.max {
            self.max = occurrences;
        }
        Ok(re_unread)
    }

    /// Whether the episode still folds an event stamped `now_ms`: open,
    /// and within the fixed window of the anchor. A backwards clock
    /// (`now_ms` before the anchor) is outside the window — checked, never
    /// overflowed.
    pub(super) fn in_window(&self, now_ms: u64) -> bool {
        matches!(
            now_ms.checked_sub(self.first_at),
            Some(age) if age < WINDOW_MS
        )
    }
}

/// Whether a fresh counter — outside every retained interval — is
/// nonetheless OLDER than the target's surviving range: below the lower
/// edge of any retained interval. Such a fact is a departed (evicted or
/// expired) episode's historical re-entry: it must not fold into the
/// surviving episode and must not open a new aggregate that would steal
/// subsequent fresh events into a stale group — it inserts as its own
/// standalone plain row. With no retained intervals at all, nothing is
/// older: the first offline opens normally.
pub(super) fn older_than_range(
    entries: &[Entry],
    identity: &EventIdentity,
    occurrences: u64,
) -> bool {
    entries
        .iter()
        .filter(|entry| entry.identity().target() == identity.target())
        .filter_map(|entry| entry.flap())
        .any(|aggregate| aggregate.min_occurrences() > occurrences)
}

/// Classifies one event identity as a folding reach fact: the two reach
/// kinds and their occurrence counter — any other kind, or a reach kind
/// without the counter subject, is not a folding fact.
pub(super) fn classify(identity: &EventIdentity) -> Option<(FlapKind, u64)> {
    let kind = match identity.kind() {
        InboxKind::Offline => FlapKind::Offline,
        InboxKind::BackOnline => FlapKind::BackOnline,
        _ => return None,
    };
    match identity.subject() {
        Subject::OccurrenceCounter { occurrences } => Some((kind, *occurrences)),
        _ => None,
    }
}

/// The count line an episode row carries on top of its current state's own
/// accepted words. A lone offline that never recovered keeps the exact
/// plain words it always had — the overlay speaks only when more happened:
/// a second episode, or a recovery. The line joins the body the way the
/// accepted found-after wording does: its own line, or the whole body when
/// the state's words named none.
pub(super) fn overlay(item: &mut InboxItem, aggregate: &Aggregate) {
    if aggregate.episodes == 1 && item.kind != InboxKind::BackOnline {
        return;
    }
    let line = if aggregate.episodes == 1 {
        "1 offline episode.".to_string()
    } else {
        format!("{} offline episodes.", aggregate.episodes)
    };
    if item.body.is_empty() {
        item.body = line;
    } else {
        item.body.push('\n');
        item.body.push_str(&line);
    }
}
