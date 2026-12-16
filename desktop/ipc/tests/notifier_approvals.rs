// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's first real approval diff, pinned from outside the crate
//! (WI-707): one caller-owned, per-store-and-target [`ApprovalTracker`] turns
//! each provided [`Reading`] into the approval facts that reading newly
//! introduces, and keeps its last-known subject set intact across unknown and
//! unkeyable reads.
//!
//! Every input here is declared scripted test data: a pure core fixture report
//! whose `plans` section is overwritten with actual [`PendingPlan`] values, or
//! an explicit unknown section class. Every emitted fact comes out of the
//! actual Rust diff in [`approvals`] — nothing is prebuilt, and no reader,
//! clock, store, OS notification or persistence is involved anywhere.
//!
//! These tests pin THIS leaf only: approval facts and last-known/unknown
//! semantics. The source-mutation campaign, the other twelve event kinds and
//! the occurrence-persistence proof remain future leaves, and none of them is
//! claimed here.

use std::collections::BTreeMap;

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::status::{Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;

use approvals::{ApprovalBatch, ApprovalTracker, Comparison, TargetMismatch, UncomparableReason};

/// The fixture header's own target name ([`fixture_status`] always answers for
/// it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// Plan A's identity pieces (B36): namespace, name and the raw creation mark.
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// A pure core fixture read ([`StatusCase::Healthy`] answers the plans section
/// known-empty). The report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// Scripted input: overwrite the plans section with the given actual Core
/// [`PendingPlan`] values, exactly as a real read would have produced them.
fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
}

/// Scripted input: the plans section was asked for and refused.
fn with_plans_not_read(report: &mut StatusReport) {
    report.plans = Section::NotRead {
        error: refusal_error(),
    };
}

/// Scripted input: the plans section was never asked.
fn with_plans_not_checked(report: &mut StatusReport) {
    report.plans = Section::NotChecked;
}

/// One actual [`PendingPlan`] with a complete B36 identity and the given
/// classification (which is not part of identity).
fn plan(namespace: &str, name: &str, created: &str, classification: Option<&str>) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: classification.map(str::to_string),
        created: Some(created.to_string()),
    }
}

/// The tests' workhorse plan A.
fn a_plan() -> PendingPlan {
    plan(A_NS, A_NAME, A_MARK, Some("destructive"))
}

/// The tests' second plan B.
fn b_plan() -> PendingPlan {
    plan(B_NS, B_NAME, B_MARK, Some("routine"))
}

/// The projection the tracker actually observes: one borrowed [`Reading`] over
/// the report, stamped with the given instant — no reader involved.
fn reading(report: &StatusReport, checked_at: u64) -> inputs::Reading<'_> {
    inputs::project_reading(report, checked_at)
}

/// One observation for the tracker's own target, at the given instant.
fn observe(tracker: &mut ApprovalTracker, report: &StatusReport, found_at: u64) -> ApprovalBatch {
    tracker
        .observe(&reading(report, found_at), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// The emitted facts' identities, in the order they were emitted.
fn subjects(batch: &ApprovalBatch) -> Vec<(&str, &str, &str)> {
    batch
        .found
        .iter()
        .map(|found| {
            (
                found.namespace.as_str(),
                found.name.as_str(),
                found.created.as_str(),
            )
        })
        .collect()
}

/// The batch's reason class, failing loudly when the read compared instead.
fn expect_uncomparable(batch: &ApprovalBatch) -> UncomparableReason {
    match batch.comparison {
        Comparison::Uncomparable { reason } => reason,
        Comparison::Comparable { first_comparable } => {
            panic!("the read compared (first: {first_comparable}): {batch:?}")
        }
    }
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

/// A first known-empty read establishes the comparable baseline and emits
/// nothing; a plan appearing afterwards is new, and is not the initial marker
/// (the baseline, not the plan's arrival, was first).
#[test]
fn a_first_known_empty_read_then_plan_a_is_new_and_not_initial() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();

    let baseline = observe(&mut tracker, &report, 1_000);
    assert!(
        baseline.found.is_empty(),
        "known-empty emits nothing: {baseline:?}"
    );
    assert_eq!(
        baseline.comparison,
        Comparison::Comparable {
            first_comparable: true
        },
        "{baseline:?}"
    );

    with_plans(&mut report, vec![a_plan()]);
    let batch = observe(&mut tracker, &report, 2_000);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert_eq!(
        batch.comparison,
        Comparison::Comparable {
            first_comparable: false
        },
        "{batch:?}"
    );
    assert!(!batch.found[0].initial);
    assert!(batch.found[0].notification_candidate());
}

/// The first comparable read carrying a plan is the initial marker (B93):
/// the fact exists, is marked initial, and is not a notification candidate.
#[test]
fn the_first_comparable_read_is_the_initial_marker_and_not_a_notification() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);

    let batch = observe(&mut tracker, &report, 1_770_000_000_000);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert!(batch.found[0].initial, "{batch:?}");
    assert!(!batch.found[0].notification_candidate(), "B93: inbox only");
}

