// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's time bridge (WI-712): the seam between an explicitly injected epoch
//! and the time semantics Core already owns. Every clock reading enters as a `u64`
//! millisecond epoch the caller passes in, never a wall clock, never the
//! environment, never the disk, and every rule about stamps (parsing, the 24 h
//! horizon, whole-second flooring) stays where Core wrote it. These helpers only
//! convert and compare; they decide no event, infer no `found_at`, and normalize no
//! persisted occurrence mark.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};

use apprafter_core::rollup::age_secs;

/// The instant `epoch_ms` names, as the UTC type [`age_secs`] takes.
///
/// `None` when the epoch cannot be an instant at all: a millisecond count past
/// `i64`'s reach, or one so large chrono's calendar ends before it. There is no
/// clamping and no substitute moment: an undateable epoch stays undateable.
pub fn utc_at(epoch_ms: u64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(i64::try_from(epoch_ms).ok()?)
}

/// Core's own age of `stamp` at the instant `epoch_ms` names, in whole seconds.
///
/// [`age_secs`] keeps the parsing, the flooring and the sign (a future stamp ages
/// negatively); this seam only supplies the `now`, so the notifier can never grow a
/// second opinion about what an RFC 3339 stamp means. `None` when the stamp will not
/// parse or the epoch names no instant.
pub fn age_secs_at(stamp: &str, epoch_ms: u64) -> Option<i64> {
    age_secs(stamp, utc_at(epoch_ms)?)
}

/// The ordering of two RFC 3339 stamps as instants, not as text.
///
/// Parsed with the same `parse_from_rfc3339` API Core ages stamps with, so offsets
/// that name the same moment compare equal and fractions inside one second stay
/// distinct, no lexicographic sort, no seconds quantization. `None` when either
/// side will not parse; an undateable stamp has no place in the order.
pub fn compare_stamps(left: &str, right: &str) -> Option<Ordering> {
    let left = DateTime::parse_from_rfc3339(left).ok()?;
    let right = DateTime::parse_from_rfc3339(right).ok()?;
    Some(left.with_timezone(&Utc).cmp(&right.with_timezone(&Utc)))
}
