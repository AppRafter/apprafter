// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The historical gap leaf (WI-724), pinned from outside the app crate: a pure
//! stateless helper maps declared synthetic persisted-check values, target
//! cadences and captured causes through the real [`close_gap`], and the facts
//! it actually returns are asserted from those runs. Nothing here is a running
//! notifier, a real hook or a restart proof: every stamp, cadence and cause is
//! synthetic scripted input, and no prebuilt UI fact is ever fed in — the full
//! capture hook is WI-534's and the owned per-store coordinator state is
//! WI-711's.
//!
//! Pinned rules: a gap is a span without a check strictly longer than three
//! times the caller's effective own cadence (backoff included) measured
//! between actual persisted check boundaries; a missing previous check is an
//! initial unobserved baseline, never a gap from epoch zero; a backwards clock
//! is a structured error; a mathematically too-large threshold (the 3×
//! product overflowing `u64`) is no gap, never a wrap or saturation; only a
//! qualified long span needs a cause, and an unclassified one is a structured
//! error; the historical captured cause is kept verbatim and can never be
//! reinterpreted from a current store or app-lock mode — a files lock pause
//! that is not a protected store pause mints no [`GapReason::Locked`] token at
//! all; the fact's bounds are the exact checked values (`0`/`u64::MAX`
//! included) however extreme `found_at` is, and the fact is always read
//! (B39); repeated identical inputs reproduce the identical fact —
//! deterministic, never a one-shot dedupe claim.

use apprafter_desktop_ipc::{CheckGap, GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;

use gaps::{close_gap, CapturedCause, GapError, GapFact};

/// The standard effective own cadence: 60 s, pinning the strict 3× threshold
/// at 180 000 ms of silence.
const CADENCE: u64 = 60_000;

/// The first persisted check stamp of a standard span.
const PREVIOUS: u64 = 1_000;

/// The locked token, which only a protected store pause captured at the
/// moment can mint.
fn locked_cause() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

/// The gap fact from a qualified long span closed with a captured cause and a
/// mundane `found_at`.
fn close_with_cause(
    target: &str,
    previous: u64,
    checked_at: u64,
    cadence_ms: u64,
    cause: CapturedCause,
) -> GapFact {
    expect_gap(
        "a qualified long span with a captured cause",
        close_gap(
            target,
            Some(previous),
            checked_at,
            cadence_ms,
            Some(cause),
            9_999,
        ),
    )
}

/// The closed gap fact, failing loudly on absence or any error, pinning the
/// frozen kind and the never-unread flag (B39).
fn expect_gap(why: &str, result: Result<Option<GapFact>, GapError>) -> GapFact {
    let fact = result
        .expect(why)
        .expect("the qualified span must close into a fact");
    assert_eq!(fact.kind(), InboxKind::Gap, "{why}: {fact:?}");
    assert!(fact.read(), "{why}: a gap row is never unread: {fact:?}");
    fact
}

/// The honest no-gap answer, failing loudly on any error or fact.
fn expect_no_gap(why: &str, result: Result<Option<GapFact>, GapError>) {
    assert_eq!(result.expect(why), None, "{why}");
}

/// The structured error, failing loudly on success.
fn expect_error(why: &str, result: Result<Option<GapFact>, GapError>) -> GapError {
    result.expect_err(why)
}

/// The fact's span bounds are exactly the two checked values.
fn expect_bounds(fact: &GapFact, from: u64, to: u64) {
    let gap: &CheckGap = fact.gap();
    assert_eq!(gap.from, from, "{fact:?}");
    assert_eq!(gap.to, to, "{fact:?}");
}

/// The strict `> 3×` boundary: a span one millisecond below the threshold and
/// the exact-threshold span stay no gap even with a captured cause in hand,
/// and exactly one millisecond past it closes into a gap naming the cause.
#[test]
fn the_strict_three_x_boundary_is_below_equal_and_plus_one() {
    let cause = CapturedCause::capture_not_running();

    expect_no_gap(
        "one below the threshold",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 3 * CADENCE - 1,
            CADENCE,
            Some(cause),
            5_000,
        ),
    );
    expect_no_gap(
        "exactly at the threshold",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 3 * CADENCE,
            CADENCE,
            Some(cause),
            5_000,
        ),
    );
    let fact = close_with_cause("t", PREVIOUS, PREVIOUS + 3 * CADENCE + 1, CADENCE, cause);
    expect_bounds(&fact, PREVIOUS, PREVIOUS + 3 * CADENCE + 1);
    assert_eq!(fact.gap().reason, GapReason::NotRunning, "{fact:?}");
}

