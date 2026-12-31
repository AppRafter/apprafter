// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's application diff and held-reconcile, pinned from outside
//! the crate (WI-714): one caller-owned, per-store-and-target [`AppTracker`]
//! turns each provided [`Reading`] into the degraded and recovered facts that
//! reading newly introduces, over the application rows' stable CR identity
//! and raw occurrence marks.
//!
//! Every input here is declared scripted test data: a pure core fixture
//! report whose `apps` section and reach are overwritten with actual Core
//! [`AppRollup`]/[`ProblemApp`]/[`HeldReconcile`]/[`LedgerProblem`] values,
//! or an explicit unknown section class. Every emitted fact comes out of the
//! actual Rust diff in [`applications`] — nothing is prebuilt, and no reader,
//! clock, store, OS notification or persistence is involved anywhere.
//!
//! These tests pin THIS leaf only: degraded/recovered facts, held/ledger
//! transitions and honest `Reached`-only, read-time recovery semantics. The
//! source-mutation campaign, the owned restart file proof, the inbox and the
//! OS notification layer remain other leaves, and none of them is claimed
//! here.

use std::collections::BTreeMap;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
    PROBLEM_HORIZON_SECS,
};
use apprafter_core::status::{Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;
use jiff::Timestamp;

#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use applications::{
    AppBatch, AppTracker, Comparison, OccurrenceSource, RecoveryReason, TargetMismatch,
    UncomparableReason,
};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// The held row's raw `lastTransitionTime` and the ledger stamps hang off
/// this instant.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// A second, later raw mark for new-occurrence tests.
const MARK_B: &str = "2026-10-16T11:00:00Z";
/// The ledger row's raw `firstSeen`.
const LEDGER_FIRST: &str = "2026-10-16T09:00:00Z";

/// A pure core fixture read ([`StatusCase::Healthy`] answers the apps section
/// known and clean). The report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A known-empty apps rollup: the core answered and reports no problems.
fn empty_rollup() -> AppRollup {
    AppRollup {
        checked: 0,
        problems: Vec::new(),
        pinned: Vec::new(),
        naming_failed: false,
        window_hours: PROBLEM_HORIZON_HOURS,
    }
}

/// A known apps rollup carrying exactly the given rows.
fn rollup(problems: Vec<ProblemApp>, naming_failed: bool) -> AppRollup {
    AppRollup {
        checked: problems.len() as u32,
        problems,
        pinned: Vec::new(),
        naming_failed,
        window_hours: PROBLEM_HORIZON_HOURS,
    }
}

/// Scripted input: overwrite the apps section with the given rollup.
fn with_apps(report: &mut StatusReport, apps: AppRollup) {
    report.apps = Section::Read { value: apps };
}

/// Scripted input: overwrite the apps section with the given problem rows.
fn with_problems(report: &mut StatusReport, problems: Vec<ProblemApp>) {
    with_apps(report, rollup(problems, false));
}

/// Scripted input: the apps section was asked for and refused.
fn with_apps_not_read(report: &mut StatusReport) {
    report.apps = Section::NotRead {
        error: refusal_error(),
    };
}

/// Scripted input: the apps section was never asked.
fn with_apps_not_checked(report: &mut StatusReport) {
    report.apps = Section::NotChecked;
}

/// Scripted input: the read was answered but a 401 stopped it early — a
/// partial reach that may still carry known positive facts.
fn with_partial_reach(report: &mut StatusReport) {
    report.reach = ClusterReach::Unauthorized {
        error: refusal_error(),
    };
}

/// One actual [`HeldReconcile`] with a raw, nonempty `since` mark.
fn held(since: &str, reason: &str, message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some(since.to_string()),
    }
}

/// One actual [`HeldReconcile`] missing its occurrence mark.
fn held_missing_since(reason: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: String::new(),
        since: None,
    }
}

/// One actual [`LedgerProblem`] with raw, nonempty occurrence marks.
fn ledger(first: &str, last: &str, reason: &str, message: &str, count: u32) -> LedgerProblem {
    LedgerProblem {
        reason: reason.to_string(),
        message: message.to_string(),
        first_seen: Some(first.to_string()),
        last_seen: last.to_string(),
        count,
    }
}

