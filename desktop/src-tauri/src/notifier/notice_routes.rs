// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The bounded click association, extracted once (WI-990): the ONE table
//! every native approval-notice route shares — WI-988's Windows route and
//! WI-990's macOS route both earn their tracked shows the same way: action
//! handling registered BEFORE any show, then one app-issued id → one target,
//! consumed ON USE at the click. Neutrally named (`notice_routes`, beside
//! the routes it serves) and free of every platform fact: no plugin name
//! here (`tests/plugin_guard.rs`), no OS type, pure memory.
//!
//! The Windows route keeps its own public path to it
//! (`windows_notice::tracked::Tracked`, a re-export — its interface is
//! unchanged); the macOS route uses this path directly. A route-specific
//! copy would drift; one table cannot.

use std::collections::{HashMap, VecDeque};

/// How many issued identities the association holds at most: an old,
/// unclicked notice's association is stale by definition, and the bound is
/// what keeps a long session's table honest. One bound, one eviction rule:
/// the oldest still-tracked identity out first.
const MAX_TRACKED: usize = 32;

/// The app-issued identity's one association: the local ids a route issued
/// at show time, each mapped to the one target the notice was issued for.
/// Insert-only at show, consumed ON USE at the click (a duplicate signal for
/// one notice cannot navigate twice), the oldest out first at the bound.
/// Never derived from the notice's own words.
#[derive(Default)]
pub struct Tracked {
    order: VecDeque<i32>,
    by_id: HashMap<i32, String>,
}

impl Tracked {
    /// One issued identity in. A duplicate id cannot overwrite an earlier
    /// association (each issued id maps exactly once — the first mapping
    /// stands; a second show with a spent id is a bug this refuses to
    /// paper over). At the bound the oldest still-tracked identity goes
    /// out first.
    pub fn track(&mut self, id: i32, target: &str) {
        if self.by_id.contains_key(&id) {
            return;
        }
        while self.by_id.len() >= MAX_TRACKED {
            let Some(evicted) = self.pop_oldest() else {
                break;
            };
            self.by_id.remove(&evicted);
        }
        self.order.push_back(id);
        self.by_id.insert(id, target.to_owned());
    }

    /// The oldest id in line, keeping the line honest: ids already
    /// consumed are skipped and dropped from it.
    fn pop_oldest(&mut self) -> Option<i32> {
        while let Some(id) = self.order.pop_front() {
            if self.by_id.contains_key(&id) {
                return Some(id);
            }
        }
        None
    }

    /// Consume ON USE: the one target the id was issued for, and from
    /// here on nothing — a duplicate or replayed signal for the same id
    /// finds no association and cannot navigate.
    pub fn consume(&mut self, id: i32) -> Option<String> {
        let target = self.by_id.remove(&id)?;
        self.order.retain(|&seen| seen != id);
        Some(target)
    }

    /// How many identities the association holds now.
    #[cfg(test)]
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }
}

#[cfg(test)]
mod tests {
    use super::Tracked;

    /// The association is bounded: past the cap the oldest goes, and an
    /// evicted identity's click finds nothing.
    #[test]
    fn the_association_is_bounded_and_evicts_the_oldest() {
        let mut held = Tracked::default();
        for n in 0..32 {
            held.track(n, &format!("target-{n}"));
        }
        assert_eq!(held.len(), 32);
        held.track(32, "target-32");
        assert_eq!(held.len(), 32, "one came out for one went in");
        assert!(held.consume(0).is_none(), "the oldest identity is gone");
        assert_eq!(held.consume(32).as_deref(), Some("target-32"));
    }

    /// Consume on use: the first click navigates, a duplicate finds
    /// nothing, and the freed slot lets the next identity in.
    #[test]
    fn an_identity_is_consumed_once() {
        let mut held = Tracked::default();
        held.track(7, "prod");
        assert_eq!(held.consume(7).as_deref(), Some("prod"));
        assert_eq!(held.consume(7), None, "the duplicate cannot navigate");
        held.track(8, "stage");
        assert_eq!(held.len(), 1);
        assert_eq!(held.consume(8).as_deref(), Some("stage"));
    }

    /// A duplicate show for a spent id cannot overwrite the first mapping:
    /// the first association stands and consumes once.
    #[test]
    fn a_duplicate_show_cannot_remap_a_spent_id() {
        let mut held = Tracked::default();
        held.track(7, "prod");
        held.track(7, "stage");
        assert_eq!(held.len(), 1, "no second association");
        assert_eq!(held.consume(7).as_deref(), Some("prod"));
        assert_eq!(held.consume(7), None);
    }

    /// The eviction line skips ids already consumed, so a consumed id
    /// never masks an older tracked one.
    #[test]
    fn the_eviction_skips_consumed_ids() {
        let mut held = Tracked::default();
        for n in 0..31 {
            held.track(n, &format!("target-{n}"));
        }
        assert!(held.consume(0).is_some(), "the first is consumed");
        held.track(31, "target-31");
        assert_eq!(held.len(), 31, "no eviction yet: the cap is not reached");
        held.track(32, "target-32");
        assert_eq!(held.len(), 32);
        assert_eq!(
            held.consume(1).as_deref(),
            Some("target-1"),
            "1 was the oldest tracked"
        );
        assert!(held.consume(0).is_none());
    }
}