/// Repeating a known subject, reordering the snapshot and changing only a
/// plan's classification all emit nothing: identity is namespace, name and
/// creation mark — never cluster order, never classification, never an age.
#[test]
fn repeats_reorders_and_classification_changes_emit_nothing() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();

    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    // The very same subject again.
    let repeat = observe(&mut tracker, &report, 2);
    assert!(repeat.found.is_empty(), "{repeat:?}");

    // Classification changed; identity did not.
    with_plans(
        &mut report,
        vec![plan(A_NS, A_NAME, A_MARK, Some("routine"))],
    );
    let reclassified = observe(&mut tracker, &report, 3);
    assert!(reclassified.found.is_empty(), "{reclassified:?}");

    // A second plan arrives and is emitted once; after that, the cluster's
    // listing order is not an identity change.
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let introduced = observe(&mut tracker, &report, 4);
    assert_eq!(
        subjects(&introduced),
        [(B_NS, B_NAME, B_MARK)],
        "{introduced:?}"
    );

    with_plans(&mut report, vec![b_plan(), a_plan()]);
    let reordered = observe(&mut tracker, &report, 5);
    assert!(reordered.found.is_empty(), "{reordered:?}");
}

/// `NotRead` and `NotChecked` are unknown classes: they emit nothing, keep the
/// last-known set exact, and are explicitly uncomparable — never an empty or
/// zero answer. The next known read emits only what is actually new.
#[test]
fn unknown_reads_keep_last_known_and_only_the_new_plan_emits() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    with_plans_not_read(&mut report);
    let refused = observe(&mut tracker, &report, 2);
    assert!(refused.found.is_empty(), "{refused:?}");
    assert_eq!(
        expect_uncomparable(&refused),
        UncomparableReason::NotRead,
        "{refused:?}"
    );

    with_plans_not_checked(&mut report);
    let skipped = observe(&mut tracker, &report, 3);
    assert!(skipped.found.is_empty(), "{skipped:?}");
    assert_eq!(
        expect_uncomparable(&skipped),
        UncomparableReason::NotChecked,
        "{skipped:?}"
    );

    // The unknown reads committed nothing: A stays known, only B is new.
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let batch = observe(&mut tracker, &report, 4);
    assert_eq!(subjects(&batch), [(B_NS, B_NAME, B_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "{batch:?}");
}

/// An unknown-first tracker has no baseline yet; the first known read is
/// therefore still the initial marker (B30: unknown-to-known compares last
/// known, and an unknown read never stands in for a baseline).
#[test]
fn an_unknown_first_read_defers_the_baseline_so_the_first_plan_is_initial() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();

    with_plans_not_checked(&mut report);
    let skipped = observe(&mut tracker, &report, 1);
    assert!(skipped.found.is_empty(), "{skipped:?}");
    assert_eq!(
        expect_uncomparable(&skipped),
        UncomparableReason::NotChecked,
        "{skipped:?}"
    );

    with_plans(&mut report, vec![a_plan()]);
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert!(batch.found[0].initial, "{batch:?}");
}

/// A known-empty gap between two plans of the same namespace and name makes
/// the reappearance a new subject through its new creation mark — the raw
/// mark is opaque, and no occurrence timestamp or counter is invented.
#[test]
fn a_known_empty_gap_makes_a_new_creation_mark_a_new_subject() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();

    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    // The plan was decided and garbage-collected: known-empty, not unknown.
    with_plans(&mut report, vec![]);
    let emptied = observe(&mut tracker, &report, 2);
    assert!(emptied.found.is_empty(), "{emptied:?}");
    assert_eq!(
        emptied.comparison,
        Comparison::Comparable {
            first_comparable: false
        },
        "{emptied:?}"
    );

    // The same namespace/name returns with a new creation mark: a new subject.
    with_plans(&mut report, vec![plan(A_NS, A_NAME, B_MARK, None)]);
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, B_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "{batch:?}");
    assert_eq!(batch.found[0].created, B_MARK, "the raw mark, verbatim");
}