/// One actual [`LedgerProblem`] missing its `firstSeen` mark.
fn ledger_missing_first(last: &str, reason: &str) -> LedgerProblem {
    LedgerProblem {
        reason: reason.to_string(),
        message: String::new(),
        first_seen: None,
        last_seen: last.to_string(),
        count: 1,
    }
}

/// One actual [`ProblemApp`]: namespace and name always present here.
fn problem(
    namespace: &str,
    name: &str,
    held: Option<HeldReconcile>,
    newest: Option<LedgerProblem>,
) -> ProblemApp {
    let ledger_count = u32::from(newest.is_some());
    ProblemApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        registration: None,
        held,
        newest,
        ledger_count,
    }
}

/// The row with a claiming registration (the Argo join, words only).
fn claimed(mut row: ProblemApp, registration: Option<AppRegistration>) -> ProblemApp {
    row.registration = registration;
    row
}

/// The tests' held row A, in namespace `shop`.
fn held_row_a() -> ProblemApp {
    problem(
        "shop",
        "shop-1",
        Some(held(MARK_A, "ProgressDeadlineExceeded", "rollout stuck")),
        None,
    )
}

/// The tests' ledger-only row B, in namespace `shop`.
fn ledger_row_b() -> ProblemApp {
    problem(
        "shop",
        "shop-2",
        None,
        Some(ledger(
            LEDGER_FIRST,
            MARK_A,
            "BackOff",
            "container restarting",
            3,
        )),
    )
}

/// The projection the tracker actually observes: one borrowed [`Reading`]
/// over the report, stamped with the given instant — no reader involved.
fn observe(tracker: &mut AppTracker, report: &StatusReport, found_at: u64) -> AppBatch {
    tracker
        .observe(&inputs::project_reading(report, found_at), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// One observation whose reading stamp differs from the event time, for the
/// read-time horizon tests.
fn observe_at(
    tracker: &mut AppTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> AppBatch {
    tracker
        .observe(&inputs::project_reading(report, checked_at), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// The degraded facts' identities, sources and raw marks, in emitted order.
fn degraded_marks(batch: &AppBatch) -> Vec<(&str, &str, OccurrenceSource, &str)> {
    batch
        .degraded
        .iter()
        .map(|fact| {
            (
                fact.namespace.as_str(),
                fact.name.as_str(),
                fact.source,
                fact.occurrence.as_str(),
            )
        })
        .collect()
}

/// The recovered facts' identities, origins, reasons and raw marks, in
/// emitted order.
fn recovered_marks(batch: &AppBatch) -> Vec<(&str, &str, OccurrenceSource, RecoveryReason, &str)> {
    batch
        .recovered
        .iter()
        .map(|fact| {
            (
                fact.namespace.as_str(),
                fact.name.as_str(),
                fact.source,
                fact.reason,
                fact.occurrence.as_str(),
            )
        })
        .collect()
}

/// The batch's reason class, failing loudly when the read compared instead.
fn expect_uncomparable(batch: &AppBatch) -> UncomparableReason {
    match batch.comparison {
        Comparison::Uncomparable { reason } => reason,
        Comparison::Comparable {
            first_comparable,
            reached,
        } => panic!("the read compared (first: {first_comparable}, reached: {reached}): {batch:?}"),
    }
}

/// The batch must have compared with exactly these flags.
fn expect_comparable(batch: &AppBatch, first_comparable: bool, reached: bool) {
    assert_eq!(
        batch.comparison,
        Comparison::Comparable {
            first_comparable,
            reached,
        },
        "{batch:?}"
    );
}

/// An observation that must stay silent on both fact kinds.
fn observe_silent(tracker: &mut AppTracker, report: &StatusReport, found_at: u64) {
    let batch = observe(tracker, report, found_at);
    assert!(batch.degraded.is_empty(), "expected silence: {batch:?}");
    assert!(batch.recovered.is_empty(), "expected silence: {batch:?}");
}

/// A synthetic refusal diagnostic for the `NotRead` section, declared input.
fn refusal_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed: connection refused".into(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::new(),
    }
}

/// The instant `stamp` names, in the tests' own millisecond arithmetic.
fn stamp_ms(stamp: &str) -> u64 {
    u64::try_from(
        stamp
            .parse::<Timestamp>()
            .expect("the test stamp parses")
            .as_millisecond(),
    )
    .expect("the test stamp epoch fits u64")
}

/// Core's own horizon, in the same millisecond arithmetic.
fn horizon_ms() -> u64 {
    u64::try_from(PROBLEM_HORIZON_SECS).expect("the horizon fits u64") * 1_000
}

/// The application state's very first comparable read is a baseline (B38):
/// it emits nothing even when it already carries bad rows, and an unchanged
/// repeat stays silent.
#[test]
fn a_first_known_bad_baseline_emits_nothing() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);

    let baseline = observe(&mut tracker, &report, 1_000);
    assert!(
        baseline.degraded.is_empty(),
        "first known read: {baseline:?}"
    );
    assert!(
        baseline.recovered.is_empty(),
        "first known read: {baseline:?}"
    );
    expect_comparable(&baseline, true, true);

    let repeat = observe(&mut tracker, &report, 2_000);
    assert!(
        repeat.degraded.is_empty() && repeat.recovered.is_empty(),
        "{repeat:?}"
    );
    expect_comparable(&repeat, false, true);
}

/// A known-empty baseline followed by two new rows emits exactly one held
/// degraded per row, in stable CR-key order, carrying the current cause's own
/// words, the current join and naming state as word context, and the
/// caller's exact `found_at`.
#[test]
fn a_known_empty_baseline_then_new_rows_degrade_in_key_order() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(&mut report, empty_rollup());
    let baseline = observe(&mut tracker, &report, 1);
    assert!(baseline.degraded.is_empty(), "{baseline:?}");
    expect_comparable(&baseline, true, true);

    with_problems(
        &mut report,
        vec![
            claimed(
                problem(
                    "zz-late",
                    "app",
                    Some(held(MARK_A, "NotReady", "waiting")),
                    None,
                ),
                None,
            ),
            claimed(
                problem(
                    "early",
                    "app",
                    Some(held(MARK_B, "ImagePullBackOff", "bad tag")),
                    None,
                ),
                Some(AppRegistration {
                    application: Some("early-web".into()),
                    environment: Some("prod".into()),
                }),
            ),
        ],
    );
    let batch = observe(&mut tracker, &report, 5_000);
    expect_comparable(&batch, false, true);
    assert_eq!(
        degraded_marks(&batch),
        [
            ("early", "app", OccurrenceSource::Held, MARK_B),
            ("zz-late", "app", OccurrenceSource::Held, MARK_A),
        ],
        "one degraded per row, deterministic CR-key order: {batch:?}"
    );
    let early = &batch.degraded[0];
    assert_eq!(early.target, TARGET, "{early:?}");
    assert_eq!(early.reason, "ImagePullBackOff");
    assert_eq!(early.message, "bad tag");
    assert_eq!(
        early
            .registration
            .as_ref()
            .and_then(|join| join.application.as_deref()),
        Some("early-web"),
        "the current join rides as word context"
    );
    assert!(!early.naming_failed);
    assert_eq!(early.found_at, 5_000);
    assert_eq!(early.kind, InboxKind::Degraded);
}