/// The same elapsed span is a gap for a 60 s target and no gap for a 5 min
/// target: the threshold is each target's own effective cadence, not one
/// elapsed measure for everybody, and both answers come from the same pure
/// call with no shared state between targets.
#[test]
fn the_same_elapsed_is_a_gap_for_one_cadence_and_none_for_a_longer_one() {
    let fact = close_with_cause(
        "60s-target",
        PREVIOUS,
        PREVIOUS + 301_000,
        60_000,
        locked_cause(),
    );
    assert_eq!(fact.target(), "60s-target", "{fact:?}");
    expect_bounds(&fact, PREVIOUS, PREVIOUS + 301_000);
    expect_no_gap(
        "the 5 min target's identical elapsed",
        close_gap(
            "5min-target",
            Some(PREVIOUS),
            PREVIOUS + 301_000,
            300_000,
            Some(locked_cause()),
            9_999,
        ),
    );
}

/// Backoff lives inside the effective cadence the caller passes: a 301 s span
/// judged against an effective 5 min (the 60 s base backed off) is no gap,
/// while the very same span against the bare base cadence qualifies — the
/// helper judges exactly the cadence it is handed and computes no backoff of
/// its own.
#[test]
fn the_effective_backoff_cadence_judges_not_the_base() {
    expect_no_gap(
        "judged against the effective 5 min",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 301_000,
            300_000,
            Some(locked_cause()),
            9_999,
        ),
    );
    let fact = close_with_cause("t", PREVIOUS, PREVIOUS + 301_000, 60_000, locked_cause());
    expect_bounds(&fact, PREVIOUS, PREVIOUS + 301_000);
}

/// A target never observed before is an initial unobserved baseline: no gap
/// is invented from epoch zero, however huge the first check stamp or the
/// caller's `found_at` is, and a captured cause cannot change that.
#[test]
fn a_missing_previous_check_is_a_baseline_not_an_epoch_zero_gap() {
    expect_no_gap(
        "the first ever check",
        close_gap("t", None, u64::MAX, CADENCE, Some(locked_cause()), u64::MAX),
    );
}

/// A zero cadence is refused before anything else is judged — even with no
/// previous check at all: no threshold exists, so no span is judged against
/// it and no fake gap is minted.
#[test]
fn a_zero_cadence_is_a_structured_error_even_without_history() {
    let err = expect_error(
        "no history",
        close_gap("t", None, 5_000, 0, Some(locked_cause()), 5_000),
    );
    assert!(
        matches!(err, GapError::InvalidCadence { cadence_ms: 0 }),
        "{err:?}"
    );
    let err = expect_error(
        "a full span",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 301_000,
            0,
            Some(locked_cause()),
            9_999,
        ),
    );
    assert!(
        matches!(err, GapError::InvalidCadence { cadence_ms: 0 }),
        "{err:?}"
    );
}

/// The same clock answers no gap even with a cause in hand: equal bounds are
/// a zero-length span, and a cause never manufactures elapsed time.
#[test]
fn the_same_clock_is_no_gap_even_with_a_cause() {
    expect_no_gap(
        "checked again at the same stamp",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS,
            CADENCE,
            Some(locked_cause()),
            9_999,
        ),
    );
}

/// A stamp earlier than the persisted one is a structured error naming both
/// stamps, with no span fabricated across it; the next honest call still
/// closes its own gap — an error changes nothing and a retry is judged on its
/// own inputs alone.
#[test]
fn a_backwards_clock_is_a_structured_error_and_a_retry_still_judges() {
    let err = expect_error(
        "the clock went back",
        close_gap(
            "t",
            Some(10_000),
            9_999,
            CADENCE,
            Some(locked_cause()),
            9_999,
        ),
    );
    assert!(
        matches!(
            err,
            GapError::ClockWentBack {
                previous_checked_at: 10_000,
                checked_at: 9_999
            }
        ),
        "{err:?}"
    );
    let fact = close_with_cause(
        "t",
        10_000,
        10_000 + 3 * CADENCE + 1,
        CADENCE,
        locked_cause(),
    );
    expect_bounds(&fact, 10_000, 10_000 + 3 * CADENCE + 1);
}

