// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The cutoff ledger and its single-flight runner (WI-987, supervisor
//! cutoff cf10b32d): the arithmetic that makes the lock's withdrawal cover
//! EVERY issued approval notice, not the last N. The insight is that the
//! adapter's ids are minted from one checked monotonic counter, so
//! issuance needs no per-id list at all: everything issued since the last
//! cutoff is one inclusive interval. At a lock the ledger cuts
//! (first-uncut … last-issued) into its pending work — under the same
//! guard as the click routes' synchronous death — and a later lock
//! episode cuts the next interval; a show issued after a cut mints a
//! fresh id beyond it and can never enter it.
//!
//! One runner at a time drains the pending intervals in bounded batches,
//! OUTSIDE every guard: a cut that lands while a runner is alive (or its
//! job is held, as the owned fixtures hold it) coalesces into the same
//! pending work and spawns nothing. Retired-on-error ids leave holes in an
//! interval — their close is a harmless no-op, for the plugin tracks only
//! what it registered. The batch bound is what keeps a long interval from
//! becoming one huge ask; coverage is exact either way.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::VecDeque;

/// How many ids one close ask carries at most: bounded batches, never one
/// unbounded call.
pub const BATCH: usize = 64;

/// One inclusive range of issued ids still to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Interval {
    lo: i32,
    hi: i32,
}

impl Interval {
    /// The ids of this interval's next bounded batch, the remainder (if
    /// any) kept in front: exact coverage in `BATCH`-sized asks.
    pub(crate) fn take_batch(pending: &mut VecDeque<Self>, batch: usize) -> Option<Vec<i32>> {
        let first = pending.front_mut()?;
        let hi = first.hi;
        let end = first.lo.saturating_add(batch as i32 - 1).min(hi);
        let ids = (first.lo..=end).collect::<Vec<_>>();
        if end == hi {
            pending.pop_front();
        } else {
            first.lo = end + 1;
        }
        Some(ids)
    }
}

/// The ledger, held under the adapter's ONE guard beside the click
/// routes: issuance bookkeeping, the pending intervals and the
/// single-flight flag.
#[derive(Default)]
pub(crate) struct CutoffLedger {
    /// The lowest id issued since the last cut (`None`: nothing
    /// outstanding).
    first_uncut: Option<i32>,
    /// The highest id ever issued (the counter is monotonic; 0 before any).
    last_issued: i32,
    pending: VecDeque<Interval>,
    /// A runner job is live (or held): later cuts coalesce into its
    /// pending work instead of spawning another.
    running: bool,
}

impl CutoffLedger {
    /// One id issued (reserved before its show, WI-987). Monotonic ids
    /// make this two integers; a retired-on-error id leaves a hole that a
    /// later close answers with a no-op.
    pub(crate) fn issued(&mut self, id: i32) {
        if self.first_uncut.is_none() {
            self.first_uncut = Some(id);
        }
        self.last_issued = self.last_issued.max(id);
    }

    /// The highest id ever issued — a fresh reservation's collision check.
    pub(crate) fn last_issued(&self) -> i32 {
        self.last_issued
    }

    /// The lock's cut: every id issued since the last cut goes to the
    /// pending work. Answers whether a runner job must be started now —
    /// exactly when this cut created work and no runner is live.
    pub(crate) fn cut(&mut self) -> bool {
        if let Some(lo) = self.first_uncut.take() {
            self.pending.push_back(Interval {
                lo,
                hi: self.last_issued,
            });
        }
        if self.pending.is_empty() {
            return false;
        }
        if self.running {
            return false;
        }
        self.running = true;
        true
    }

    /// The runner's next bounded batch, `None` when the pending work is
    /// drained.
    pub(crate) fn take_batch(&mut self, batch: usize) -> Option<Vec<i32>> {
        Interval::take_batch(&mut self.pending, batch)
    }

    /// The runner's exit check: only a genuinely empty ledger ends a
    /// runner (and clears the flag a later cut reads); work that landed
    /// since the last take keeps it alive.
    pub(crate) fn runner_idle(&mut self) -> bool {
        if self.pending.is_empty() {
            self.running = false;
            true
        } else {
            false
        }
    }

    /// How many ids are pending right now (the fixtures' assertion seam).
    #[cfg(test)]
    pub(crate) fn pending_len(&self) -> usize {
        self.pending
            .iter()
            .map(|span| (span.hi - span.lo + 1) as usize)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{CutoffLedger, BATCH};

    /// The cut covers EVERY id issued since the last cut — not the last
    /// 32: forty reservations cut into one 40-id interval, holes included.
    #[test]
    fn a_cut_covers_every_issued_id_not_the_last_32() {
        let mut ledger = CutoffLedger::default();
        for id in 1..=40 {
            ledger.issued(id);
        }
        assert!(ledger.cut(), "the first cut with work starts a runner");
        assert_eq!(ledger.pending_len(), 40, ">32 outstanding ids covered");
        assert!(!ledger.cut(), "a cut with nothing outstanding starts none");
    }

    /// Later lock episodes cut their own intervals; a cut while a runner
    /// is live coalesces (no second runner), and the runner drains both.
    #[test]
    fn later_episodes_cut_their_own_intervals_and_coalesce_while_a_runner_is_live() {
        let mut ledger = CutoffLedger::default();
        for id in 1..=2 {
            ledger.issued(id);
        }
        assert!(ledger.cut());
        for id in 3..=5 {
            ledger.issued(id);
        }
        assert!(!ledger.cut(), "the live runner coalesces the later episode");
        assert_eq!(ledger.pending_len(), 5, "both intervals drain together");
        assert_eq!(
            ledger.take_batch(BATCH),
            Some(vec![1, 2]),
            "one interval per batch"
        );
        assert_eq!(ledger.take_batch(BATCH), Some(vec![3, 4, 5]));
        assert_eq!(ledger.take_batch(BATCH), None);
        assert!(ledger.runner_idle(), "the drained runner exits");
        for id in 6..=7 {
            ledger.issued(id);
        }
        assert!(
            ledger.cut(),
            "a cut after the runner ended starts a new one"
        );
    }

    /// Bounded batches: an interval longer than `BATCH` drains in exact,
    /// non-overlapping, `BATCH`-bounded asks until it is covered.
    #[test]
    fn batches_are_bounded_and_cover_the_interval_exactly() {
        let mut ledger = CutoffLedger::default();
        for id in 1..=200 {
            ledger.issued(id);
        }
        assert!(ledger.cut());
        let mut seen = Vec::new();
        while let Some(batch) = ledger.take_batch(BATCH) {
            assert!(batch.len() <= BATCH, "no ask exceeds the bound");
            seen.extend(batch);
        }
        assert_eq!(seen, (1..=200).collect::<Vec<_>>(), "exact coverage");
        assert!(ledger.runner_idle());
    }

    /// A retired or never-issued id inside a cut's span is a hole the
    /// close rides over: the interval is the issuance RANGE, the plugin
    /// no-ops what it never tracked, and no per-id bookkeeping is needed.
    #[test]
    fn holes_inside_a_cut_are_harmless_noops() {
        let mut ledger = CutoffLedger::default();
        ledger.issued(1);
        ledger.issued(2);
        ledger.issued(4);
        assert!(ledger.cut());
        assert_eq!(
            ledger.take_batch(BATCH),
            Some(vec![1, 2, 3, 4]),
            "the hole rides along; the plugin no-ops it"
        );
    }
}