/// Repeats, join changes, a naming-failure flip, reason/message/count
/// changes, a `lastSeen`-only change and a reordered listing all emit
/// nothing: identity is the CR key plus the raw occurrence marks, never the
/// words around them.
#[test]
fn word_and_join_only_changes_emit_nothing() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    observe(&mut tracker, &report, 1);

    // The very same rows again.
    observe_silent(&mut tracker, &report, 2);

    // The join appears, then changes its labels, then disappears: words only.
    with_problems(
        &mut report,
        vec![
            claimed(
                held_row_a(),
                Some(AppRegistration {
                    application: Some("shop-1".into()),
                    environment: Some("prod".into()),
                }),
            ),
            ledger_row_b(),
        ],
    );
    observe_silent(&mut tracker, &report, 3);
    with_problems(
        &mut report,
        vec![
            claimed(
                held_row_a(),
                Some(AppRegistration {
                    application: Some("shop-1".into()),
                    environment: Some("staging".into()),
                }),
            ),
            ledger_row_b(),
        ],
    );
    observe_silent(&mut tracker, &report, 4);
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    observe_silent(&mut tracker, &report, 5);

    // The registrations could not be read at all; the rows are unchanged.
    with_apps(
        &mut report,
        rollup(vec![held_row_a(), ledger_row_b()], true),
    );
    observe_silent(&mut tracker, &report, 6);
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);

    // Held words changed; the raw mark did not.
    with_problems(
        &mut report,
        vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_A, "DeadlineExceeded", "other words")),
                None,
            ),
            ledger_row_b(),
        ],
    );
    observe_silent(&mut tracker, &report, 7);

    // Ledger words, count and lastSeen changed; the firstSeen mark did not.
    with_problems(
        &mut report,
        vec![
            held_row_a(),
            problem(
                "shop",
                "shop-2",
                None,
                Some(ledger(LEDGER_FIRST, MARK_B, "CrashLoop", "other words", 9)),
            ),
        ],
    );
    observe_silent(&mut tracker, &report, 8);

    // Listing order is not identity.
    with_problems(&mut report, vec![ledger_row_b(), held_row_a()]);
    observe_silent(&mut tracker, &report, 9);
}