/// `u64::MAX` epochs and cadences stay honest arithmetic: a maximum-length
/// span against a maximum cadence, the exact mathematical equal-boundary
/// cadence and a cadence whose 3× overflows `u64` are all no gap — no wrap,
/// no saturation and no panic — while a maximum span against a tiny cadence
/// is a genuine gap.
#[test]
fn max_epochs_and_multiplication_overflow_are_mathematically_no_gap() {
    expect_no_gap(
        "the maximum cadence swallows the maximum span",
        close_gap(
            "t",
            Some(0),
            u64::MAX,
            u64::MAX,
            Some(locked_cause()),
            9_999,
        ),
    );
    expect_no_gap(
        "3×(MAX/3) equals MAX exactly",
        close_gap(
            "t",
            Some(0),
            u64::MAX,
            u64::MAX / 3,
            Some(locked_cause()),
            9_999,
        ),
    );
    expect_no_gap(
        "3×(MAX/3+1) overflows u64 yet stays the bigger side",
        close_gap(
            "t",
            Some(0),
            u64::MAX,
            u64::MAX / 3 + 1,
            Some(locked_cause()),
            9_999,
        ),
    );
    let fact = close_with_cause("t", 0, u64::MAX, 1, locked_cause());
    expect_bounds(&fact, 0, u64::MAX);
}

/// Only a qualified long span needs a cause: an unclassified one is a
/// structured error naming the span rather than a guessed reason, while a
/// causeless at-threshold span stays an honest no gap.
#[test]
fn a_qualified_span_without_a_cause_is_unclassified_and_a_short_one_is_not() {
    let err = expect_error(
        "long and causeless",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 3 * CADENCE + 1,
            CADENCE,
            None,
            9_999,
        ),
    );
    match &err {
        GapError::UnclassifiedGap { from, to } => {
            assert_eq!(*from, PREVIOUS, "{err:?}");
            assert_eq!(*to, PREVIOUS + 3 * CADENCE + 1, "{err:?}");
        }
        other => panic!("expected an unclassified gap, got {other:?}"),
    }
    expect_no_gap(
        "at-threshold and causeless",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 3 * CADENCE,
            CADENCE,
            None,
            9_999,
        ),
    );
}

/// App-lock history mints the [`GapReason::Locked`] token only when the caller
/// supplies a protected-store pause: `Some(false)` and an
/// unknown `None` mint nothing at all — an unknown never guesses and never
/// defaults — while the one minted token closes its span as locked.
#[test]
fn capture_lock_pause_mints_a_token_only_for_a_protected_pause() {
    for protected_at_pause in [Some(false), None] {
        let cause = CapturedCause::capture_lock_pause(protected_at_pause);
        assert!(cause.is_none());
        let err = close_gap("t", Some(0), 3 * CADENCE + 1, CADENCE, cause, 99)
            .expect_err("files/unknown lock history cannot invent a reason");
        assert!(matches!(err, GapError::UnclassifiedGap { .. }));
    }
    let token = CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause");
    let fact = close_with_cause("t", PREVIOUS, PREVIOUS + 3 * CADENCE + 1, CADENCE, token);
    assert_eq!(fact.gap().reason, GapReason::Locked, "{fact:?}");
}

/// All four reasons reach the fact verbatim from their captured tokens, and
/// nothing else rides along: the kind stays the frozen gap kind for every one
/// of them.
#[test]
fn all_four_captured_reasons_reach_the_fact_verbatim() {
    let causes = [
        (locked_cause(), GapReason::Locked),
        (CapturedCause::capture_not_running(), GapReason::NotRunning),
        (
            CapturedCause::capture_store_refused(),
            GapReason::StoreRefused,
        ),
        (CapturedCause::capture_target_off(), GapReason::TargetOff),
    ];
    for (cause, reason) in causes {
        let fact = close_with_cause("t", PREVIOUS, PREVIOUS + 301_000, 60_000, cause);
        assert_eq!(fact.gap().reason, reason, "{fact:?}");
        assert_eq!(fact.kind(), InboxKind::Gap, "{fact:?}");
    }
}

/// A historical cause is never rewritten: the protected [`GapReason::Locked`]
/// token captured when the span happened stays the fact's reason after later
/// captures answer `None` or a files lock, and an earlier not-running token
/// is not turned into a locked one by any later protected capture — there is
/// no current-store-mode or app-lock parameter to reinterpret an old span
/// with.
#[test]
fn historical_tokens_keep_their_reason_after_later_captures() {
    let historical = locked_cause();
    assert!(CapturedCause::capture_lock_pause(None).is_none());
    assert!(CapturedCause::capture_lock_pause(Some(false)).is_none());
    let fact = close_with_cause(
        "t",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        historical,
    );
    assert_eq!(fact.gap().reason, GapReason::Locked, "{fact:?}");

    let historical = CapturedCause::capture_not_running();
    let _ = locked_cause();
    let fact = close_with_cause(
        "t",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        historical,
    );
    assert_eq!(fact.gap().reason, GapReason::NotRunning, "{fact:?}");
}