/// A known-empty read really removes the old keys, without reverting to a
/// never-comparable tracker. This tests current-minus-last-known facts, not
/// Inbox insertion/deduplication or a new creation generation.
#[test]
fn a_known_empty_read_discards_old_keys_without_resetting_the_baseline() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    with_plans(&mut report, vec![]);
    let emptied = observe(&mut tracker, &report, 2);
    assert!(emptied.found.is_empty());
    assert_eq!(
        emptied.comparison,
        Comparison::Comparable {
            first_comparable: false
        }
    );

    // The same subject is newly present relative to the actual empty set.
    with_plans(&mut report, vec![a_plan()]);
    let returned = observe(&mut tracker, &report, 3);
    assert_eq!(subjects(&returned), [(A_NS, A_NAME, A_MARK)]);
    assert!(!returned.found[0].initial);
    assert!(returned.found[0].notification_candidate());
}

/// The event time is exactly the caller's `found_at` — `0` and `u64::MAX`
/// included, with no arithmetic — and never the reading's own `checked_at`.
#[test]
fn found_at_is_carried_exactly_including_the_extremes() {
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);

    for found_at in [0_u64, u64::MAX] {
        let mut tracker = ApprovalTracker::new(TARGET);
        // The reading's own stamp deliberately differs from the caller's.
        let batch = tracker
            .observe(&reading(&report, 7), found_at)
            .expect("the reading answers for the tracker's own target");
        assert_eq!(batch.found.len(), 1, "{batch:?}");
        assert_eq!(batch.found[0].found_at, found_at, "typed: {found_at}");
        assert_ne!(
            batch.found[0].found_at, 7,
            "the event time is found_at, never the sample's checked_at"
        );
    }
}

/// A reading for another target is refused as a structured mismatch — both
/// names side by side, no events — and the refused call touches no state: the
/// tracker's own first real read afterwards is still the initial marker.
#[test]
fn a_wrong_target_is_a_structured_mismatch_that_touches_no_state() {
    let mut tracker = ApprovalTracker::new(TARGET);

    let mut other = fixture_report();
    other.target.name = "fixture-staging".to_string();

    let mismatch = tracker
        .observe(&reading(&other, 9), 9)
        .expect_err("a foreign target is refused");
    assert_eq!(
        mismatch,
        TargetMismatch {
            expected: TARGET.to_string(),
            actual: "fixture-staging".to_string(),
        },
        "{mismatch:?}"
    );

    // The refused read committed no baseline for this tracker.
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    let batch = observe(&mut tracker, &report, 10);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert!(batch.found[0].initial, "the mismatch changed nothing");
}

/// Trackers share nothing: a second tracker for the same target starts from
/// its own unknown, and no global or static state exists to leak between
/// caller-owned instances.
#[test]
fn trackers_are_isolated_with_no_shared_state() {
    let mut first = ApprovalTracker::new(TARGET);
    let mut second = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);

    let known = observe(&mut first, &report, 1);
    assert_eq!(subjects(&known), [(A_NS, A_NAME, A_MARK)], "{known:?}");
    assert!(known.found[0].initial, "a fresh tracker: {known:?}");

    let fresh = observe(&mut second, &report, 2);
    assert_eq!(subjects(&fresh), [(A_NS, A_NAME, A_MARK)], "{fresh:?}");
    assert!(fresh.found[0].initial, "the other tracker knew nothing");
}

/// One plan missing any nonempty identity component makes the whole read
/// uncomparable (`MissingIdentity`): no subject is invented, nothing is
/// emitted, the last-known set is preserved — and the unkeyable read is an
/// explicit guard, never a known-empty answer that would reset the baseline.
#[test]
fn unkeyable_identity_reports_missing_identity_and_preserves_last_known() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    // Missing namespace.
    let mut no_ns = a_plan();
    no_ns.namespace = None;
    with_plans(&mut report, vec![no_ns]);
    let batch = observe(&mut tracker, &report, 2);
    assert!(batch.found.is_empty(), "{batch:?}");
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity,
        "{batch:?}"
    );

    // Empty namespace.
    with_plans(&mut report, vec![plan("", A_NAME, A_MARK, None)]);
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity
    );

    // Missing name.
    let mut no_name = a_plan();
    no_name.name = None;
    with_plans(&mut report, vec![no_name]);
    let batch = observe(&mut tracker, &report, 4);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity
    );

    // Empty name.
    with_plans(&mut report, vec![plan(A_NS, "", A_MARK, None)]);
    let batch = observe(&mut tracker, &report, 5);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity,
        "{batch:?}"
    );

    // Missing creation mark.
    let mut no_mark = a_plan();
    no_mark.created = None;
    with_plans(&mut report, vec![no_mark]);
    let batch = observe(&mut tracker, &report, 6);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity,
        "{batch:?}"
    );

    // Empty creation mark: nonempty is part of the identity rule.
    with_plans(&mut report, vec![plan(A_NS, A_NAME, "", None)]);
    let batch = observe(&mut tracker, &report, 7);
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::MissingIdentity,
        "{batch:?}"
    );

    // The guard preserved the baseline: A is still known, only B is new —
    // the unkeyable reads never stood in for a known-empty reset.
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let batch = observe(&mut tracker, &report, 8);
    assert_eq!(subjects(&batch), [(B_NS, B_NAME, B_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "{batch:?}");
}

/// Two plans with the same complete identity are ambiguous: the read is
/// explicitly uncomparable rather than picking one, and the last-known set is
/// preserved.
#[test]
fn a_duplicated_identity_is_ambiguous_and_preserves_last_known() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1);

    with_plans(&mut report, vec![a_plan(), a_plan()]);
    let batch = observe(&mut tracker, &report, 2);
    assert!(batch.found.is_empty(), "{batch:?}");
    assert_eq!(
        expect_uncomparable(&batch),
        UncomparableReason::AmbiguousIdentity,
        "{batch:?}"
    );

    // Still preserved: B arrives and is the only new subject.
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let batch = observe(&mut tracker, &report, 3);
    assert_eq!(subjects(&batch), [(B_NS, B_NAME, B_MARK)], "{batch:?}");
}