/// `NotRead` and `NotChecked` apps sections are unknown — never empty: they
/// emit nothing, keep the last-known rows exact, and the next known read
/// emits only the genuinely new row.
#[test]
fn unknown_sections_keep_last_known_and_only_the_new_row_emits() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a()]);
    observe(&mut tracker, &report, 1);

    with_apps_not_read(&mut report);
    let refused = observe(&mut tracker, &report, 2);
    assert!(
        refused.degraded.is_empty() && refused.recovered.is_empty(),
        "{refused:?}"
    );
    assert_eq!(expect_uncomparable(&refused), UncomparableReason::NotRead);

    with_apps_not_checked(&mut report);
    let skipped = observe(&mut tracker, &report, 3);
    assert!(
        skipped.degraded.is_empty() && skipped.recovered.is_empty(),
        "{skipped:?}"
    );
    assert_eq!(
        expect_uncomparable(&skipped),
        UncomparableReason::NotChecked
    );

    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    let batch = observe(&mut tracker, &report, 4);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-2", OccurrenceSource::Ledger, LEDGER_FIRST)],
        "{batch:?}"
    );
    assert!(batch.recovered.is_empty(), "{batch:?}");
}

/// A row without a nonempty namespace or name, without at least one of held
/// or ledger, with an empty mark on a present channel, or a duplicated
/// complete identity makes the whole read explicitly uncomparable — nothing
/// is emitted and the last-known state is retained.
#[test]
fn unkeyable_rows_are_uncomparable_and_retain_last_known() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a()]);
    observe(&mut tracker, &report, 1);

    // A missing namespace.
    with_problems(
        &mut report,
        vec![ProblemApp {
            namespace: None,
            ..held_row_a()
        }],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity,
        "{batch:?}"
    );

    // An empty name.
    with_problems(
        &mut report,
        vec![problem("shop", "", Some(held(MARK_A, "r", "m")), None)],
    );
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity
    );

    // A duplicated complete identity: which row is meant is ambiguous.
    with_problems(&mut report, vec![held_row_a(), held_row_a()]);
    let batch = observe(&mut tracker, &report, 4);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::AmbiguousIdentity
    );

    // A held row without its occurrence mark.
    with_problems(
        &mut report,
        vec![ProblemApp {
            held: Some(held_missing_since("NotReady")),
            ..held_row_a()
        }],
    );
    let batch = observe(&mut tracker, &report, 5);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingOccurrence
    );

    // A held row with an empty occurrence mark.
    with_problems(
        &mut report,
        vec![ProblemApp {
            held: Some(HeldReconcile {
                since: Some(String::new()),
                ..held(MARK_A, "r", "m")
            }),
            ..held_row_a()
        }],
    );
    let batch = observe(&mut tracker, &report, 6);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingOccurrence
    );

    // A ledger row without a firstSeen mark.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-2",
            None,
            Some(ledger_missing_first(MARK_A, "BackOff")),
        )],
    );
    let batch = observe(&mut tracker, &report, 7);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingOccurrence
    );

    // A ledger row with an empty lastSeen.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-2",
            None,
            Some(ledger(LEDGER_FIRST, "", "BackOff", "m", 1)),
        )],
    );
    let batch = observe(&mut tracker, &report, 8);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingOccurrence
    );

    // A row with no channel at all.
    with_problems(&mut report, vec![problem("shop", "shop-3", None, None)]);
    let batch = observe(&mut tracker, &report, 9);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingOccurrence
    );

    // Every guard preserved the baseline: A is still known, only B is new —
    // the unkeyable reads never stood in for a known-empty reset.
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    let batch = observe(&mut tracker, &report, 10);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-2", OccurrenceSource::Ledger, LEDGER_FIRST)],
        "{batch:?}"
    );
    assert!(batch.recovered.is_empty(), "{batch:?}");
}

