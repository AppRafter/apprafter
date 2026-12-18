// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-787: the typed per-store Inbox dedupe identity's own tests, over
//! ACTUAL producers only. The accepted [`items_pipeline`] (the WI-783
//! item projection's own test file) is mounted whole as a PUBLIC child
//! module — the G524 lesson — and this file's root re-exports ONLY the
//! mounted modules the production leaf's `super::` sibling imports
//! resolve against (`identity.rs` is mounted as a child of this file, so
//! its `super::` paths land here). No mounted source is copied, edited
//! or suppressed; the pipeline's own seventy-eight tests ride along and
//! stay distinguishable because every test this file adds is named
//! `identity_*`.
//!
//! Every business fact here comes out of the actual [`TargetEngine`],
//! [`ApprovalTracker`] or [`BackupHealthTracker`] over a declared Core
//! fixture read — never a hand-built record — and every identity part is
//! asserted against the exact source fields those producers returned.
//! Clones of an engine or tracker appear only as BRANCH CONTROLS (a
//! clone is a full independent draft the caller branches and discards):
//! they are never a file restart and never a new genuine producer trace.
//! Nothing here claims a store, an id mint, a dedupe loop, a cap,
//! retention, OS work or a persistent hash: keys serve in-memory sets
//! only, and their hash stability across Rust versions is deliberately
//! unclaimed.

#[path = "notifier_items.rs"]
pub mod items_pipeline;

#[path = "../../src-tauri/src/notifier/identity.rs"]
pub mod identity;

// Root re-exports for the production leaf's sibling imports only: the
// mounted modules `identity.rs` names through `super::`.
pub use items_pipeline::{applications, engine, platform};

use std::collections::{BTreeMap, HashSet};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{
    AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{GapReason, InboxKind};

use items_pipeline::applications::{OccurrenceSource, RecoveryReason};
use items_pipeline::approvals::ApprovalTracker;
use items_pipeline::backup_health::BackupHealthTracker;
use items_pipeline::engine::{EventDraft, ObservationMode, TargetEngine};
use items_pipeline::gaps::CapturedCause;
use items_pipeline::inputs::project_reading;

use identity::{EventIdentity, OccurrenceChannel, Subject};

/// The pipeline's own declared target: [`fixture_status`] answers for it,
/// so every engine and tracker here agrees with its readings.
const PROD: &str = "fixture-prod";
/// The renamed second target: the rename happens in the INPUT's header,
/// before any tracker runs, never on a returned fact.
const STAGE: &str = "fixture-stage";
/// The standard effective own cadence: 60 s, the strict 3× gap threshold.
const CADENCE: u64 = 60_000;

// The accepted pipeline's declared identity source values, cited from its
// reads (A_MARK, MARK_A, STAMP_2, BAD_LTT, PRESSURE_LTT, UPGRADE).
const PLAN_NS: &str = "shop";
const PLAN_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
const MARK_A: &str = "2026-10-16T10:00:00Z";
const STAMP_2: &str = "2026-10-16T09:00:00Z";
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
const UPGRADE: &str = "1.5.0";
/// The pipeline's declared gap close: the long-silence check (R9), four
/// cadences after the baseline check (R0).
const GAP_CLOSE: u64 = 1_000 + 4 * CADENCE;

// ── Declared input builders (no recompute, no fabricated records) ───────

/// A clean synthetic refusal payload, declared test data.
fn plain_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed (forbidden): the app list".into(),
        help: None,
        causes: vec![],
        fields: BTreeMap::new(),
    }
}

/// One condition exactly as the operator wrote it, words as given.
fn condition(
    type_: &str,
    status: &str,
    polarity: Option<ConditionPolarity>,
    last_transition: Option<&str>,
    reason: &str,
    message: &str,
) -> ConditionView {
    ConditionView {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: reason.to_string(),
        message: message.to_string(),
        polarity,
        not_current: false,
        last_transition: last_transition.map(str::to_string),
    }
}

/// A stack view with the given conditions and an unpinned 1.4.2 install.
fn stack(conditions: Vec<ConditionView>) -> PlatformStackView {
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

/// The quiet stack: `Ready`/`Synced`/`UpgradeAvailable` all positive.
fn healthy_platform() -> PlatformStackView {
    stack(vec![
        condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
        condition(
            "Synced",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
        condition(
            "UpgradeAvailable",
            "False",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
    ])
}

/// Only `Synced` fires, under Core's own `Negative` polarity, with the
/// given raw mark, reason and message.
fn synced_stack(mark: &str, reason: &str, message: &str) -> PlatformStackView {
    stack(vec![
        condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
        condition(
            "Synced",
            "True",
            Some(ConditionPolarity::Negative),
            Some(mark),
            reason,
            message,
        ),
        condition(
            "UpgradeAvailable",
            "False",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
    ])
}

/// Only `NodeDiskPressure` fires, unclassified, with the given mark.
fn pressure_stack(mark: &str, message: &str) -> PlatformStackView {
    stack(vec![
        condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
        condition(
            "NodeDiskPressure",
            "True",
            None,
            Some(mark),
            "FixtureReason",
            message,
        ),
        condition(
            "UpgradeAvailable",
            "False",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
            "FixtureReason",
            "quiet",
        ),
    ])
}

/// An enabled working backup with the given raw last-success stamp.
fn working(stamp: &str) -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::Working {
            last_success: Some(stamp.to_string()),
        }),
        retention: None,
    }
}

/// The known disabled view: the enabled flag is authoritative.
fn disabled_backups() -> BackupsView {
    BackupsView {
        enabled: false,
        health: None,
        retention: None,
    }
}

/// An enabled failing backup with the raw reason, mark and check verdict.
fn failing(reason: &str, mark: &str, check_verdict: bool) -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::Failing {
            reason: reason.to_string(),
            since: Some(mark.to_string()),
            check_verdict,
        }),
        retention: None,
    }
}

