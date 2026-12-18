// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Inbox's pure collection policy (WI-791), Rust-owned and new: the
//! thirty-day retention window, the 2000-entry cap with its keep
//! priority, and the display order. No Core health, Unknown or staleness
//! logic is copied or reclassified, and no clock, file or counter lives
//! here — every function takes the loaded entries and the caller's
//! injected `now_ms` and answers on plain values.
//!
//! Retention is a CHECKED age: a future entry under a backwards clock is
//! retained, never overflowed, clamped or stamped with a negative age. At
//! the cap the collection keeps: read entries go first (oldest `at`, then
//! oldest sequence), then ordinary unread entries oldest, and unread
//! Approval/BackupFailed rows last of all — the user's unread critical
//! rows outlive their ordinary neighbours. The counter is none of this
//! policy's business: eviction and expiry never reset it.

use apprafter_desktop_ipc::InboxKind;

use super::model::Entry;

/// The retention duration: thirty days in milliseconds. An entry whose
/// checked age has REACHED it expires.
pub(super) const RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// The hard collection cap: two thousand retained entries.
pub(super) const CAP: usize = 2000;

/// Drops entries whose age has reached [`RETENTION_MS`], answering whether
/// anything changed. `now.checked_sub(at)` is checked: `None` names a
/// future entry under a backwards clock, which is retained.
pub(super) fn prune_expired(entries: &mut Vec<Entry>, now_ms: u64) -> bool {
    let before = entries.len();
    entries.retain(|entry| match now_ms.checked_sub(entry.at()) {
        Some(age) => age < RETENTION_MS,
        None => true,
    });
    entries.len() != before
}

/// Evicts exactly one entry once the collection is over [`CAP`], by the
/// keep priority: read rows first (oldest `at`, then sequence), then
/// ordinary unread rows oldest, then unread Approval/BackupFailed rows
/// oldest. Answers the evicted entry, or `None` while the collection
/// fits; the caller alone decides what the eviction means for its batch
/// outcomes.
pub(super) fn evict_one(entries: &mut Vec<Entry>) -> Option<Entry> {
    if entries.len() <= CAP {
        return None;
    }
    let rank = |entry: &Entry| -> (u8, u64, u64) {
        let class = match (entry.read(), entry.kind()) {
            (true, _) => 0,
            (false, InboxKind::Approval) | (false, InboxKind::BackupFailed) => 2,
            (false, _) => 1,
        };
        (class, entry.at(), entry.sequence())
    };
    let index = entries
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| rank(entry))
        .map(|(index, _)| index)
        .expect("a collection over the cap has an entry");
    Some(entries.remove(index))
}

/// The display order: newest appended stamp first, ties broken by the
/// newer sequence. The caller's stored order is never mutated by a read.
pub(super) fn sort_newest_first(entries: &mut [Entry]) {
    entries.sort_by_key(|entry| std::cmp::Reverse((entry.at(), entry.sequence())));
}