/// A changed held mark and a changed ledger firstSeen are new occurrences:
/// each degrades again once, with the new raw mark, while an unchanged row
/// stays silent.
#[test]
fn a_changed_occurrence_mark_is_a_new_degraded_occurrence() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    observe(&mut tracker, &report, 1);

    // The hold moved to a new transition.
    with_problems(
        &mut report,
        vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_B, "ProgressDeadlineExceeded", "rollout stuck")),
                None,
            ),
            ledger_row_b(),
        ],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-1", OccurrenceSource::Held, MARK_B)],
        "{batch:?}"
    );

    // The ledger's firstSeen moved while the row is not held.
    with_problems(
        &mut report,
        vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_B, "ProgressDeadlineExceeded", "rollout stuck")),
                None,
            ),
            problem(
                "shop",
                "shop-2",
                None,
                Some(ledger(MARK_B, MARK_B, "BackOff", "container restarting", 3)),
            ),
        ],
    );
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-2", OccurrenceSource::Ledger, MARK_B)],
        "{batch:?}"
    );

    // Neither repeats.
    observe_silent(&mut tracker, &report, 4);
}

/// While a row is held, ledger-only changes emit nothing; a new row carrying
/// both channels degrades exactly once, from the held cause.
#[test]
fn a_hold_dominates_ledger_only_changes() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(&mut report, empty_rollup());
    observe(&mut tracker, &report, 1);

    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-1", OccurrenceSource::Held, MARK_A)],
        "one held degraded: {batch:?}"
    );

    // The ledger changes underneath the hold: words, count, a new firstSeen.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(MARK_B, MARK_B, "CrashLoop", "differently", 9)),
        )],
    );
    observe_silent(&mut tracker, &report, 3);
}

/// A hold that clears while the row stays reported recovers as HeldCleared
/// with the remaining ledger carried truthfully — never a full-health claim
/// — and a ledger occurrence that is NEW ON THAT clearance reading degrades
/// as the honest remaining problem. This does not model a ledger change
/// already observed on an earlier held read: that absorbed case never
/// re-degrades at clearance, and it is pinned separately below.
#[test]
fn a_cleared_hold_recovers_with_the_remaining_ledger() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    observe(&mut tracker, &report, 1);

    // The hold cleared; the ledger entry stayed exactly as it was.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::HeldCleared,
            MARK_A
        )],
        "the raw held mark is the occurrence: {batch:?}"
    );
    assert!(batch.degraded.is_empty(), "{batch:?}");
    assert!(
        batch.recovered[0].remaining_problem,
        "the ledger is still there"
    );
    assert_eq!(batch.recovered[0].kind, InboxKind::Recovered);
    assert_eq!(batch.recovered[0].found_at, 2);

    // A second hold clears while a NEW ledger occurrence arrives ON THAT
    // SAME clearance reading: the recovery and the remaining degraded are
    // both emitted. The degraded mark is new on this reading itself — never
    // a stand-in for a ledger change observed on an earlier held read; that
    // absorbed case never duplicates here and is pinned by its own test.
    let mut tracker = AppTracker::new(TARGET);
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    observe(&mut tracker, &report, 1);
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(MARK_B, MARK_B, "BackOff", "crashing again", 1)),
        )],
    );
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::HeldCleared,
            MARK_A
        )],
        "{batch:?}"
    );
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-1", OccurrenceSource::Ledger, MARK_B)],
        "{batch:?}"
    );
    assert!(batch.recovered[0].remaining_problem);
}

/// A row the source stopped reporting, on a `Reached` read, recovers as
/// NoLongerReported — a removal fact, never a healthy or deletion claim —
/// carrying the prior occurrence mark.
#[test]
fn a_row_gone_while_reached_recovers_no_longer_reported() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![ledger_row_b()]);
    observe(&mut tracker, &report, 1);

    with_apps(&mut report, empty_rollup());
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-2",
            OccurrenceSource::Ledger,
            RecoveryReason::NoLongerReported,
            LEDGER_FIRST
        )],
        "{batch:?}"
    );
    assert!(!batch.recovered[0].remaining_problem);
    assert!(batch.degraded.is_empty(), "{batch:?}");
}