/// The scenario base: the fixture read with a healthy platform, backups
/// enabled and working at a stable baseline stamp, plans and apps
/// known-empty, reach reached.
fn base_report() -> StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    with_platform(&mut report, healthy_platform());
    with_backups(&mut report, working("2026-05-01T00:00:00Z"));
    report
}

fn with_platform(report: &mut StatusReport, view: PlatformStackView) {
    report.platform = Section::Read { value: Some(view) };
}

fn with_upgrade(report: &mut StatusReport, candidate: &str) {
    report.summary.upgrade_available = Some(candidate.to_string());
}

fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
}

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

fn with_backups(report: &mut StatusReport, view: BackupsView) {
    report.backups = Some(view);
}

fn with_reach(report: &mut StatusReport, reach: ClusterReach) {
    report.reach = reach;
}

/// One actual plan with a complete identity and the given classification.
fn plan(namespace: &str, name: &str, created: &str, classification: Option<&str>) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: classification.map(str::to_string),
        created: Some(created.to_string()),
    }
}

/// One actual held problem row with the given raw `lastTransitionTime`.
fn held_row(namespace: &str, name: &str, since: &str, message: &str) -> ProblemApp {
    ProblemApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        registration: None,
        held: Some(HeldReconcile {
            reason: "ProgressDeadlineExceeded".to_string(),
            message: message.to_string(),
            since: Some(since.to_string()),
        }),
        newest: None,
        ledger_count: 0,
    }
}

/// One actual ledger problem with the given raw `firstSeen` mark.
fn ledger_problem(first: &str, message: &str) -> LedgerProblem {
    LedgerProblem {
        reason: "ImagePullBackOff".to_string(),
        message: message.to_string(),
        first_seen: Some(first.to_string()),
        last_seen: first.to_string(),
        count: 1,
    }
}

/// One actual ledger-only problem row: never held, the ledger fired it.
fn ledger_row(namespace: &str, name: &str, first: &str, message: &str) -> ProblemApp {
    ProblemApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        registration: None,
        held: None,
        newest: Some(ledger_problem(first, message)),
        ledger_count: 1,
    }
}

/// The base with one held row (the held channel's declared input).
fn held_report(namespace: &str, name: &str, since: &str, message: &str) -> StatusReport {
    let mut report = base_report();
    with_problems(&mut report, vec![held_row(namespace, name, since, message)]);
    report
}

/// The base with one ledger-only row (the ledger channel's input).
fn ledger_report(namespace: &str, name: &str, first: &str, message: &str) -> StatusReport {
    let mut report = base_report();
    with_problems(
        &mut report,
        vec![ledger_row(namespace, name, first, message)],
    );
    report
}

/// The held row still listed, its hold cleared, the ledger still present.
fn hold_cleared_report(first: &str) -> StatusReport {
    let mut report = base_report();
    with_problems(
        &mut report,
        vec![ProblemApp {
            namespace: Some(PLAN_NS.to_string()),
            name: Some(PLAN_NAME.to_string()),
            registration: None,
            held: None,
            newest: Some(ledger_problem(first, "ledger words")),
            ledger_count: 1,
        }],
    );
    report
}

/// The base with a known-empty apps rollup.
fn no_problems_report() -> StatusReport {
    let mut report = base_report();
    with_problems(&mut report, Vec::new());
    report
}

/// The base with the reach answer overridden to a declared bad class.
fn bad_reach_report(reach: ClusterReach) -> StatusReport {
    let mut report = base_report();
    with_reach(&mut report, reach);
    report
}

/// The base with Core's upgrade candidate set.
fn upgrade_report(candidate: &str) -> StatusReport {
    let mut report = base_report();
    with_upgrade(&mut report, candidate);
    report
}

/// The base with only the plans section set.
fn plan_report(
    namespace: &str,
    name: &str,
    created: &str,
    classification: Option<&str>,
) -> StatusReport {
    let mut report = base_report();
    with_plans(
        &mut report,
        vec![plan(namespace, name, created, classification)],
    );
    report
}

/// The base with the platform stack overridden.
fn stack_report(view: PlatformStackView) -> StatusReport {
    let mut report = base_report();
    with_platform(&mut report, view);
    report
}

/// The base with the backups view overridden.
fn backups_report(view: BackupsView) -> StatusReport {
    let mut report = base_report();
    with_backups(&mut report, view);
    report
}

// ── The actual producer seams ───────────────────────────────────────────

/// A fresh actual engine for [`PROD`] at the standard cadence.
fn new_engine() -> TargetEngine {
    TargetEngine::new(PROD, CADENCE).expect("a positive cadence")
}

