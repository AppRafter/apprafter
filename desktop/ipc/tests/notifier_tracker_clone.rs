// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-740: owned tracker drafts — the four caller-owned notifier trackers
//! ([`ApprovalTracker`], [`AppTracker`], [`PlatformTracker`] and
//! [`BackupCompletionTracker`]) carry `Debug + Clone`, and a clone is a deep,
//! independent draft: it emits its own facts from its own state, in both
//! directions, on the actual diff machines.
//!
//! Every input here is declared scripted test data: a pure core fixture
//! [`StatusReport`] whose sections are overwritten with actual Core values,
//! or explicit unknown section classes. Every emitted fact comes out of the
//! actual Rust tracker — nothing is prebuilt, and no reader, clock, store,
//! OS notification or persistence is involved anywhere.
//!
//! These tests pin THIS leaf only: the derives exist, and each clone is state
//! independent — the same new reading emits in BOTH drafts (shared state
//! would silence the second observer), one side's clear/advance never leaks
//! into the other, a repeat never duplicates, and unknown reads retain
//! last-known. The all13 scripted producer, occurrence persistence and the
//! source-mutation campaign remain future leaves, and none of them is
//! claimed here.

use std::collections::BTreeMap;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{
    AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
};
use apprafter_core::status::{
    BackupHealth, BackupsView, Health, Section, StatusReport, StatusSummary, TargetHeader,
};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;
use jiff::Timestamp;

#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use applications::{AppTracker, Comparison as AppComparison, OccurrenceSource, RecoveryReason};
use approvals::{ApprovalTracker, Comparison as ApprovalComparison};
use backup_completion::BackupCompletionTracker;
use inputs::project_reading;
use platform::{PlatformFact, PlatformTracker};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";

/// A pure core fixture read ([`StatusCase::Healthy`]). The report is
/// synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic for a `NotRead` section, declared input.
fn refusal_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed: connection refused".into(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::new(),
    }
}

// ── Approvals (the WI-707 machine) ──────────────────────────────────────────

/// Plan A's identity pieces (namespace, name, raw creation mark).
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// Scripted input: overwrite the plans section with actual Core plans.
fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
}

/// Scripted input: the plans section was asked for and refused (unknown).
fn with_plans_not_read(report: &mut StatusReport) {
    report.plans = Section::NotRead {
        error: refusal_error(),
    };
}

/// One actual [`PendingPlan`] with a complete identity and classification.
fn plan(namespace: &str, name: &str, created: &str, classification: &str) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: Some(classification.to_string()),
        created: Some(created.to_string()),
    }
}

/// The tests' workhorse plan A.
fn a_plan() -> PendingPlan {
    plan(A_NS, A_NAME, A_MARK, "destructive")
}

/// The tests' second plan B.
fn b_plan() -> PendingPlan {
    plan(B_NS, B_NAME, B_MARK, "routine")
}