/// The aged-out reason is Core's own whole-second horizon at this reading's
/// `checked_at`: a row gone at exactly the horizon — or 999 ms past it,
/// which floors away — recovers NoLongerReported, and a full second past it
/// recovers HorizonElapsed.
#[test]
fn the_aged_out_boundary_is_cores_own_whole_second_floor() {
    for (delta_ms, expected) in [
        (0_u64, RecoveryReason::NoLongerReported),
        (999, RecoveryReason::NoLongerReported),
        (1_000, RecoveryReason::HorizonElapsed),
    ] {
        let mut tracker = AppTracker::new(TARGET);
        let mut report = fixture_report();
        with_problems(&mut report, vec![ledger_row_b()]);
        observe(&mut tracker, &report, 1);
        with_apps(&mut report, empty_rollup());

        let checked_at = stamp_ms(MARK_A) + horizon_ms() + delta_ms;
        let batch = observe_at(&mut tracker, &report, checked_at, 42);
        assert_eq!(
            recovered_marks(&batch),
            [(
                "shop",
                "shop-2",
                OccurrenceSource::Ledger,
                expected,
                LEDGER_FIRST
            )],
            "at +{delta_ms} ms past the horizon: {batch:?}"
        );
    }
}

/// The horizon reads this reading's own `checked_at`, never the caller's
/// `found_at`: the same empty current read checked before the boundary
/// recovers NoLongerReported even when the found_at is days later.
#[test]
fn the_horizon_reads_the_checked_at_never_the_found_at() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![ledger_row_b()]);
    observe(&mut tracker, &report, 1);
    with_apps(&mut report, empty_rollup());

    let checked_at = stamp_ms(MARK_A) + horizon_ms() + 999; // floors to the horizon
    let found_at = checked_at + horizon_ms() * 10; // ten days later
    let batch = observe_at(&mut tracker, &report, checked_at, found_at);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-2",
            OccurrenceSource::Ledger,
            RecoveryReason::NoLongerReported,
            LEDGER_FIRST
        )],
        "the later found_at must not age anything out: {batch:?}"
    );
    assert_eq!(
        batch.recovered[0].found_at, found_at,
        "the event time stays exact"
    );
}

/// A held row never ages out: a held row gone from a `Reached` read recovers
/// NoLongerReported with the held mark, however old the hold is.
#[test]
fn a_held_row_never_ages_out() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a()]);
    observe(&mut tracker, &report, 1);
    with_apps(&mut report, empty_rollup());

    let long_past = stamp_ms(MARK_A) + horizon_ms() * 3;
    let batch = observe_at(&mut tracker, &report, long_past, 42);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::NoLongerReported,
            MARK_A
        )],
        "a hold has no horizon: {batch:?}"
    );
}

/// An undateable mark or an undateable checked_at is never guessed into an
/// age: the recovery stays NoLongerReported, the raw occurrence carried, the
/// event time separate.
#[test]
fn an_invalid_stamp_or_clock_is_never_an_age_guess() {
    // An opaque, unparseable lastSeen was committed verbatim on the baseline.
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-2",
            None,
            Some(ledger(
                LEDGER_FIRST,
                "the-operator-wrote-this",
                "BackOff",
                "crashing",
                1,
            )),
        )],
    );
    observe(&mut tracker, &report, 1);
    with_apps(&mut report, empty_rollup());
    let batch = observe_at(&mut tracker, &report, stamp_ms(MARK_A), 42);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-2",
            OccurrenceSource::Ledger,
            RecoveryReason::NoLongerReported,
            LEDGER_FIRST
        )],
        "{batch:?}"
    );

    // A valid stamp but an undateable checked_at (u64::MAX names no
    // instant): no guessed age, still NoLongerReported.
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![ledger_row_b()]);
    observe(&mut tracker, &report, 1);
    with_apps(&mut report, empty_rollup());
    let batch = observe_at(&mut tracker, &report, u64::MAX, 42);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-2",
            OccurrenceSource::Ledger,
            RecoveryReason::NoLongerReported,
            LEDGER_FIRST
        )],
        "{batch:?}"
    );
}