/// The span's bounds are the exact persisted check values — `0` included as a
/// real first stamp — while `found_at` rides independently: `0`, `MAX`, a
/// stamp later than the check, and any other value never move `from` or `to`.
#[test]
fn gap_bounds_are_exact_checked_values_under_extreme_found_at() {
    let close = |found_at| {
        expect_gap(
            "the span qualifies",
            close_gap(
                "t",
                Some(0),
                540_001,
                CADENCE,
                Some(locked_cause()),
                found_at,
            ),
        )
    };
    for found_at in [0, u64::MAX, 545_001, 42] {
        let fact = close(found_at);
        expect_bounds(&fact, 0, 540_001);
        assert_eq!(fact.found_at(), found_at, "{fact:?}");
    }
}

/// A store refusal is the typed [`GapReason::StoreRefused`] fact it was
/// captured as — never turned into an offline kind or any other class.
#[test]
fn a_store_refused_cause_is_a_typed_gap_never_an_offline_kind() {
    let fact = close_with_cause(
        "t",
        PREVIOUS,
        PREVIOUS + 3_600_000,
        CADENCE,
        CapturedCause::capture_store_refused(),
    );
    assert_eq!(fact.gap().reason, GapReason::StoreRefused, "{fact:?}");
    expect_bounds(&fact, PREVIOUS, PREVIOUS + 3_600_000);
    assert_eq!(fact.kind(), InboxKind::Gap, "{fact:?}");
    assert_ne!(fact.kind(), InboxKind::Offline, "{fact:?}");
}

/// A target re-enabled after notifications were off catches up with its
/// historical span closed by one helper call and the captured off-reason preserved
/// verbatim, always read.
#[test]
fn a_target_off_catch_up_closes_its_span_with_the_off_reason() {
    let fact = close_with_cause(
        "catching-up-target",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        CapturedCause::capture_target_off(),
    );
    assert_eq!(fact.target(), "catching-up-target", "{fact:?}");
    assert_eq!(fact.gap().reason, GapReason::TargetOff, "{fact:?}");
    assert!(fact.read(), "{fact:?}");
}

/// Repeated identical inputs reproduce the identical fact — the helper keeps
/// no dedupe, counter or last-clock state, so it never claims a one-shot —
/// and no state leaks between targets: each fact names its own target.
#[test]
fn identical_inputs_reproduce_identical_facts_and_targets_do_not_leak() {
    let first = close_with_cause(
        "alpha",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        locked_cause(),
    );
    let again = close_with_cause(
        "alpha",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        locked_cause(),
    );
    assert_eq!(
        first, again,
        "no one-shot dedupe: the same inputs, the same fact"
    );

    let beta = close_with_cause(
        "beta",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        locked_cause(),
    );
    assert_eq!(first.target(), "alpha", "{first:?}");
    assert_eq!(beta.target(), "beta", "{beta:?}");
    assert_ne!(first, beta, "{first:?} vs {beta:?}");
}

/// The helper exposes typed bookkeeping: target identity, frozen kind/reason,
/// bounds and flags. There is no diagnostic input here to seed; this is NOT
/// the full Inbox redaction admission proof, which remains WI-698's work.
#[test]
fn facts_and_errors_expose_the_declared_typed_bookkeeping() {
    let fact = close_with_cause(
        "t",
        PREVIOUS,
        PREVIOUS + 3 * CADENCE + 1,
        CADENCE,
        locked_cause(),
    );
    assert_eq!(fact.target(), "t");
    assert_eq!(fact.kind(), InboxKind::Gap);
    assert_eq!(fact.gap().reason, GapReason::Locked);
    expect_bounds(&fact, PREVIOUS, PREVIOUS + 3 * CADENCE + 1);
    assert_eq!(fact.found_at(), 9_999);
    assert!(fact.read());

    let err = expect_error(
        "long and causeless",
        close_gap(
            "t",
            Some(PREVIOUS),
            PREVIOUS + 3 * CADENCE + 1,
            CADENCE,
            None,
            9_999,
        ),
    );
    match err {
        GapError::UnclassifiedGap { from, to } => {
            assert_eq!(from, PREVIOUS);
            assert_eq!(to, PREVIOUS + 3 * CADENCE + 1);
        }
        other => panic!("expected typed gap bounds, got {other:?}"),
    }
}