/// One observation for the tracker's own target, at the given instant.
fn approval_observe(
    tracker: &mut ApprovalTracker,
    report: &StatusReport,
    found_at: u64,
) -> approvals::ApprovalBatch {
    tracker
        .observe(&project_reading(report, found_at), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// The emitted facts' identities, in the order they were emitted.
fn approval_subjects(batch: &approvals::ApprovalBatch) -> Vec<(&str, &str, &str)> {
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

/// The approval clone is a deep draft: baseline A, clone, then A+B must emit
/// B in BOTH trackers independently; the clone's known-empty read clears only
/// its own keys; the original's repeat never duplicates; and the clone's own
/// empty baseline still introduces A again. An unknown read retains
/// last-known everywhere.
#[test]
fn approval_tracker_clone_is_a_deep_independent_draft() {
    let mut original = ApprovalTracker::new(TARGET);
    let mut baseline = fixture_report();
    with_plans(&mut baseline, vec![a_plan()]);
    let batch = approval_observe(&mut original, &baseline, 1_000);
    assert_eq!(approval_subjects(&batch), vec![(A_NS, A_NAME, A_MARK)]);
    assert!(batch.found[0].initial, "first comparable read: {batch:?}");

    // An unchanged clone formats exactly as its source before any divergence.
    let mut clone = original.clone();
    assert!(approval_observe(&mut original, &baseline, 1_001)
        .found
        .is_empty());
    assert!(approval_observe(&mut clone, &baseline, 1_001)
        .found
        .is_empty());
    assert_eq!(format!("{original:?}"), format!("{clone:?}"));

    // A refused (unknown) read changes nothing anywhere.
    let mut unknown = fixture_report();
    with_plans_not_read(&mut unknown);
    assert!(approval_observe(&mut original, &unknown, 1_002)
        .found
        .is_empty());
    assert_eq!(format!("{original:?}"), format!("{clone:?}"));

    // The same NEW reading must make BOTH drafts emit B independently: a
    // shared state would silence the second observer.
    let mut both = fixture_report();
    with_plans(&mut both, vec![a_plan(), b_plan()]);
    for (name, tracker) in [("original", &mut original), ("clone", &mut clone)] {
        let batch = approval_observe(tracker, &both, 2_000);
        assert_eq!(
            approval_subjects(&batch),
            vec![(B_NS, B_NAME, B_MARK)],
            "{name}"
        );
        let fact = &batch.found[0];
        assert!(!fact.initial, "{name}: {fact:?}");
        assert_eq!(fact.target, TARGET);
        assert_eq!(fact.classification.as_deref(), Some("routine"));
        assert_eq!(fact.found_at, 2_000);
        assert_eq!(fact.kind, InboxKind::Approval);
        assert!(fact.notification_candidate());
    }

    // The clone reads a known-empty section: only ITS keys clear.
    let empty = fixture_report();
    let cleared = approval_observe(&mut clone, &empty, 3_000);
    assert!(cleared.found.is_empty(), "{cleared:?}");
    assert!(matches!(
        cleared.comparison,
        ApprovalComparison::Comparable {
            first_comparable: false
        }
    ));

    // The original's repeat of A+B emits no duplicates.
    assert!(approval_observe(&mut original, &both, 3_001)
        .found
        .is_empty());

    // The clone's own empty baseline: A is new to it again.
    let again = approval_observe(&mut clone, &baseline, 3_002);
    assert_eq!(approval_subjects(&again), vec![(A_NS, A_NAME, A_MARK)]);
    assert!(
        !again.found[0].initial,
        "not a first comparable read: {again:?}"
    );
}

// ── Applications (the WI-714 machine) ───────────────────────────────────────

/// The held row's raw `lastTransitionTime` and the ledger stamps hang off
/// this instant.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The ledger row's raw `firstSeen`.
const LEDGER_FIRST: &str = "2026-10-16T09:00:00Z";

/// One actual [`HeldReconcile`] with a raw, nonempty `since` mark.
fn held(since: &str, reason: &str, message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some(since.to_string()),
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

/// Scripted input: overwrite the apps section with the given problem rows.
fn with_problems(report: &mut StatusReport, problems: Vec<ProblemApp>) {
    report.apps = Section::Read {
        value: AppRollup {
            checked: problems.len() as u32,
            problems,
            pinned: Vec::new(),
            naming_failed: false,
            window_hours: PROBLEM_HORIZON_HOURS,
        },
    };
}

/// Scripted input: a known-empty apps rollup (the core answered, no rows).
fn with_no_problems(report: &mut StatusReport) {
    report.apps = Section::Read {
        value: AppRollup {
            checked: 0,
            problems: Vec::new(),
            pinned: Vec::new(),
            naming_failed: false,
            window_hours: PROBLEM_HORIZON_HOURS,
        },
    };
}

/// One observation whose reading stamp differs from the event time.
fn app_observe_at(
    tracker: &mut AppTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> applications::AppBatch {
    tracker
        .observe(&project_reading(report, checked_at), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// One observation for the tracker's own target, at the given instant.
fn app_observe(
    tracker: &mut AppTracker,
    report: &StatusReport,
    found_at: u64,
) -> applications::AppBatch {
    app_observe_at(tracker, report, found_at, found_at)
}

/// The degraded facts' identities, sources and raw marks, in emitted order.
fn degraded_marks(batch: &applications::AppBatch) -> Vec<(&str, &str, OccurrenceSource, &str)> {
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

/// The recovered facts' identities, origins, reasons and raw marks.
fn recovered_marks(
    batch: &applications::AppBatch,
) -> Vec<(&str, &str, OccurrenceSource, RecoveryReason, &str)> {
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

/// The application clone is a deep draft: baseline A silently, clone, then
/// A+B must degrade B in BOTH trackers independently; the clone's reached
/// known-empty read recovers only its own rows; the original keeps its own
/// A+B state (repeat emits nothing) and its later reached-empty read recovers
/// ITS OWN rows — the positive proof the clearance never leaked.
#[test]
fn app_tracker_clone_is_a_deep_independent_draft() {
    let mut original = AppTracker::new(TARGET);
    let mut baseline = fixture_report();
    baseline.reach = ClusterReach::Reached;
    with_problems(&mut baseline, vec![held_row_a()]);
    let batch = app_observe(&mut original, &baseline, 1_000);
    assert!(
        batch.degraded.is_empty() && batch.recovered.is_empty(),
        "first known read baselines: {batch:?}"
    );

    // An unchanged clone formats exactly as its source before any divergence.
    let mut clone = original.clone();
    assert!(app_observe(&mut original, &baseline, 1_001)
        .degraded
        .is_empty());
    assert!(app_observe(&mut clone, &baseline, 1_001)
        .degraded
        .is_empty());
    assert_eq!(format!("{original:?}"), format!("{clone:?}"));

    // The same NEW reading must degrade B in BOTH drafts independently.
    let mut both = fixture_report();
    both.reach = ClusterReach::Reached;
    with_problems(&mut both, vec![held_row_a(), ledger_row_b()]);
    for (name, tracker) in [("original", &mut original), ("clone", &mut clone)] {
        let batch = app_observe(tracker, &both, 2_000);
        assert_eq!(
            degraded_marks(&batch),
            vec![("shop", "shop-2", OccurrenceSource::Ledger, LEDGER_FIRST)],
            "{name}"
        );
        assert!(matches!(
            batch.comparison,
            AppComparison::Comparable {
                first_comparable: false,
                reached: true
            }
        ));
    }

    // A reached, known-empty read recovers only the CLONE's own rows.
    let mut empty = fixture_report();
    empty.reach = ClusterReach::Reached;
    with_no_problems(&mut empty);
    let recovered = app_observe_at(&mut clone, &empty, stamp_ms(MARK_A), 3_000);
    assert_eq!(
        recovered_marks(&recovered),
        vec![
            (
                "shop",
                "shop-1",
                OccurrenceSource::Held,
                RecoveryReason::NoLongerReported,
                MARK_A
            ),
            (
                "shop",
                "shop-2",
                OccurrenceSource::Ledger,
                RecoveryReason::NoLongerReported,
                LEDGER_FIRST
            ),
        ],
        "{recovered:?}"
    );
    assert_eq!(recovered.recovered[0].kind, InboxKind::Recovered);

    // The original keeps its own A+B state: the repeat emits nothing new.
    let repeat = app_observe(&mut original, &both, 3_001);
    assert!(
        repeat.degraded.is_empty() && repeat.recovered.is_empty(),
        "no duplicates on the original: {repeat:?}"
    );

    // The original's own later reached-empty read recovers ITS OWN rows —
    // the clone's clearance never leaked into the original's state.
    let own = app_observe_at(&mut original, &empty, stamp_ms(MARK_A), 3_002);
    assert_eq!(recovered_marks(&own).len(), 2, "{own:?}");
}

// ── Platform (the WI-715 machine) ───────────────────────────────────────────

/// The synthetic platform tests' own target name.
const SYN_TARGET: &str = "syn-prod";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";
/// The attention row's raw `lastTransitionTime`.
const LTT: &str = "2026-02-02T00:00:00Z";

/// A synthetic summary with the update candidate supplied exactly as Core's
/// own summary computed it.
fn platform_summary(upgrade_available: Option<&str>) -> StatusSummary {
    StatusSummary {
        health: Health::Ok,
        approvals: Some(0),
        problem_apps: Some(0),
        platform_version: Some("1.4.2".to_string()),
        upgrade_available: upgrade_available.map(str::to_string),
        node_disk_pressure: false,
    }
}

/// A synthetic target header: the name the platform tracker is built for.
fn platform_header() -> TargetHeader {
    TargetHeader {
        name: SYN_TARGET.to_string(),
        cluster_name: Some("syn-cluster".to_string()),
        tier: Some("tier-1".to_string()),
        provider: None,
    }
}

/// A report with nothing read yet: every section `NotChecked`, reached.
fn bare(upgrade_available: Option<&str>) -> StatusReport {
    StatusReport {
        target: platform_header(),
        reach: ClusterReach::Reached,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: platform_summary(upgrade_available),
    }
}

/// One condition exactly as the operator wrote it, polarity as Core's view
/// carried it, the raw mark supplied opaque or absent.
fn condition(
    type_: &str,
    status: &str,
    polarity: Option<ConditionPolarity>,
    last_transition: Option<&str>,
) -> ConditionView {
    ConditionView {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: "FixtureReason".to_string(),
        message: "the operator's own raw words".to_string(),
        polarity,
        not_current: false,
        last_transition: last_transition.map(str::to_string),
    }
}

/// A stack view with the given conditions and an unpinned 1.4.2 install.
fn view(conditions: Vec<ConditionView>) -> PlatformStackView {
    PlatformStackView {
        versions: Versions {
            current: Some("1.4.2".to_string()),
            target: Some("1.4.2".to_string()),
            available: Some("1.4.2".to_string()),
            last_upstream_check: None,
        },
        conditions,
        backups: BackupFacts {
            enabled: false,
            operator_reports: true,
            last_prune: None,
        },
    }
}

/// The healthy pair the baselines reuse: `Ready` and `Synced` `True`, marked.
fn healthy_view() -> PlatformStackView {
    view(vec![
        condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
        condition(
            "Synced",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
    ])
}

/// The report with its platform section read: a known stack.
fn with_platform(report: StatusReport, stack: PlatformStackView) -> StatusReport {
    let mut report = report;
    report.platform = Section::Read { value: Some(stack) };
    report
}

/// A healthy 1.4.2 read with no upgrade: the standard first reading.
fn healthy_report() -> StatusReport {
    with_platform(bare(None), healthy_view())
}

/// A known ABSENT stack: the cluster answered and holds no platform.
fn absent_report() -> StatusReport {
    let mut report = bare(None);
    report.platform = Section::Read { value: None };
    report
}

/// The tracker's observation seam: the report projected at a fixed
/// `checked_at`, observed with the caller's `found_at`.
fn platform_observe(
    tracker: &mut PlatformTracker,
    report: &StatusReport,
    found_at: u64,
) -> platform::Batch {
    tracker
        .observe(&project_reading(report, 1_000), found_at)
        .expect("the reading belongs to this tracker's target")
}

/// The condition facts of a batch, in batch order.
fn condition_facts(batch: &platform::Batch) -> Vec<&platform::ConditionFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Condition(condition) => Some(condition),
            PlatformFact::Update(_) => None,
        })
        .collect()
}

/// The update facts of a batch, in batch order.
fn update_facts(batch: &platform::Batch) -> Vec<&platform::UpdateFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Update(update) => Some(update),
            PlatformFact::Condition(_) => None,
        })
        .collect()
}

/// The platform clone is a deep draft: the healthy baseline baselines
/// silently, clone, then a new actual reading — an attention condition (Core's
/// own Negative polarity) with its raw LTT, plus Core's provided candidate —
/// must emit in BOTH trackers independently; the clone's known-absence read
/// commits only its own state; the original's repeat stays silent; and the
/// original later clears and re-raises the same occurrence, which must still
/// emit a fresh fact from its own retained state.
#[test]
fn platform_tracker_clone_is_a_deep_independent_draft() {
    let mut original = PlatformTracker::new(SYN_TARGET);
    let healthy = healthy_report();
    assert!(platform_observe(&mut original, &healthy, 1_000)
        .facts
        .is_empty());

    // An unchanged clone formats exactly as its source before any divergence.
    let mut clone = original.clone();
    assert!(platform_observe(&mut original, &healthy, 1_001)
        .facts
        .is_empty());
    assert!(platform_observe(&mut clone, &healthy, 1_001)
        .facts
        .is_empty());
    assert_eq!(format!("{original:?}"), format!("{clone:?}"));

    // The bad reading: `Synced` goes bad under Core's Negative polarity, and
    // Core's summary provides an update candidate.
    let bad = with_platform(
        bare(Some(UPGRADE)),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "Synced",
                "True",
                Some(ConditionPolarity::Negative),
                Some(LTT),
            ),
        ]),
    );
    for (name, tracker) in [("original", &mut original), ("clone", &mut clone)] {
        let batch = platform_observe(tracker, &bad, 2_000);
        let conditions = condition_facts(&batch);
        assert_eq!(conditions.len(), 1, "{name}: {batch:?}");
        assert_eq!(conditions[0].target, SYN_TARGET);
        assert_eq!(conditions[0].condition_type, "Synced");
        assert_eq!(conditions[0].last_transition, LTT);
        assert_eq!(conditions[0].status, "True");
        assert_eq!(conditions[0].polarity, Some(ConditionPolarity::Negative));
        assert_eq!(conditions[0].kind, InboxKind::Platform);
        assert_eq!(conditions[0].found_at, 2_000);
        let updates = update_facts(&batch);
        assert_eq!(updates.len(), 1, "{name}: {batch:?}");
        assert_eq!(updates[0].candidate, UPGRADE);
        assert_eq!(updates[0].kind, InboxKind::Update);
        assert_eq!(updates[0].found_at, 2_000);
    }

    // The clone reads a known ABSENT stack: only its own state commits the
    // known-empty conditions and the known `None` candidate.
    assert!(platform_observe(&mut clone, &absent_report(), 3_000)
        .facts
        .is_empty());

    // The original's repeat of the same bad reading stays silent — no
    // duplicate occurrence, no re-derived candidate.
    assert!(platform_observe(&mut original, &bad, 3_001)
        .facts
        .is_empty());

    // The original later clears and re-raises the very same occurrence: its
    // own retained state still emits a fresh fact (the clone's known absence
    // never touched it).
    assert!(platform_observe(&mut original, &healthy, 3_002)
        .facts
        .is_empty());
    let raised = platform_observe(&mut original, &bad, 3_003);
    let conditions = condition_facts(&raised);
    assert_eq!(conditions.len(), 1, "{raised:?}");
    assert_eq!(conditions[0].last_transition, LTT);
    assert_eq!(conditions[0].found_at, 3_003);
}

// ── Backup completion (the WI-721 machine) ──────────────────────────────────

/// The first raw last-success stamp: the valid baseline.
const STAMP_1: &str = "2026-10-16T10:00:00Z";
/// A strictly later instant.
const STAMP_2: &str = "2026-10-16T11:00:00Z";
/// A still later instant, above every earlier one.
const STAMP_3: &str = "2026-10-16T12:00:00Z";

/// An enabled backup whose verdict is [`BackupHealth::Working`] with the
/// given raw stamp.
fn working(stamp: &str) -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::Working {
            last_success: Some(stamp.to_string()),
        }),
        retention: None,
    }
}