/// A comparable read that did not reach the cluster suppresses removals: a
/// known-empty section on a partial read recovers nothing and retains the
/// rows, and the later `Reached` clearance still emits against the retained
/// baseline — nothing is lost.
#[test]
fn a_partial_reach_defers_removal_and_the_later_clearance_still_emits() {
    // A row missing from a partial read stays; the Reached read recovers it.
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a()]);
    observe(&mut tracker, &report, 1);
    with_partial_reach(&mut report);
    with_apps(&mut report, empty_rollup());
    let batch = observe(&mut tracker, &report, 2);
    expect_comparable(&batch, false, false);
    assert!(
        batch.recovered.is_empty() && batch.degraded.is_empty(),
        "{batch:?}"
    );

    // Still deferred on a repeated partial read.
    let batch = observe(&mut tracker, &report, 3);
    assert!(batch.recovered.is_empty(), "{batch:?}");

    // The Reached clearance happens, against the retained baseline.
    report.reach = ClusterReach::Reached;
    let batch = observe(&mut tracker, &report, 4);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::NoLongerReported,
            MARK_A
        )],
        "the deferred removal emits once the read is Reached: {batch:?}"
    );

    // A hold that cleared on a partial read stays deferred, then recovers as
    // HeldCleared on the Reached read.
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    observe(&mut tracker, &report, 1);
    with_partial_reach(&mut report);
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    let batch = observe(&mut tracker, &report, 2);
    expect_comparable(&batch, false, false);
    assert!(
        batch.recovered.is_empty(),
        "partial reads never recover: {batch:?}"
    );
    report.reach = ClusterReach::Reached;
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::HeldCleared,
            MARK_A
        )],
        "{batch:?}"
    );
    assert!(batch.recovered[0].remaining_problem);
    assert!(
        batch.degraded.is_empty(),
        "the ledger mark never changed: {batch:?}"
    );
}

/// Positive facts still process on a partial read: a new application
/// degrades exactly once, the merged marks keep repeats silent, and the
/// later `Reached` read of the same rows emits no duplicate.
#[test]
fn a_new_app_on_a_partial_reach_emits_exactly_once() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(&mut report, empty_rollup());
    observe(&mut tracker, &report, 1);

    with_partial_reach(&mut report);
    with_problems(&mut report, vec![held_row_a()]);
    let batch = observe(&mut tracker, &report, 2);
    expect_comparable(&batch, false, false);
    assert_eq!(
        degraded_marks(&batch),
        [("shop", "shop-1", OccurrenceSource::Held, MARK_A)],
        "{batch:?}"
    );

    // The repeated partial snapshot emits nothing: the marks were merged.
    observe_silent(&mut tracker, &report, 3);

    // The words change under the same marks: nothing.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "other", "words")),
            None,
        )],
    );
    observe_silent(&mut tracker, &report, 4);

    // And the later Reached read of the same rows adds no duplicate.
    report.reach = ClusterReach::Reached;
    observe_silent(&mut tracker, &report, 5);
}

/// A foreign target is refused as a structured mismatch that touches no
/// state; trackers are per-instance with nothing shared; the observed report
/// is never mutated.
#[test]
fn a_wrong_target_is_refused_trackers_are_isolated_reports_untouched() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(&mut report, vec![held_row_a(), ledger_row_b()]);
    let before = report.clone();

    let mut other = report.clone();
    other.target.name = "fixture-staging".to_string();
    let mismatch = tracker
        .observe(&inputs::project_reading(&other, 9), 9)
        .expect_err("a foreign target is refused");
    assert_eq!(
        mismatch,
        TargetMismatch {
            expected: TARGET.to_string(),
            actual: "fixture-staging".to_string(),
        },
        "{mismatch:?}"
    );

    // The refused read committed nothing: this tracker's own first read is
    // still the baseline, and the report is untouched.
    let batch = observe(&mut tracker, &report, 10);
    assert!(batch.degraded.is_empty(), "{batch:?}");
    expect_comparable(&batch, true, true);
    assert_eq!(report, before, "the observed report is untouched");

    // A second tracker for the same target shares nothing: the same rows are
    // its own first comparable read, so they are its baseline too.
    let mut second = AppTracker::new(TARGET);
    let fresh = observe(&mut second, &report, 11);
    assert!(fresh.degraded.is_empty(), "{fresh:?}");
    expect_comparable(&fresh, true, true);
}

