// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's injected-time bridge (WI-712) pinned on chrono's actual types: the
//! app-owned `time.rs`, compiled in here by `#[path]` (the same seam the other
//! notifier tests use), must produce exactly what Core's own `rollup::age_secs`
//! produces at the same instant, and must compare RFC 3339 stamps as instants,
//! equal offsets stay equal, tiny fractions order, nothing sorts as text. Every
//! input is an owned string or an explicit `u64` epoch; nothing here reads a wall
//! clock, the environment, or the disk, and nothing sleeps.

use std::cmp::Ordering;

use chrono::DateTime;

use apprafter_core::fixtures::report::{fixed_now, FIXED_EPOCH_MS};
use apprafter_core::rollup::{age_secs as core_age_secs, PROBLEM_HORIZON_SECS};

#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use time::{age_secs_at, compare_stamps, utc_at};

#[test]
fn utc_at_is_chrono_at_the_fixture_epoch() {
    assert_eq!(utc_at(FIXED_EPOCH_MS), Some(fixed_now()));
}

#[test]
fn epoch_zero_is_a_valid_moment() {
    let epoch = utc_at(0).expect("epoch 0 converts and is a real moment");
    assert_eq!(epoch, DateTime::from_timestamp_millis(0).expect("real"));
    assert_eq!(age_secs_at("1970-01-01T00:00:00Z", 0), Some(0));
}

#[test]
fn epochs_outside_i64_or_the_calendar_are_none() {
    assert_eq!(utc_at(u64::MAX), None, "u64::MAX does not convert to i64");
    assert_eq!(
        utc_at(i64::MAX as u64),
        None,
        "i64::MAX milliseconds is far past chrono's calendar"
    );
}

#[test]
fn age_secs_at_matches_core_at_the_fixed_now() {
    let epoch_ms =
        u64::try_from(fixed_now().timestamp_millis()).expect("the fixture epoch fits u64");
    // A past UTC stamp, the same instant written with an offset, the same with a
    // fraction, and a future stamp: each must age exactly as Core ages it.
    let utc = "2023-01-01T00:00:00Z";
    let offset = "2023-01-01T02:00:00+02:00";
    let fraction = "2023-01-01T00:00:00.250Z";
    let future = "2024-06-01T00:00:00Z";
    for stamp in [utc, offset, fraction, future] {
        assert_eq!(
            age_secs_at(stamp, epoch_ms),
            core_age_secs(stamp, fixed_now()),
            "the bridge must be Core's own age for {stamp}"
        );
    }
    let utc_age = age_secs_at(utc, epoch_ms).expect("a valid stamp ages");
    let offset_age = age_secs_at(offset, epoch_ms).expect("a valid stamp ages");
    assert_eq!(utc_age, offset_age, "equal instants age equally");
    let future_age = age_secs_at(future, epoch_ms).expect("a valid stamp ages");
    assert!(
        future_age < 0,
        "a future stamp ages negatively, got {future_age}"
    );
}

#[test]
fn an_invalid_stamp_is_none() {
    assert_eq!(age_secs_at("", FIXED_EPOCH_MS), None);
    assert_eq!(age_secs_at("not-a-timestamp", FIXED_EPOCH_MS), None);
    assert_eq!(age_secs_at("2023-13-40T25:00:00Z", FIXED_EPOCH_MS), None);
}

#[test]
fn the_day_old_boundary_is_core_s_own_floor() {
    let stamp = "2026-10-16T12:00:00Z";
    let stamp_ms = u64::try_from(
        DateTime::parse_from_rfc3339(stamp)
            .expect("the fixture stamp parses")
            .timestamp_millis(),
    )
    .expect("the fixture stamp epoch fits u64");
    let horizon_ms = u64::try_from(PROBLEM_HORIZON_SECS).expect("the horizon fits u64") * 1_000;
    // Exactly one horizon old: Core's age is the horizon itself.
    assert_eq!(
        age_secs_at(stamp, stamp_ms + horizon_ms),
        Some(PROBLEM_HORIZON_SECS)
    );
    // 999 ms later the sub-second remainder floors away: still the horizon.
    assert_eq!(
        age_secs_at(stamp, stamp_ms + horizon_ms + 999),
        Some(PROBLEM_HORIZON_SECS)
    );
    // A full second later: exactly one second past the horizon.
    assert_eq!(
        age_secs_at(stamp, stamp_ms + horizon_ms + 1_000),
        Some(PROBLEM_HORIZON_SECS + 1)
    );
    // Each of those answers is Core's own, recomputed through its `age_secs` at the
    // very instant the bridge derived from the epoch: a pinned equality, not a new
    // policy of this module's.
    for delta_ms in [horizon_ms, horizon_ms + 999, horizon_ms + 1_000] {
        let at = utc_at(stamp_ms + delta_ms).expect("inside the calendar");
        assert_eq!(
            age_secs_at(stamp, stamp_ms + delta_ms),
            core_age_secs(stamp, at),
            "the bridge must be Core's own age at the boundary"
        );
    }
}

#[test]
fn equal_instants_in_different_offsets_compare_equal() {
    assert_eq!(
        compare_stamps("2026-10-16T12:00:00+02:00", "2026-10-16T10:00:00Z"),
        Some(Ordering::Equal),
    );
    assert_eq!(
        compare_stamps(
            "2026-10-16T12:00:00.000+02:00",
            "2026-10-16T10:00:00.000000Z"
        ),
        Some(Ordering::Equal),
    );
}

#[test]
fn stamps_compare_as_instants_not_as_text() {
    // `12:00:00+02:00` is `10:00:00Z`, an instant BEFORE `10:00:01Z`, though the
    // text itself sorts after it.
    assert_eq!(
        compare_stamps("2026-10-16T12:00:00+02:00", "2026-10-16T10:00:01Z"),
        Some(Ordering::Less),
    );
    assert_eq!(
        compare_stamps("2026-10-16T10:00:01Z", "2026-10-16T12:00:00+02:00"),
        Some(Ordering::Greater),
    );
    // One nanosecond apart, inside the same second: no precision lost, no seconds
    // quantization collapsing the pair.
    assert_eq!(
        compare_stamps("2026-10-16T10:00:00Z", "2026-10-16T10:00:00.000000001Z"),
        Some(Ordering::Less),
    );
    assert_eq!(
        compare_stamps(
            "2026-10-16T10:00:00.000000900Z",
            "2026-10-16T10:00:00.000001Z"
        ),
        Some(Ordering::Less),
        "900 ns is still strictly before 1 microsecond"
    );
}

#[test]
fn an_invalid_side_compares_to_nothing() {
    assert_eq!(compare_stamps("nope", "2026-10-16T10:00:00Z"), None);
    assert_eq!(compare_stamps("2026-10-16T10:00:00Z", "nope"), None);
    assert_eq!(compare_stamps("nope", "also-nope"), None);
}