/// The fixture read with its `backups` section overwritten.
fn completion_report(stamp: Option<&str>) -> StatusReport {
    let mut report = fixture_report();
    report.backups = stamp.map(working);
    report
}

/// One observation for the tracker's own target; the cursor ignores
/// `checked_at`, so the projection stamp is a fixed declared value.
fn completion_observe(
    tracker: &mut BackupCompletionTracker,
    report: &StatusReport,
    found_at: u64,
) -> backup_completion::CompletionBatch {
    tracker
        .observe(&project_reading(report, 1_000), found_at)
        .expect("the reading answers for the tracker's own target")
}

/// The completion clone is a deep draft: the first valid stamp baselines
/// silently, clone, then STAMP_2 must complete in BOTH trackers
/// independently; the clone advances to STAMP_3, and the original's cursor is
/// still its own — the same STAMP_3 must STILL emit there, then a repeat of
/// it never duplicates.
#[test]
fn backup_completion_tracker_clone_is_a_deep_independent_draft() {
    let mut original = BackupCompletionTracker::new(TARGET);
    let first = completion_report(Some(STAMP_1));
    assert!(completion_observe(&mut original, &first, 7)
        .completions
        .is_empty());

    // An unchanged clone formats exactly as its source before any divergence.
    let mut clone = original.clone();
    assert!(completion_observe(&mut original, &first, 8)
        .completions
        .is_empty());
    assert!(completion_observe(&mut clone, &first, 8)
        .completions
        .is_empty());
    assert_eq!(format!("{original:?}"), format!("{clone:?}"));

    // The same NEW stamp must complete in BOTH drafts independently.
    let second = completion_report(Some(STAMP_2));
    for (name, tracker) in [("original", &mut original), ("clone", &mut clone)] {
        let batch = completion_observe(tracker, &second, 42);
        assert_eq!(batch.completions.len(), 1, "{name}: {batch:?}");
        let fact = &batch.completions[0];
        assert_eq!(fact.target, TARGET);
        assert_eq!(fact.last_success, STAMP_2, "the raw mark, verbatim");
        assert_eq!(fact.found_at, 42);
        assert_eq!(fact.kind, InboxKind::Backup);
    }

    // The clone advances to a third stamp.
    let third = completion_report(Some(STAMP_3));
    let advanced = completion_observe(&mut clone, &third, 43);
    assert_eq!(advanced.completions[0].last_success, STAMP_3);

    // The original's cursor is still its own STAMP_2 state: the same third
    // stamp must STILL emit there — then a repeat of it never duplicates.
    let late = completion_observe(&mut original, &third, 44);
    assert_eq!(
        late.completions.len(),
        1,
        "the original must emit its own advance: {late:?}"
    );
    assert_eq!(late.completions[0].last_success, STAMP_3);
    assert_eq!(late.completions[0].found_at, 44);
    assert!(completion_observe(&mut original, &third, 45)
        .completions
        .is_empty());
}
