// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The pure gap cursor leaf (WI-730), pinned from outside the app crate: a
//! private child of [`gaps`] owns one target's actual-check bookkeeping — the
//! last actually recorded check stamp, the current effective own cadence and
//! at most one immutably captured [`CapturedCause`] — and hands every real
//! check to the frozen [`close_gap`]. Every stamp, cadence and cause here is
//! synthetic declared input to the real cursor and helper: nothing is a
//! running notifier, a live hook, a file, a restart or a persistence proof
//! (the checkpoint codec and FS restart are WI-731's and WI-725's).
//!
//! Pinned rules: the cursor starts with no last check (`None`, never an
//! invented epoch-zero `Some(0)`); the first ever actual check — `0` included
//! — is an initial baseline, not a gap, even with a cause already captured;
//! the first captured cause wins and any further capture attempt is an exact
//! no-op until an actual successful check consumes it; no present-day file
//! mode or new capture can rewrite a historical cause; a recorded actual
//! check — gap or no gap — advances the last stamp, stores the incoming
//! effective cadence and clears the cause, while any structured error leaves
//! all four fields untouched; the target guard is exact and precedes every
//! other error; the strict 3× threshold, the `u128` overflow behaviour and
//! every error variant are the frozen helper's own, never recomputed.

use apprafter_desktop_ipc::{GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;

use gaps::{CapturedCause, GapCursor, GapCursorError, GapError};

/// The standard effective own cadence: 60 s, pinning the strict 3× threshold
/// at 180 000 ms of silence.
const CADENCE: u64 = 60_000;

/// A slower 5-minute effective cadence for dynamic-cadence checks.
const SLOW: u64 = 300_000;

/// A token from declared protected-pause history; the factory trusts input,
/// it does not verify that a real capture hook ran.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

/// A fresh cursor for `target` at the standard cadence.
fn fresh(target: &str) -> GapCursor {
    GapCursor::new(target, CADENCE).expect("the standard cadence is positive")
}

/// Records the first ever actual check — however extreme the stamp — and
/// pins the honest no gap it always is: an initial baseline, never a gap
/// from epoch zero, whatever cause may already be captured.
fn first(cursor: &mut GapCursor, checked_at: u64, cadence_ms: u64) {
    let target = cursor.target().to_string();
    let no_gap = cursor
        .record_check(&target, checked_at, cadence_ms, 0)
        .expect("a first ever check is structured input");
    assert!(
        no_gap.is_none(),
        "a first ever check is an initial baseline"
    );
}

/// The exact wrapped [`GapError`] behind a cursor error.
fn gap_error(why: &str, error: GapCursorError) -> GapError {
    match error {
        GapCursorError::Gap(error) => error,
        other => panic!("{why}: expected a wrapped GapError, got {other:?}"),
    }
}

#[test]
fn new_rejects_zero_cadence_with_the_wrapped_helper_error() {
    let error = GapCursor::new("a", 0).expect_err("zero cadence must be rejected");
    assert!(
        matches!(
            gap_error("zero cadence", error),
            GapError::InvalidCadence { cadence_ms: 0 }
        ),
        "the frozen helper's own structured error, wrapped verbatim"
    );
}

#[test]
fn new_positive_starts_with_an_empty_baseline_not_epoch_zero() {
    let mut cursor = fresh("a");
    let before = format!("{cursor:?}");
    assert!(!cursor.capture_cause(None));
    assert_eq!(
        format!("{cursor:?}"),
        before,
        "empty capture changes no field"
    );
    assert_eq!(cursor.target(), "a");
    assert_eq!(cursor.effective_cadence_ms(), CADENCE);
    assert_eq!(
        cursor.last_checked_at(),
        None,
        "no invented `Some(0)` first check: never observed is `None`"
    );
}

#[test]
fn first_record_at_zero_is_the_baseline_not_a_missing_check() {
    let mut cursor = fresh("a");
    first(&mut cursor, 0, CADENCE);
    assert_eq!(
        cursor.last_checked_at(),
        Some(0),
        "`0` is an actual check stamp, not a missing one"
    );
}

#[test]
fn cause_captured_before_the_first_check_is_no_gap_and_clears() {
    let mut cursor = fresh("a");
    assert!(cursor.capture_cause(Some(locked())), "the slot was empty");
    first(&mut cursor, 2_000, CADENCE);
    // The cause was consumed by the successful check, so a later qualified
    // span can no longer close — the proof the cause actually cleared.
    let error = gap_error(
        "cleared cause",
        cursor
            .record_check("a", 2_000 + 4 * CADENCE, CADENCE, 0)
            .expect_err("the cleared cause must not classify the next long span"),
    );
    assert!(
        matches!(error, GapError::UnclassifiedGap { .. }),
        "expected UnclassifiedGap, got {error:?}"
    );
}

#[test]
fn first_cause_wins_and_other_attempts_are_noops_until_consumed() {
    let mut cursor = fresh("a");
    first(&mut cursor, 2_000, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    let held = format!("{cursor:?}");
    assert!(!cursor.capture_cause(None), "an empty capture is a no-op");
    assert_eq!(format!("{cursor:?}"), held);
    assert!(
        !cursor.capture_cause(Some(CapturedCause::capture_not_running())),
        "an occupied slot is never overwritten"
    );
    assert_eq!(format!("{cursor:?}"), held);
    assert!(
        !cursor.capture_cause(Some(CapturedCause::capture_store_refused())),
        "a new different cause is never swapped in"
    );
    assert_eq!(format!("{cursor:?}"), held);
    let fact = cursor
        .record_check("a", 2_000 + 4 * CADENCE, CADENCE, 9)
        .expect("a qualified span with the captured cause")
        .expect("the first cause still classifies the span");
    assert_eq!(
        fact.gap().reason,
        GapReason::Locked,
        "the historical cause survives every later capture attempt"
    );
    // After an actual successful check consumed the token, the slot is empty.
    assert!(cursor.capture_cause(Some(CapturedCause::capture_not_running())));
}

#[test]
fn all_four_reasons_close_exact_always_read_facts() {
    // A files app lock is not a protected pause: the factory mints no Locked
    // token at all, so the cursor can never be fed that fake cause.
    assert!(CapturedCause::capture_lock_pause(Some(false)).is_none());
    assert!(CapturedCause::capture_lock_pause(None).is_none());
    let causes = [
        CapturedCause::capture_not_running(),
        CapturedCause::capture_store_refused(),
        CapturedCause::capture_target_off(),
        locked(),
    ];
    let expected = [
        GapReason::NotRunning,
        GapReason::StoreRefused,
        GapReason::TargetOff,
        GapReason::Locked,
    ];
    for (case, (cause, reason)) in causes.into_iter().zip(expected).enumerate() {
        let target = format!("t{case}");
        let mut cursor = fresh(&target);
        // The supplied historical pause state is the only Locked path: the
        // token already exists before the check, nothing re-queries a mode.
        assert!(cursor.capture_cause(Some(cause)));
        first(&mut cursor, 1_000, CADENCE);
        assert!(cursor.capture_cause(Some(cause)));
        let checked = if reason == GapReason::StoreRefused {
            1_000 + 3_600_000
        } else {
            1_000 + 4 * CADENCE
        };
        let found_at = if case % 2 == 0 { 0 } else { u64::MAX };
        let fact = cursor
            .record_check(&target, checked, CADENCE, found_at)
            .expect("a real check completion")
            .expect("a qualified span with the captured cause");
        assert_eq!(fact.target(), target);
        assert_eq!(fact.kind(), InboxKind::Gap, "the frozen kind");
        assert_eq!(fact.gap().from, 1_000, "the exact previous check bound");
        assert_eq!(fact.gap().to, checked, "the exact current check bound");
        assert_eq!(fact.gap().reason, reason, "the captured reason verbatim");
        assert_eq!(
            fact.found_at(),
            found_at,
            "the caller's exact value, `0` and `u64::MAX` included"
        );
        assert!(fact.read(), "B39: a gap row is never unread");
    }
}

#[test]
fn strict_boundary_from_fresh_cursor_below_equal_and_plus_one() {
    // A fresh cursor per case: the previous check is the baseline `0`, so
    // each span runs from 0 to `checked`.
    let checked = 3 * CADENCE;
    let mut below = fresh("a");
    first(&mut below, 0, CADENCE);
    assert!(below.capture_cause(Some(locked())));
    let no_gap = below
        .record_check("a", checked - 1, CADENCE, 0)
        .expect("a real check below the threshold");
    assert!(
        no_gap.is_none(),
        "a cause cannot manufacture a gap below the strict threshold"
    );
    assert_eq!(below.last_checked_at(), Some(checked - 1));
    assert!(
        below.capture_cause(Some(locked())),
        "NoGap consumed the held cause"
    );
    let mut equal = fresh("a");
    first(&mut equal, 0, CADENCE);
    assert!(equal.capture_cause(Some(locked())));
    let no_gap = equal
        .record_check("a", checked, CADENCE, 0)
        .expect("a real check at the exact boundary");
    assert!(
        no_gap.is_none(),
        "at the boundary there is still no gap whatever the cause"
    );
    assert_eq!(equal.last_checked_at(), Some(checked));
    assert!(
        equal.capture_cause(Some(locked())),
        "exact-boundary NoGap consumed the cause"
    );
    let mut plus_one = fresh("a");
    first(&mut plus_one, 0, CADENCE);
    let error = gap_error(
        "no cause",
        plus_one
            .record_check("a", checked + 1, CADENCE, 0)
            .expect_err("a qualified span without any captured cause"),
    );
    match error {
        GapError::UnclassifiedGap { from, to } => {
            assert_eq!((from, to), (0, checked + 1), "the actual span bounds");
        }
        other => panic!("expected UnclassifiedGap, got {other:?}"),
    }
    assert!(plus_one.capture_cause(Some(locked())));
    let fact = plus_one
        .record_check("a", checked + 1, CADENCE, 0)
        .expect("the same real check with a supplied real cause")
        .expect("the same span now closes");
    assert_eq!(fact.gap().to, checked + 1);
}

#[test]
fn incoming_cadence_is_judged_and_stored_not_the_old_one() {
    // Created at 60 s but the target's current effective cadence is 5 min:
    // 181 000 ms of silence is judged against 3 × 300 000, no gap, and the
    // cursor's stored cadence becomes the incoming value.
    let mut cursor = fresh("a");
    first(&mut cursor, 1_000, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    let no_gap = cursor
        .record_check("a", 1_000 + 3 * CADENCE + 1, SLOW, 0)
        .expect("a real check at the slower cadence");
    assert!(
        no_gap.is_none(),
        "181 000 ms is no gap at a 5-minute cadence"
    );
    assert_eq!(
        cursor.effective_cadence_ms(),
        SLOW,
        "the incoming value sticks"
    );
    assert_eq!(cursor.last_checked_at(), Some(1_000 + 3 * CADENCE + 1));
    assert!(
        cursor.capture_cause(Some(locked())),
        "slower-cadence NoGap clears the cause"
    );
    // The mirror case: created slow, judged fast — the same silence is a gap
    // against the incoming 60 s cadence, so the incoming value is what the
    // strict helper sees, never the stored one.
    let mut slow = GapCursor::new("a", SLOW).expect("a positive cadence");
    first(&mut slow, 1_000, SLOW);
    assert!(slow.capture_cause(Some(locked())));
    let fact = slow
        .record_check("a", 1_000 + 3 * CADENCE + 1, CADENCE, 0)
        .expect("a real check at the faster cadence")
        .expect("the incoming cadence judges the span, not the stored one");
    assert_eq!(fact.gap().from, 1_000);
}

#[test]
fn structured_errors_are_atomic_and_a_supplied_retry_still_closes() {
    let mut cursor = fresh("a");
    first(&mut cursor, 1_000, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    let before = format!("{cursor:?}");
    let error = gap_error(
        "zero cadence",
        cursor
            .record_check("a", 2_000, 0, 0)
            .expect_err("zero cadence is the helper's own error"),
    );
    assert!(matches!(error, GapError::InvalidCadence { cadence_ms: 0 }));
    assert_eq!(
        format!("{cursor:?}"),
        before,
        "a failed check changes nothing, cause included"
    );
    let error = gap_error(
        "backwards clock",
        cursor
            .record_check("a", 999, CADENCE, 0)
            .expect_err("a stamp earlier than the last one"),
    );
    match error {
        GapError::ClockWentBack {
            previous_checked_at,
            checked_at,
        } => {
            assert_eq!(
                (previous_checked_at, checked_at),
                (1_000, 999),
                "the frozen helper's structured backwards error, verbatim"
            );
        }
        other => panic!("expected ClockWentBack, got {other:?}"),
    }
    assert_eq!(
        format!("{cursor:?}"),
        before,
        "the backwards error preserves every field"
    );
    // A qualified span arrives but this cursor holds no cause: structured,
    // not a guessed reason — and still nothing changed.
    let mut bare = fresh("a");
    first(&mut bare, 0, CADENCE);
    let bare_before = format!("{bare:?}");
    let error = gap_error(
        "unclassified",
        bare.record_check("a", 3 * SLOW + 1, SLOW, 0)
            .expect_err("a qualified span without any captured cause"),
    );
    match error {
        GapError::UnclassifiedGap { from, to } => {
            assert_eq!((from, to), (0, 3 * SLOW + 1));
        }
        other => panic!("expected UnclassifiedGap, got {other:?}"),
    }
    assert_eq!(
        bare.last_checked_at(),
        Some(0),
        "the error left the last check alone"
    );
    assert_eq!(
        format!("{bare:?}"),
        bare_before,
        "incoming cadence must not leak through error"
    );
    assert!(bare.capture_cause(Some(CapturedCause::capture_store_refused())));
    let retried = bare
        .record_check("a", 3 * SLOW + 1, SLOW, 0)
        .unwrap()
        .unwrap();
    assert_eq!(retried.gap().from, 0);
    assert_eq!(retried.gap().reason, GapReason::StoreRefused);
    assert_eq!(bare.effective_cadence_ms(), SLOW);
    // The retry with a valid input still closes with the cause the errors
    // preserved — no re-capture, the held history is the supplied one.
    let fact = cursor
        .record_check("a", 1_000 + 4 * CADENCE, CADENCE, 5)
        .expect("the valid retry")
        .expect("the span closes with the preserved cause");
    assert_eq!(fact.gap().from, 1_000);
    assert_eq!(cursor.last_checked_at(), Some(1_000 + 4 * CADENCE));
}

#[test]
fn target_mismatch_guard_precedes_other_errors_and_changes_nothing() {
    let mut cursor = fresh("a");
    first(&mut cursor, 1_000, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    let before = format!("{cursor:?}");
    let error = cursor
        .record_check("other", 2_000, 0, 0)
        .expect_err("an exact target is required before anything else is judged");
    assert!(
        matches!(error, GapCursorError::TargetMismatch),
        "the target guard precedes the zero-cadence error too, got {error:?}"
    );
    assert_eq!(
        format!("{cursor:?}"),
        before,
        "a mismatched call never mutates"
    );
    let fact = cursor
        .record_check("a", 1_000 + 4 * CADENCE, CADENCE, 0)
        .unwrap()
        .unwrap();
    assert_eq!(
        fact.gap().reason,
        GapReason::Locked,
        "the mismatch kept the held cause"
    );
}

#[test]
fn max_epochs_and_overflow_are_judged_exactly_as_the_helper() {
    // 3 × u64::MAX overflows `u64`: the helper's `u128` math proves the
    // threshold too big — no gap, no wrap, no saturation, cause or not.
    let mut cursor = GapCursor::new("a", u64::MAX).expect("a MAX cadence is positive");
    first(&mut cursor, 0, u64::MAX);
    assert!(cursor.capture_cause(Some(locked())));
    let no_gap = cursor
        .record_check("a", u64::MAX, u64::MAX, 0)
        .expect("the MAX stamp is a real check");
    assert!(
        no_gap.is_none(),
        "an unboundedly large threshold is never crossed"
    );
    assert_eq!(cursor.last_checked_at(), Some(u64::MAX));
    // A cadence whose 3× product overflows `u64` but stays below MAX×3 in
    // `u128`: a `u64::MAX` elapsed span is still no gap — no saturating fake
    // fact whatever the cause says.
    let mut half = GapCursor::new("a", u64::MAX / 2).expect("a positive cadence");
    first(&mut half, 0, u64::MAX / 2);
    assert!(half.capture_cause(Some(locked())));
    let no_gap = half
        .record_check("a", u64::MAX, u64::MAX / 2, u64::MAX)
        .expect("a real check");
    assert!(
        no_gap.is_none(),
        "still below the mathematically too-big threshold"
    );
    // An exact fact at the very top of the epoch range.
    let mut top = fresh("a");
    first(&mut top, u64::MAX - 4 * CADENCE, CADENCE);
    assert!(top.capture_cause(Some(locked())));
    let fact = top
        .record_check("a", u64::MAX, CADENCE, u64::MAX)
        .expect("a real check at MAX")
        .expect("a qualified span right up to the epoch ceiling");
    assert_eq!(fact.gap().from, u64::MAX - 4 * CADENCE);
    assert_eq!(fact.gap().to, u64::MAX);
    assert!(top.capture_cause(Some(CapturedCause::capture_store_refused())));
    let top_before = format!("{top:?}");
    // A later backwards stamp is the structured error and preserves MAX state.
    let error = gap_error(
        "backwards at the top",
        top.record_check("a", 0, SLOW, 0)
            .expect_err("no span is fabricated across a backwards clock"),
    );
    match error {
        GapError::ClockWentBack {
            previous_checked_at,
            checked_at,
        } => {
            assert_eq!((previous_checked_at, checked_at), (u64::MAX, 0));
        }
        other => panic!("expected ClockWentBack, got {other:?}"),
    }
    assert_eq!(
        top.last_checked_at(),
        Some(u64::MAX),
        "the MAX state is preserved"
    );
    assert_eq!(
        format!("{top:?}"),
        top_before,
        "cause and cadence preserved too"
    );
}

#[test]
fn the_same_actual_check_after_a_gap_is_no_dup_without_the_old_cause() {
    let mut cursor = fresh("a");
    first(&mut cursor, 0, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    let checked = 4 * CADENCE;
    let fact = cursor
        .record_check("a", checked, CADENCE, 0)
        .expect("the actual check closes the gap")
        .expect("one owned fact");
    assert_eq!(fact.gap().to, checked);
    // The very same actual check handed again advances nothing and answers
    // no gap: the cursor keeps state, it runs no dedupe protocol and
    // invents no second event.
    let again = cursor
        .record_check("a", checked, CADENCE, 0)
        .expect("the same check is still a real completion");
    assert!(
        again.is_none(),
        "a zero-length span is no gap, never a duplicate event"
    );
    // The old cause was consumed by the first successful check, so the next
    // qualified span is unclassified — no stale cause rides along.
    let error = gap_error(
        "stale cause",
        cursor
            .record_check("a", checked + 4 * CADENCE, CADENCE, 0)
            .expect_err("the old cause must not classify a new span"),
    );
    assert!(
        matches!(error, GapError::UnclassifiedGap { .. }),
        "got {error:?}"
    );
}

#[test]
fn a_same_stamp_actual_check_consumes_new_history_and_stores_its_cadence() {
    let mut cursor = fresh("a");
    first(&mut cursor, 1_000, CADENCE);
    assert!(cursor.capture_cause(Some(locked())));
    assert!(cursor
        .record_check("a", 1_000, SLOW, u64::MAX)
        .unwrap()
        .is_none());
    assert_eq!(cursor.last_checked_at(), Some(1_000));
    assert_eq!(cursor.effective_cadence_ms(), SLOW);
    let before = format!("{cursor:?}");
    let error = cursor
        .record_check("a", 1_000 + 3 * SLOW + 1, SLOW, 0)
        .unwrap_err();
    assert!(matches!(
        gap_error("consumed cause", error),
        GapError::UnclassifiedGap { .. }
    ));
    assert_eq!(format!("{cursor:?}"), before);
}

#[test]
fn targets_are_isolated_per_instance() {
    let mut a = fresh("a");
    let mut b = fresh("b");
    first(&mut a, 1_000, CADENCE);
    assert_eq!(
        b.last_checked_at(),
        None,
        "another target's check is not mine"
    );
    let error = b
        .record_check("a", 2_000, CADENCE, 0)
        .expect_err("cursor b only serves target b");
    assert!(
        matches!(error, GapCursorError::TargetMismatch),
        "got {error:?}"
    );
    first(&mut b, 1_000, CADENCE);
    let error = b
        .record_check("b", 1_000 + 4 * CADENCE, CADENCE, 0)
        .expect_err("b still has no captured cause of its own");
    assert!(matches!(
        gap_error("b unclassified", error),
        GapError::UnclassifiedGap { .. }
    ));
    assert_eq!(
        a.last_checked_at(),
        Some(1_000),
        "the failed b calls left a untouched"
    );
}

#[test]
fn clones_are_independent_of_their_original() {
    let mut original = fresh("a");
    first(&mut original, 1_000, CADENCE);
    let mut clone = original.clone();
    assert!(original.capture_cause(Some(locked())));
    assert!(clone.capture_cause(Some(CapturedCause::capture_store_refused())));
    let cloned_fact = clone
        .record_check("a", 1_000 + 4 * CADENCE, CADENCE, 0)
        .unwrap()
        .unwrap();
    assert_eq!(cloned_fact.gap().reason, GapReason::StoreRefused);
    let fact = original
        .record_check("a", 1_000 + 4 * CADENCE, CADENCE, 0)
        .expect("the original closes its gap")
        .expect("with its own captured cause");
    assert_eq!(fact.gap().from, 1_000);
    assert_eq!(
        clone.last_checked_at(),
        Some(1_000 + 4 * CADENCE),
        "the clone's own check did not advance the original"
    );
    assert_eq!(clone.effective_cadence_ms(), CADENCE);
    let error = gap_error(
        "clone isolation",
        clone
            .record_check("a", 1_000 + 8 * CADENCE, CADENCE, 0)
            .expect_err("the clone consumed its own cause independently"),
    );
    assert!(
        matches!(error, GapError::UnclassifiedGap { .. }),
        "the clone's cause slot is its own, got {error:?}"
    );
}