/// One actual engine transaction over `report`: an actual check at the
/// standard cadence, the batch's drafts owned and returned.
fn run(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Vec<EventDraft> {
    let reading = project_reading(report, checked_at);
    engine
        .observe(
            &reading,
            found_at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
        .drafts
}

/// The pipeline's one draft of the given kind, cloned whole — never edited.
fn draft_of(drafts: &[EventDraft], kind: InboxKind) -> EventDraft {
    let matches: Vec<&EventDraft> = drafts.iter().filter(|d| d.kind() == kind).collect();
    assert_eq!(matches.len(), 1, "exactly one actual draft of the kind");
    matches[0].clone()
}

/// The actual [`ApprovalTracker`]'s facts for one declared plan input,
/// observed at this file's declared check instant. The first comparable
/// read introduces the plan; the initial marker rides the fact, never
/// the identity.
fn approvals_for(
    target: &str,
    report: &StatusReport,
    found_at: u64,
) -> Vec<items_pipeline::approvals::ApprovalFound> {
    let mut tracker = ApprovalTracker::new(target);
    tracker
        .observe(&project_reading(report, 1_000), found_at)
        .expect("the reading answers for the tracker's own target")
        .found
}

// ── The identity's own tests ────────────────────────────────────────────

/// All thirteen pipeline drafts: each identity holds the exact target,
/// the frozen kind and the exact structured subject the actual producer
/// emitted — raw occurrence marks byte-for-byte, the persisted occurrence
/// counters as the components held them, and the gap's exact bounds and
/// captured reason. Every entry here is the pipeline's own declared
/// input value, cited from its reads (R1's five, R2's two, R4, R5's
/// three, R6's warn, R9's gap).
#[test]
fn identity_all_thirteen_exact_parts() {
    let drafts = items_pipeline::pipeline();
    assert_eq!(
        drafts.len(),
        13,
        "the accepted pipeline's one draft per kind"
    );
    let ids: Vec<EventIdentity> = drafts.iter().map(EventIdentity::of).collect();
    for id in &ids {
        assert_eq!(id.target(), PROD, "the fact's own target, verbatim");
    }
    let expected: [(InboxKind, Subject); 13] = [
        (
            InboxKind::Approval,
            Subject::Approval {
                namespace: PLAN_NS.to_string(),
                name: PLAN_NAME.to_string(),
                created: A_MARK.to_string(),
            },
        ),
        (
            InboxKind::Degraded,
            Subject::AppOccurrence {
                namespace: PLAN_NS.to_string(),
                name: PLAN_NAME.to_string(),
                channel: OccurrenceChannel::Held,
                occurrence: MARK_A.to_string(),
            },
        ),
        (
            InboxKind::Recovered,
            Subject::AppOccurrence {
                namespace: PLAN_NS.to_string(),
                name: PLAN_NAME.to_string(),
                channel: OccurrenceChannel::Held,
                occurrence: MARK_A.to_string(),
            },
        ),
        (
            InboxKind::Pressure,
            Subject::Condition {
                condition_type: "NodeDiskPressure".to_string(),
                last_transition: PRESSURE_LTT.to_string(),
            },
        ),
        (
            InboxKind::Platform,
            Subject::Condition {
                condition_type: "Synced".to_string(),
                last_transition: BAD_LTT.to_string(),
            },
        ),
        (
            InboxKind::Update,
            Subject::Update {
                candidate: UPGRADE.to_string(),
            },
        ),
        (
            InboxKind::BackupFailed,
            Subject::OccurrenceCounter { occurrences: 1 },
        ),
        (
            InboxKind::IntegrityFailed,
            Subject::Integrity {
                last_transition: MARK_A.to_string(),
            },
        ),
        (
            InboxKind::Offline,
            Subject::OccurrenceCounter { occurrences: 1 },
        ),
        (
            InboxKind::BackOnline,
            Subject::OccurrenceCounter { occurrences: 2 },
        ),
        (
            InboxKind::Backup,
            Subject::Completion {
                last_success: STAMP_2.to_string(),
            },
        ),
        (
            InboxKind::Warn,
            Subject::OccurrenceCounter { occurrences: 2 },
        ),
        (
            InboxKind::Gap,
            Subject::Gap {
                from: 361_000,
                to: 542_000,
                reason: GapReason::Locked,
            },
        ),
    ];
    for (kind, subject) in &expected {
        let id = ids
            .iter()
            .find(|id| id.kind() == *kind)
            .unwrap_or_else(|| panic!("the pipeline emitted {kind:?}"));
        assert_eq!(id.subject(), subject, "exact subject parts for {kind:?}");
        assert_eq!(id.kind(), *kind, "the draft's own frozen kind");
    }
}

/// The keys are `Eq` + `Hash` values usable as in-memory set members:
/// the thirteen actual identities form thirteen distinct members. No
/// persistence, no hash-digest id, no stability claim.
#[test]
fn identity_keys_serve_hash_sets() {
    let ids: HashSet<EventIdentity> = items_pipeline::pipeline()
        .iter()
        .map(EventIdentity::of)
        .collect();
    assert_eq!(ids.len(), 13, "one distinct key per actual emitted kind");
}

/// Deriving never disturbs its sources: every draft's Debug spelling is
/// unchanged after its identity is taken, and a scripted source report
/// stays Eq-exact after the actual engine observed it.
#[test]
fn identity_deriving_leaves_sources_untouched() {
    let drafts = items_pipeline::pipeline();
    let before: Vec<String> = drafts.iter().map(|d| format!("{d:?}")).collect();
    let ids: Vec<EventIdentity> = drafts.iter().map(EventIdentity::of).collect();
    assert_eq!(ids.len(), 13);
    let after: Vec<String> = drafts.iter().map(|d| format!("{d:?}")).collect();
    assert_eq!(before, after, "the facts' Debug is untouched by deriving");

    let mut engine = new_engine();
    let report = base_report();
    let report_before = report.clone();
    let baseline = run(&mut engine, &report, 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    assert_eq!(report, report_before, "the source report stays Eq-exact");
}

/// The key's Debug carries none of the actual producers' free word
/// surfaces: the held message, the failing backup's reason, the
/// conditions' reasons and messages, the plan's classification and the
/// seeded refusal's words are all absent. Marks, names, types, versions
/// and counters are intentional key parts and may appear.
#[test]
fn identity_debug_carries_no_free_payload() {
    let seeds = [
        "rollout stuck",
        "RunnerOOMKilled",
        "FixtureReason",
        "raw words",
        "destructive",
        "forbidden",
    ];
    for draft in &items_pipeline::pipeline() {
        let debug = format!("{:?}", EventIdentity::of(draft));
        for seed in seeds {
            assert!(
                !debug.contains(seed),
                "free payload {seed:?} leaked into the key's Debug"
            );
        }
    }
}

/// Families that share a subject shape stay distinct through the draft's
/// own frozen kind: degraded and recovered CR occurrences, and the
/// offline and backup-failed counter occurrences (both at counter 1 in
/// the pipeline).
#[test]
fn identity_kind_separates_shared_subjects() {
    let drafts = items_pipeline::pipeline();
    let degraded = EventIdentity::of(&draft_of(&drafts, InboxKind::Degraded));
    let recovered = EventIdentity::of(&draft_of(&drafts, InboxKind::Recovered));
    assert_eq!(
        degraded.subject(),
        recovered.subject(),
        "the same CR occurrence subject (namespace, name, channel, mark)"
    );
    assert_ne!(degraded, recovered, "the kinds separate the families");

    let offline = EventIdentity::of(&draft_of(&drafts, InboxKind::Offline));
    let backup_failed = EventIdentity::of(&draft_of(&drafts, InboxKind::BackupFailed));
    assert_eq!(
        offline.subject(),
        backup_failed.subject(),
        "the same counter subject (1)"
    );
    assert_ne!(offline, backup_failed, "the kinds separate the families");
}

/// Raw marks are keys verbatim: the same instant in another raw spelling
/// is a different key, an untrimmed spelling is a different key, and the
/// subject carries the created mark byte-for-byte. Two actual approval
/// trackers over the declared plan inputs.
#[test]
fn identity_marks_stay_raw_verbatim() {
    const Z: &str = "2026-04-04T04:04:04Z";
    const OFFSET: &str = "2026-04-04T06:04:04+02:00";
    const SPACED: &str = " 2026-04-04T04:04:04Z";

    let z = approvals_for(PROD, &plan_report(PLAN_NS, PLAN_NAME, Z, None), 1_000);
    assert_eq!(z.len(), 1, "the first comparable read introduces the plan");
    let z_id = EventIdentity::of(&EventDraft::Approval(z[0].clone()));

    let offset = approvals_for(PROD, &plan_report(PLAN_NS, PLAN_NAME, OFFSET, None), 1_000);
    let offset_id = EventIdentity::of(&EventDraft::Approval(offset[0].clone()));
    assert_ne!(z_id, offset_id, "no offset normalization: spelling is key");

    let spaced = approvals_for(PROD, &plan_report(PLAN_NS, PLAN_NAME, SPACED, None), 1_000);
    let spaced_id = EventIdentity::of(&EventDraft::Approval(spaced[0].clone()));
    assert_ne!(z_id, spaced_id, "no trim normalization: spacing is key");

    let Subject::Approval {
        namespace,
        name,
        created,
    } = z_id.subject()
    else {
        panic!("an approval identity carries the approval subject");
    };
    assert_eq!(
        (namespace.as_str(), name.as_str(), created.as_str()),
        (PLAN_NS, PLAN_NAME, Z),
        "the raw mark, name and namespace byte-for-byte",
    );
}

/// Equal raw occurrence marks from the two PRIOR channels are distinct
/// keys: two actual engines, one fed the held row, one the ledger-only
/// row, both firing the degradation with the very same raw mark.
#[test]
fn identity_held_and_ledger_same_mark_differ() {
    const SAME: &str = "2026-05-05T05:05:05Z";

    let mut held_engine = new_engine();
    let baseline = run(&mut held_engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let held = run(
        &mut held_engine,
        &held_report(PLAN_NS, PLAN_NAME, SAME, "held words"),
        2_000,
        2_000,
    );
    let held_fact = draft_of(&held, InboxKind::Degraded);
    let EventDraft::Degraded(held_detail) = &held_fact else {
        panic!("the held row fires the degradation");
    };
    assert_eq!(
        (held_detail.source, held_detail.occurrence.as_str()),
        (OccurrenceSource::Held, SAME),
        "the actual producer really fired the held channel with the raw mark",
    );
    let held_id = EventIdentity::of(&held_fact);

    let mut ledger_engine = new_engine();
    let baseline = run(&mut ledger_engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let ledger = run(
        &mut ledger_engine,
        &ledger_report(PLAN_NS, PLAN_NAME, SAME, "ledger words"),
        2_000,
        2_000,
    );
    let ledger_fact = draft_of(&ledger, InboxKind::Degraded);
    let EventDraft::Degraded(ledger_detail) = &ledger_fact else {
        panic!("the ledger row fires the degradation");
    };
    assert_eq!(
        (ledger_detail.source, ledger_detail.occurrence.as_str()),
        (OccurrenceSource::Ledger, SAME),
        "the actual producer really fired the ledger channel with the same mark",
    );
    let ledger_id = EventIdentity::of(&ledger_fact);

    assert_ne!(
        held_id.subject(),
        ledger_id.subject(),
        "the channel tag keeps the mark's origin",
    );
    assert_ne!(
        held_id, ledger_id,
        "equal raw marks from different channels are distinct keys",
    );
}

/// Recovered identities carry the retired mark's PRIOR channel: the held
/// clearance and the gone ledger row retire the very same raw mark
/// through two actual engines, and stay distinct keys.
#[test]
fn identity_recovered_prior_channel_distinction() {
    const SAME: &str = "2026-05-05T05:05:05Z";

    // Held channel: the held row baselines, then the hold clears while
    // the row stays listed.
    let mut held_engine = new_engine();
    let baseline = run(
        &mut held_engine,
        &held_report(PLAN_NS, PLAN_NAME, SAME, "held words"),
        1_000,
        1_000,
    );
    assert!(baseline.is_empty(), "the first comparable read baselines");
    let cleared = run(&mut held_engine, &hold_cleared_report(SAME), 2_000, 2_000);
    let held_fact = draft_of(&cleared, InboxKind::Recovered);
    let EventDraft::Recovered(held_detail) = &held_fact else {
        panic!("the cleared hold recovers");
    };
    assert_eq!(
        (held_detail.source, held_detail.occurrence.as_str()),
        (OccurrenceSource::Held, SAME),
        "the recovery names the held channel and the retired mark",
    );
    assert!(
        matches!(held_detail.reason, RecoveryReason::HeldCleared),
        "the hold cleared while the row stayed listed",
    );
    let held_id = EventIdentity::of(&held_fact);

    // Ledger channel: the ledger row baselines, then the row is gone.
    let mut ledger_engine = new_engine();
    let baseline = run(
        &mut ledger_engine,
        &ledger_report(PLAN_NS, PLAN_NAME, SAME, "ledger words"),
        1_000,
        1_000,
    );
    assert!(baseline.is_empty(), "the first comparable read baselines");
    let gone = run(&mut ledger_engine, &no_problems_report(), 2_000, 2_000);
    let ledger_fact = draft_of(&gone, InboxKind::Recovered);
    let EventDraft::Recovered(ledger_detail) = &ledger_fact else {
        panic!("the gone row recovers");
    };
    assert_eq!(
        (ledger_detail.source, ledger_detail.occurrence.as_str()),
        (OccurrenceSource::Ledger, SAME),
        "the recovery names the ledger channel and the same retired mark",
    );
    let ledger_id = EventIdentity::of(&ledger_fact);

    assert_ne!(
        held_id.subject(),
        ledger_id.subject(),
        "the prior channel keeps the retired mark's origin",
    );
    assert_ne!(held_id, ledger_id);
}

/// Declared Core input pairs a naive concatenation would collide on stay
/// distinct: `ops:web` + `api` versus `ops` + `web:api`, as actual
/// approvals and as actual degradations with the same raw mark.
#[test]
fn identity_declared_input_pairs_cannot_collide() {
    const CREATED: &str = "2026-03-03T03:03:03Z";
    const MARK: &str = "2026-03-04T04:04:04Z";

    let a = approvals_for(PROD, &plan_report("ops:web", "api", CREATED, None), 1_000);
    let b = approvals_for(PROD, &plan_report("ops", "web:api", CREATED, None), 1_000);
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_ne!(
        EventIdentity::of(&EventDraft::Approval(a[0].clone())),
        EventIdentity::of(&EventDraft::Approval(b[0].clone())),
        "structured identity fields cannot collide the way `ns|name` would",
    );

    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let a_degraded = run(
        &mut first,
        &held_report("ops:web", "api", MARK, "words"),
        2_000,
        2_000,
    );
    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let b_degraded = run(
        &mut second,
        &held_report("ops", "web:api", MARK, "words"),
        2_000,
        2_000,
    );
    assert_ne!(
        EventIdentity::of(&draft_of(&a_degraded, InboxKind::Degraded)),
        EventIdentity::of(&draft_of(&b_degraded, InboxKind::Degraded)),
        "the same concatenation pair cannot collide as CR occurrences either",
    );
}

/// Word-only changes keep the key: two actual engines over held rows
/// differing ONLY in the current cause's message produce the same
/// degradation identity (reason, message, registration, naming and
/// found_at are context, never identity).
#[test]
fn identity_degraded_words_do_not_change_the_key() {
    const MARK: &str = "2026-06-06T06:06:06Z";
    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let one = run(
        &mut first,
        &held_report(PLAN_NS, PLAN_NAME, MARK, "stuck rolling"),
        2_000,
        2_000,
    );
    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let two = run(
        &mut second,
        &held_report(PLAN_NS, PLAN_NAME, MARK, "still stuck, other words"),
        3_000,
        9_000,
    );
    assert_eq!(
        EventIdentity::of(&draft_of(&one, InboxKind::Degraded)),
        EventIdentity::of(&draft_of(&two, InboxKind::Degraded)),
        "only the cause's words changed; the key did not",
    );
}

/// Word-only changes keep the key for conditions too: two actual engines
/// over `Synced` failures differing ONLY in the raw reason and message
/// (same type, same raw mark, same found spelling) produce the same
/// identity.
#[test]
fn identity_condition_words_do_not_change_the_key() {
    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let one = run(
        &mut first,
        &stack_report(synced_stack(BAD_LTT, "FixtureReason", "raw words")),
        2_000,
        2_000,
    );
    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let two = run(
        &mut second,
        &stack_report(synced_stack(BAD_LTT, "OtherReason", "other words")),
        3_000,
        8_000,
    );
    assert_eq!(
        EventIdentity::of(&draft_of(&one, InboxKind::Platform)),
        EventIdentity::of(&draft_of(&two, InboxKind::Platform)),
        "only the condition's words changed; the key did not",
    );
}

/// Approval context never enters the key: the classification dropped and
/// the initial marker dropped. The classified fact comes from the actual
/// tracker's first comparable read (initial); the unclassified one from a
/// second actual tracker; the non-initial one from an actual engine whose
/// first comparable read was empty.
#[test]
fn identity_approval_context_does_not_change_the_key() {
    let classified = approvals_for(
        PROD,
        &plan_report(PLAN_NS, PLAN_NAME, A_MARK, Some("destructive")),
        1_000,
    );
    let unclassified = approvals_for(PROD, &plan_report(PLAN_NS, PLAN_NAME, A_MARK, None), 2_000);
    assert_eq!(classified.len(), 1);
    assert_eq!(unclassified.len(), 1);
    assert_eq!(
        EventIdentity::of(&EventDraft::Approval(classified[0].clone())),
        EventIdentity::of(&EventDraft::Approval(unclassified[0].clone())),
        "the classification is context, not identity",
    );

    let mut engine = new_engine();
    let baseline = run(&mut engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    let later = run(
        &mut engine,
        &plan_report(PLAN_NS, PLAN_NAME, A_MARK, Some("destructive")),
        2_000,
        3_000,
    );
    let non_initial = draft_of(&later, InboxKind::Approval);
    assert_eq!(
        EventIdentity::of(&non_initial),
        EventIdentity::of(&EventDraft::Approval(classified[0].clone())),
        "the initial marker is context, not identity",
    );
}

/// The verbatim strings are the keys: two actual engines fed different
/// candidates get different update keys, and two actual engines fed
/// differently spelled last-success stamps get different completion keys
/// (the millisecond spelling of the same instant included).
#[test]
fn identity_update_and_completion_verbatim_keys() {
    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let one = run(&mut first, &upgrade_report("1.5.0"), 2_000, 2_000);

    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let two = run(&mut second, &upgrade_report("1.5.1"), 2_000, 2_000);
    assert_eq!(
        EventIdentity::of(&draft_of(&one, InboxKind::Update)).subject(),
        &Subject::Update {
            candidate: "1.5.0".to_string(),
        },
        "the candidate verbatim",
    );
    assert_ne!(
        EventIdentity::of(&draft_of(&one, InboxKind::Update)),
        EventIdentity::of(&draft_of(&two, InboxKind::Update)),
        "a new candidate is a new key",
    );

    let mut third = new_engine();
    let baseline = run(
        &mut third,
        &backups_report(working("2026-06-01T00:00:00Z")),
        1_000,
        1_000,
    );
    assert!(baseline.is_empty());
    let stamp = run(&mut third, &backups_report(working(STAMP_2)), 2_000, 2_000);
    assert_eq!(
        EventIdentity::of(&draft_of(&stamp, InboxKind::Backup)).subject(),
        &Subject::Completion {
            last_success: STAMP_2.to_string(),
        },
        "the raw last-success stamp verbatim",
    );

    let mut fourth = new_engine();
    let baseline = run(
        &mut fourth,
        &backups_report(working("2026-06-01T00:00:00Z")),
        1_000,
        1_000,
    );
    assert!(baseline.is_empty());
    let millis = run(
        &mut fourth,
        &backups_report(working("2026-10-16T09:00:00.000Z")),
        2_000,
        2_000,
    );
    assert_ne!(
        EventIdentity::of(&draft_of(&stamp, InboxKind::Backup)),
        EventIdentity::of(&draft_of(&millis, InboxKind::Backup)),
        "no date normalization: the stamp's spelling is the key",
    );
}

/// The condition key is the type and the raw mark: two actual engines
/// over different condition types firing with the SAME raw mark stay
/// distinct, and the same type with a later raw mark is a new key
/// (a recurrence stays new).
#[test]
fn identity_condition_key_is_type_and_mark() {
    let mut synced_engine = new_engine();
    let baseline = run(&mut synced_engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let synced = run(
        &mut synced_engine,
        &stack_report(synced_stack(PRESSURE_LTT, "FixtureReason", "raw words")),
        2_000,
        2_000,
    );

    let mut pressure_engine = new_engine();
    let baseline = run(&mut pressure_engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let pressure = run(
        &mut pressure_engine,
        &stack_report(pressure_stack(PRESSURE_LTT, "raw words")),
        2_000,
        2_000,
    );
    assert_eq!(
        EventIdentity::of(&draft_of(&synced, InboxKind::Platform)).subject(),
        &Subject::Condition {
            condition_type: "Synced".to_string(),
            last_transition: PRESSURE_LTT.to_string(),
        },
    );
    assert_eq!(
        EventIdentity::of(&draft_of(&pressure, InboxKind::Pressure)).subject(),
        &Subject::Condition {
            condition_type: "NodeDiskPressure".to_string(),
            last_transition: PRESSURE_LTT.to_string(),
        },
        "the same raw mark, a different condition type",
    );
    assert_ne!(
        EventIdentity::of(&draft_of(&synced, InboxKind::Platform)),
        EventIdentity::of(&draft_of(&pressure, InboxKind::Pressure)),
        "the type is a key part",
    );

    let mut later_engine = new_engine();
    let baseline = run(&mut later_engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the baseline read is silent");
    let later = run(
        &mut later_engine,
        &stack_report(synced_stack(
            "2026-02-03T00:00:00Z",
            "FixtureReason",
            "raw words",
        )),
        2_000,
        2_000,
    );
    assert_ne!(
        EventIdentity::of(&draft_of(&synced, InboxKind::Platform)),
        EventIdentity::of(&draft_of(&later, InboxKind::Platform)),
        "a new raw mark on the same type is a recurrence, a new key",
    );
}

/// Two ACTUAL flaps of one engine get new counter keys: the offline and
/// back-online identities of the second episode differ from the first
/// (the persisted occurrence counter advanced to 3 and 4), and the two
/// warn flips of the actual backup-health tracker differ the same way.
/// No parity, counter or hysteresis is recomputed here.
#[test]
fn identity_two_actual_flaps_get_new_counter_keys() {
    let mut engine = new_engine();
    let baseline = run(&mut engine, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty(), "the reached baseline is silent");

    run(&mut engine, &bad_reach_report(unreachable()), 2_000, 2_000);
    let off1 = draft_of(
        &run(&mut engine, &bad_reach_report(unauthorized()), 3_000, 3_000),
        InboxKind::Offline,
    );
    let on1 = draft_of(
        &run(&mut engine, &base_report(), 4_000, 4_000),
        InboxKind::BackOnline,
    );
    run(&mut engine, &bad_reach_report(unreachable()), 5_000, 5_000);
    let off2 = draft_of(
        &run(&mut engine, &bad_reach_report(unauthorized()), 6_000, 6_000),
        InboxKind::Offline,
    );
    let on2 = draft_of(
        &run(&mut engine, &base_report(), 7_000, 7_000),
        InboxKind::BackOnline,
    );

    let EventDraft::Offline(f1) = &off1 else {
        panic!("the offline fact");
    };
    let EventDraft::Offline(f2) = &off2 else {
        panic!("the second offline fact");
    };
    let EventDraft::BackOnline(b1) = &on1 else {
        panic!("the back-online fact");
    };
    let EventDraft::BackOnline(b2) = &on2 else {
        panic!("the second back-online fact");
    };
    assert_eq!(
        (
            f1.occurrences,
            b1.occurrences,
            f2.occurrences,
            b2.occurrences
        ),
        (1, 2, 3, 4),
        "the components' own persisted counters as of each actual event",
    );
    assert_ne!(
        EventIdentity::of(&off1),
        EventIdentity::of(&off2),
        "the second actual flap is a new key",
    );
    assert_ne!(
        EventIdentity::of(&on1),
        EventIdentity::of(&on2),
        "the second actual return is a new key",
    );

    let mut health = BackupHealthTracker::new(PROD);
    let baseline_report = base_report();
    let reading = project_reading(&baseline_report, 1_000);
    health
        .observe(&reading, 1_000)
        .expect("the reading answers for the tracker's own target");
    let warn1 = health
        .observe(
            &project_reading(&backups_report(disabled_backups()), 2_000),
            2_000,
        )
        .expect("the reading answers for the tracker's own target")
        .warn
        .expect("the first disable flip warns");
    let failed1 = health
        .observe(
            &project_reading(
                &backups_report(failing("RunnerOOMKilled", MARK_A, true)),
                3_000,
            ),
            3_000,
        )
        .expect("the reading answers for the tracker's own target")
        .backup_failed
        .expect("the first failing view opens the episode");
    let warn2 = health
        .observe(
            &project_reading(&backups_report(disabled_backups()), 4_000),
            4_000,
        )
        .expect("the reading answers for the tracker's own target")
        .warn
        .expect("the second disable flip warns");
    let failed2 = health
        .observe(
            &project_reading(&backups_report(failing("DiskFull", MARK_A, false)), 5_000),
            5_000,
        )
        .expect("the reading answers for the tracker's own target")
        .backup_failed
        .expect("the second failing episode opens");
    assert_eq!(
        (warn1.occurrences, warn2.occurrences),
        (1, 3),
        "the health family's one shared persisted counter, as of each actual event",
    );
    assert_eq!((failed1.occurrences, failed2.occurrences), (2, 4));
    assert_ne!(
        EventIdentity::of(&EventDraft::Warn(warn1)),
        EventIdentity::of(&EventDraft::Warn(warn2)),
        "the second actual warn flip is a new key",
    );
    assert_ne!(
        EventIdentity::of(&EventDraft::BackupFailed(failed1)),
        EventIdentity::of(&EventDraft::BackupFailed(failed2)),
        "the second actual failing episode is a new key",
    );
}

/// found_at never enters the key. (a) Two fresh actual engines replay
/// the identical offline episode; only the caller's found_at differs and
/// the identities are equal. (b) BRANCH CONTROL: a clone of the engine
/// mid-episode — a full independent draft, never a file restart and
/// never a new genuine producer trace — confirms the very same reading
/// with yet another found_at and yields the same identity. (c) The gap's
/// found_at (u64::MAX against 0) is equally absent from its key.
#[test]
fn identity_found_at_never_enters_the_key() {
    // (a) replayed-history control.
    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    run(&mut first, &bad_reach_report(unreachable()), 2_000, 5_000);

    // (b) BRANCH CONTROL: the engine branches here, before the confirm.
    let mut branch = first.clone();
    let confirmed = run(&mut first, &bad_reach_report(unauthorized()), 3_000, 5_000);
    let branch_confirmed = run(
        &mut branch,
        &bad_reach_report(unauthorized()),
        3_000,
        77_000,
    );

    let offline = draft_of(&confirmed, InboxKind::Offline);
    let branch_offline = draft_of(&branch_confirmed, InboxKind::Offline);
    let EventDraft::Offline(fact) = &offline else {
        panic!("the confirming read fires offline");
    };
    let EventDraft::Offline(branch_fact) = &branch_offline else {
        panic!("the branch's confirming read fires offline");
    };
    assert_eq!(
        (fact.occurrences, branch_fact.occurrences),
        (1, 1),
        "the same actual episode, the same persisted counter",
    );
    assert_ne!(
        fact.found_at, branch_fact.found_at,
        "the found instants differ"
    );
    assert_eq!(
        EventIdentity::of(&offline),
        EventIdentity::of(&branch_offline),
        "found_at is context, not identity",
    );

    // (a) again, whole: a fresh engine replays the same episode with its
    // own found instants only.
    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 7_000);
    assert!(baseline.is_empty());
    run(&mut second, &bad_reach_report(unreachable()), 2_000, 9_000);
    let replayed = run(&mut second, &bad_reach_report(unauthorized()), 3_000, 9_000);
    assert_eq!(
        EventIdentity::of(&offline),
        EventIdentity::of(&draft_of(&replayed, InboxKind::Offline)),
        "the replayed episode's key is found_at-free",
    );

    // (c) the gap's caller-found instant is likewise absent.
    let cause = || {
        CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
    };
    let mut third = new_engine();
    let baseline = run(&mut third, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    assert!(
        third.capture_cause(Some(cause())),
        "the empty slot takes the cause"
    );
    let closed = run(&mut third, &base_report(), GAP_CLOSE, u64::MAX);
    let mut fourth = new_engine();
    let baseline = run(&mut fourth, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    assert!(
        fourth.capture_cause(Some(cause())),
        "the empty slot takes the cause"
    );
    let replay = run(&mut fourth, &base_report(), GAP_CLOSE, 0);
    let EventDraft::Gap(closed_fact) = draft_of(&closed, InboxKind::Gap) else {
        panic!("the long-silence check closes the gap");
    };
    let EventDraft::Gap(replay_fact) = draft_of(&replay, InboxKind::Gap) else {
        panic!("the replayed close closes the gap");
    };
    assert_ne!(
        closed_fact.found_at(),
        replay_fact.found_at(),
        "the gap facts carry their own exact found instants",
    );
    assert_eq!(
        EventIdentity::of(&draft_of(&closed, InboxKind::Gap)),
        EventIdentity::of(&draft_of(&replay, InboxKind::Gap)),
        "the gap key is the span and the captured reason, not found_at",
    );
}

/// The gap key is the exact span bounds and the captured reason: the
/// same bounds under two different captured causes are different keys,
/// and a longer span under the same cause is a new key. Both producers
/// are actual engines closing actual long-silence checks.
#[test]
fn identity_gap_key_is_bounds_and_captured_reason() {
    let locked = || {
        CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
    };
    let mut first = new_engine();
    let baseline = run(&mut first, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    assert!(
        first.capture_cause(Some(locked())),
        "the empty slot takes the cause"
    );
    let closed = run(&mut first, &base_report(), GAP_CLOSE, u64::MAX);
    let locked_fact = draft_of(&closed, InboxKind::Gap);
    assert_eq!(
        EventIdentity::of(&locked_fact).subject(),
        &Subject::Gap {
            from: 1_000,
            to: GAP_CLOSE,
            reason: GapReason::Locked,
        },
        "the exact persisted bounds and captured reason",
    );

    let mut second = new_engine();
    let baseline = run(&mut second, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    assert!(
        second.capture_cause(Some(CapturedCause::capture_store_refused())),
        "the empty slot takes the cause",
    );
    let refused = run(&mut second, &base_report(), GAP_CLOSE, u64::MAX);
    assert_ne!(
        EventIdentity::of(&locked_fact),
        EventIdentity::of(&draft_of(&refused, InboxKind::Gap)),
        "the same bounds under another captured reason are a new key",
    );

    let mut third = new_engine();
    let baseline = run(&mut third, &base_report(), 1_000, 1_000);
    assert!(baseline.is_empty());
    assert!(
        third.capture_cause(Some(locked())),
        "the empty slot takes the cause"
    );
    let longer = run(&mut third, &base_report(), 1_000 + 5 * CADENCE, u64::MAX);
    assert_ne!(
        EventIdentity::of(&locked_fact),
        EventIdentity::of(&draft_of(&longer, InboxKind::Gap)),
        "a new span is a new key",
    );
}

/// The target is a key part: the very same declared plan introduced to a
/// renamed input (the rename happens in the input's header, before the
/// actual tracker runs) and to the pipeline's own target yields the same
/// subject over different targets — two distinct keys, each scoped by
/// its caller's per-store collection.
#[test]
fn identity_target_is_part_of_the_key() {
    let mut stage_input = plan_report(PLAN_NS, PLAN_NAME, A_MARK, Some("destructive"));
    stage_input.target.name = STAGE.to_string();
    let stage = approvals_for(STAGE, &stage_input, 1_000);
    let prod = approvals_for(
        PROD,
        &plan_report(PLAN_NS, PLAN_NAME, A_MARK, Some("destructive")),
        1_000,
    );
    assert_eq!(stage.len(), 1);
    assert_eq!(prod.len(), 1);
    let stage_id = EventIdentity::of(&EventDraft::Approval(stage[0].clone()));
    let prod_id = EventIdentity::of(&EventDraft::Approval(prod[0].clone()));
    assert_eq!(
        stage_id.subject(),
        prod_id.subject(),
        "the same introduced plan subject",
    );
    assert_eq!(prod_id.target(), PROD);
    assert_eq!(stage_id.target(), STAGE);
    assert_ne!(stage_id, prod_id, "the target is a key part");
}

/// A declared bad reach class, as a reading's reach answer.
fn unreachable() -> ClusterReach {
    ClusterReach::Unreachable {
        error: plain_error(),
    }
}

/// The other declared bad reach class, for the distinct confirming read.
fn unauthorized() -> ClusterReach {
    ClusterReach::Unauthorized {
        error: plain_error(),
    }
}