/// The event time is exactly the caller's `found_at` — `0` and `u64::MAX`
/// included, with no arithmetic — and never the reading's own `checked_at`.
#[test]
fn found_at_is_carried_exactly_including_the_extremes() {
    let mut empty = fixture_report();
    with_apps(&mut empty, empty_rollup());
    let mut with_row = fixture_report();
    with_problems(&mut with_row, vec![held_row_a()]);

    for found_at in [0_u64, u64::MAX] {
        let mut tracker = AppTracker::new(TARGET);
        // The baseline read carries no fact; the row arrives afterwards.
        tracker
            .observe(&inputs::project_reading(&empty, 7), 7)
            .expect("the baseline read answers for the tracker's own target");
        let batch = tracker
            .observe(&inputs::project_reading(&with_row, 7), found_at)
            .expect("the reading answers for the tracker's own target");
        assert_eq!(batch.degraded.len(), 1, "{batch:?}");
        assert_eq!(batch.degraded[0].found_at, found_at, "typed: {found_at}");
        assert_ne!(
            batch.degraded[0].found_at, 7,
            "the event time is found_at, never the sample's checked_at"
        );
    }
}

/// Every emitted fact carries the actual frozen wire kind — Degraded or
/// Recovered — never a shadow kind and never an invented one.
#[test]
fn every_fact_carries_the_actual_frozen_kinds() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(&mut report, empty_rollup());
    observe(&mut tracker, &report, 1);

    with_problems(&mut report, vec![held_row_a()]);
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(batch.degraded.len(), 1, "{batch:?}");
    assert_eq!(batch.degraded[0].kind, InboxKind::Degraded);

    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(batch.recovered.len(), 1, "{batch:?}");
    assert_eq!(batch.recovered[0].kind, InboxKind::Recovered);
}

/// Equal stamps are legitimate: a held+ledger row whose held mark and
/// ledger firstSeen are the SAME raw stamp recovers twice with the same
/// mark and kind but DISTINCT origins — Held when the hold clears (the
/// ledger still present), then Ledger when the row goes entirely (the hold
/// was already cleared, so the prior channel is the ledger).
#[test]
fn an_equal_stamp_row_recovers_twice_with_distinct_origins() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(MARK_A, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    observe(&mut tracker, &report, 1);

    // The hold clears; the ledger entry with the same raw stamp stays.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(MARK_A, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::HeldCleared,
            MARK_A
        )],
        "the cleared hold owns the shared mark: {batch:?}"
    );
    assert!(batch.degraded.is_empty(), "{batch:?}");
    assert!(batch.recovered[0].remaining_problem);

    // The row goes entirely: the prior channel is now the ledger only, so
    // the same stamp recovers again with the Ledger origin.
    with_apps(&mut report, empty_rollup());
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Ledger,
            RecoveryReason::NoLongerReported,
            MARK_A
        )],
        "same mark, same kind, distinct origin: {batch:?}"
    );
    assert!(batch.degraded.is_empty(), "{batch:?}");
    assert!(!batch.recovered[0].remaining_problem);
}

/// A ledger occurrence actually observed while the row was held was
/// absorbed by that held read (held dominates, the marks merge), so the
/// later clearance of the SAME already-observed mark emits only the
/// HeldCleared recovery with the remaining ledger — never a duplicate
/// ledger degradation.
#[test]
fn a_ledger_change_observed_under_a_hold_does_not_duplicate_at_clearance() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(LEDGER_FIRST, MARK_A, "BackOff", "crashing", 2)),
        )],
    );
    observe(&mut tracker, &report, 1);

    // Under the hold a NEW ledger occurrence is reported: held dominates,
    // nothing emits, and the held read absorbs the new mark into the state.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, "NotReady", "waiting")),
            Some(ledger(MARK_B, MARK_B, "BackOff", "crashing again", 5)),
        )],
    );
    observe_silent(&mut tracker, &report, 2);

    // The hold clears; the ledger mark is the same already-observed one.
    with_problems(
        &mut report,
        vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(MARK_B, MARK_B, "BackOff", "crashing again", 5)),
        )],
    );
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        recovered_marks(&batch),
        [(
            "shop",
            "shop-1",
            OccurrenceSource::Held,
            RecoveryReason::HeldCleared,
            MARK_A
        )],
        "{batch:?}"
    );
    assert!(batch.recovered[0].remaining_problem);
    assert!(
        batch.degraded.is_empty(),
        "no duplicate degradation: {batch:?}"
    );
}