/// Every identity piece and the classification ride exactly as the current
/// core plan carries them: the raw creation mark verbatim, a `None`
/// classification staying `None`, and the fact naming the actual target.
#[test]
fn identity_and_classification_are_forwarded_exactly() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();

    with_plans(
        &mut report,
        vec![plan(
            "apprafter-system",
            "p-1",
            "2026-11-01T12:00:00Z",
            Some("destructive"),
        )],
    );
    let batch = observe(&mut tracker, &report, 1);
    assert_eq!(batch.found.len(), 1, "{batch:?}");
    assert_eq!(batch.target, TARGET, "{batch:?}");
    assert_eq!(batch.found[0].target, TARGET, "{batch:?}");
    assert_eq!(batch.found[0].namespace, "apprafter-system");
    assert_eq!(batch.found[0].name, "p-1");
    assert_eq!(batch.found[0].created, "2026-11-01T12:00:00Z");
    assert_eq!(
        batch.found[0].classification.as_deref(),
        Some("destructive")
    );

    // A plan without a classification forwards `None`, not an invented word.
    with_plans(
        &mut report,
        vec![plan("shop", "shop-3", "2026-11-02T08:30:00Z", None)],
    );
    let batch = observe(&mut tracker, &report, 2);
    assert_eq!(batch.found.len(), 1, "{batch:?}");
    assert_eq!(batch.found[0].classification, None, "{batch:?}");
}

/// Every emitted fact carries the actual frozen [`InboxKind::Approval`] —
/// the wire enum's own variant, never a shadow kind.
#[test]
fn every_fact_is_the_actual_frozen_approval_kind() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan(), b_plan()]);

    let batch = observe(&mut tracker, &report, 1);
    assert_eq!(batch.found.len(), 2, "{batch:?}");
    for found in &batch.found {
        assert_eq!(found.kind, InboxKind::Approval);
    }
}

/// The observed source report is never mutated: the tracker borrows the
/// reading's facts and changes only its own last-known state.
#[test]
fn the_source_report_is_never_mutated() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    let before = report.clone();

    let first = observe(&mut tracker, &report, 1);
    assert_eq!(first.found.len(), 1, "{first:?}");
    observe(&mut tracker, &report, 2);
    assert_eq!(report, before, "the observed report is untouched");
}

/// A foreground-like cached reading — the sampled report reused as-is, no
/// reader constructed or called — still diffs exactly once, whatever the
/// instant stamps say: freshness gates reads, never the diff (B87), and a
/// repeated snapshot emits no duplicates.
#[test]
fn a_reused_cached_reading_diffs_a_new_plan_exactly_once_without_a_reader() {
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    let mut tracker = ApprovalTracker::new(TARGET);

    let baseline = observe(&mut tracker, &report, 1);
    assert_eq!(
        subjects(&baseline),
        [(A_NS, A_NAME, A_MARK)],
        "{baseline:?}"
    );

    with_plans(&mut report, vec![a_plan(), b_plan()]);
    // One cached reading object, observed twice; its sample stamp is ancient
    // and no TTL gate refuses it.
    let cached = reading(&report, 0);

    let first = tracker
        .observe(&cached, 42)
        .expect("the cached reading answers for the tracker's own target");
    assert_eq!(subjects(&first), [(B_NS, B_NAME, B_MARK)], "{first:?}");
    assert_eq!(first.found.len(), 1, "exactly once: {first:?}");

    let second = tracker
        .observe(&cached, 42)
        .expect("the cached reading answers for the tracker's own target");
    assert!(second.found.is_empty(), "the snapshot repeats: {second:?}");
}
