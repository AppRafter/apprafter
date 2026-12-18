// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-744: the per-target composition engine, pinned from outside the app
//! crate beside its actual siblings. The test file mounts every real
//! notifier module by path — `inputs`, `time`, `reader`, `approvals`,
//! `applications`, `platform`, `reach`, `backup_health`,
//! `backup_completion`, `backup_integrity`, `gaps` and the new `engine` —
//! so the engine's `super::` siblings are the very modules compiled here,
//! once, exactly as the app will wire them.
//!
//! Every input is declared scripted test data: a pure core fixture
//! [`StatusReport`] whose sections are overwritten with actual Core values,
//! actual-check inputs use the sampling seam — a scripted
//! [`reader::ClusterReader`] and [`reader::Clock`] into the real
//! `read_sampled`, then `project_reading`, then `engine.observe`. Every
//! emitted fact comes out of the actual Rust domain FSMs. Provided views
//! bypass sampling; no business fact is prebuilt, persisted or sent. No store, filesystem,
//! thread, OS notification, mutant or native adapter is involved anywhere.

use std::collections::{BTreeMap, HashSet};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{AppRollup, HeldReconcile, ProblemApp, PROBLEM_HORIZON_HOURS};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[path = "../../src-tauri/src/notifier/backup_health.rs"]
pub mod backup_health;
#[path = "../../src-tauri/src/notifier/backup_integrity.rs"]
pub mod backup_integrity;
#[path = "../../src-tauri/src/notifier/engine.rs"]
pub mod engine;
#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;
#[path = "../../src-tauri/src/notifier/reader.rs"]
pub mod reader;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use engine::{EngineBatch, EngineError, EventDraft, ObservationMode, TargetEngine};
use gaps::{CapturedCause, GapError};
use inputs::project_reading;
use reader::SampleError;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so the engine, the reading and the scripted reader agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, pinning the strict 3× gap
/// threshold at 180 000 ms of silence.
const CADENCE: u64 = 60_000;

/// Plan A's identity pieces (namespace, name, raw creation mark).
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// The held problem row's raw `lastTransitionTime` — also the failing
/// backup's `since` mark and the integrity occurrence mark `LTT_A`.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// A strictly later last-success instant.
const STAMP_2: &str = "2026-10-16T09:00:00Z";
/// The `Synced` condition's raw `lastTransitionTime` on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw `lastTransitionTime`.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";

/// All thirteen frozen inbox kinds, exactly once each.
const ALL_THIRTEEN: &[InboxKind] = &[
    InboxKind::Approval,
    InboxKind::Degraded,
    InboxKind::Recovered,
    InboxKind::Platform,
    InboxKind::Pressure,
    InboxKind::Update,
    InboxKind::Backup,
    InboxKind::BackupFailed,
    InboxKind::IntegrityFailed,
    InboxKind::Warn,
    InboxKind::Offline,
    InboxKind::BackOnline,
    InboxKind::Gap,
];

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean for [`TARGET`]). Declared synthetic fixture data.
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

/// Scripted reach: the read never answered — a confirmed bad observation.
fn bad_reach() -> ClusterReach {
    ClusterReach::Unreachable {
        error: refusal_error(),
    }
}

/// Scripted reach: a 401 stopped the read — the other bad observation.
fn unauthorized_reach() -> ClusterReach {
    ClusterReach::Unauthorized {
        error: refusal_error(),
    }
}

/// Scripted reach override.
fn with_reach(report: &mut StatusReport, reach: ClusterReach) {
    report.reach = reach;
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

/// One actual [`HeldReconcile`] with a raw, nonempty `since` mark.
fn held(since: &str, reason: &str, message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some(since.to_string()),
    }
}

/// One actual [`ProblemApp`]: the tests' held row A, in namespace `shop`.
fn held_row_a() -> ProblemApp {
    ProblemApp {
        namespace: Some("shop".to_string()),
        name: Some("shop-1".to_string()),
        registration: None,
        held: Some(held(MARK_A, "ProgressDeadlineExceeded", "rollout stuck")),
        newest: None,
        ledger_count: 0,
    }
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
    with_problems(report, Vec::new());
}

/// Scripted input: the apps section was asked for and refused (unknown).
fn with_apps_not_read(report: &mut StatusReport) {
    report.apps = Section::NotRead {
        error: refusal_error(),
    };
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

/// The healthy stack: `Ready`/`Synced`/`UpgradeAvailable` all quiet, marked.
fn healthy_stack() -> PlatformStackView {
    stack(vec![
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
        condition(
            "UpgradeAvailable",
            "False",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
    ])
}

/// The bad stack: `Synced` turned bad under Core's own `Negative` polarity
/// (a negative condition is bad when `True`) and `NodeDiskPressure` became
/// `True`, both with raw marks.
fn bad_stack() -> PlatformStackView {
    stack(vec![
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
            Some(BAD_LTT),
        ),
        condition("NodeDiskPressure", "True", None, Some(PRESSURE_LTT)),
        condition(
            "UpgradeAvailable",
            "False",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
    ])
}

/// Scripted input: overwrite the platform section with a known stack.
fn with_platform(report: &mut StatusReport, stack: PlatformStackView) {
    report.platform = Section::Read { value: Some(stack) };
}

/// Scripted input: the platform section was asked for and refused.
fn with_platform_not_read(report: &mut StatusReport) {
    report.platform = Section::NotRead {
        error: refusal_error(),
    };
}

/// Scripted input: Core's own summary carries the update candidate.
fn with_upgrade(report: &mut StatusReport, candidate: &str) {
    report.summary.upgrade_available = Some(candidate.to_string());
}

/// An enabled backup whose verdict is [`BackupHealth::Working`] with the
/// given raw last-success stamp.
fn working(stamp: &str) -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::Working {
            last_success: Some(stamp.to_string()),
        }),
        retention: None,
    }
}

/// An enabled, failing backup with the raw `since` mark and Core's own
/// weekly-check verdict flag.
fn failing(mark: &str, check_verdict: bool) -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::Failing {
            reason: "RunnerOOMKilled".to_string(),
            since: Some(mark.to_string()),
            check_verdict,
        }),
        retention: None,
    }
}

/// A known disabled backups view: the enabled flag is authoritative.
fn disabled_backups() -> BackupsView {
    BackupsView {
        enabled: false,
        health: None,
        retention: None,
    }
}

/// An enabled backup with an unknown health verdict.
fn not_known_backups() -> BackupsView {
    BackupsView {
        enabled: true,
        health: Some(BackupHealth::NotKnown {
            reason: "the operator verdict is unrecognized".to_string(),
        }),
        retention: None,
    }
}

/// Scripted input: overwrite the backups view.
fn with_backups(report: &mut StatusReport, view: BackupsView) {
    report.backups = Some(view);
}

/// Scripted input: no backups view at all (the unknown class, not empty).
fn with_no_backups(report: &mut StatusReport) {
    report.backups = None;
}

/// The scenario's scripted base: the fixture read with the synthetic
/// healthy platform stack and backups enabled and working at `STAMP_1` —
/// reached, plans and apps known-empty.
fn scripted_base() -> StatusReport {
    let mut report = fixture_report();
    with_platform(&mut report, healthy_stack());
    with_backups(&mut report, working(STAMP_1));
    report
}

// ── The actual sampling seam, scripted (no native adapter) ──────────────

/// The scripted clock: answers the declared instant, counts its samples.
struct ScriptedClock {
    instant: u64,
    samples: usize,
}

impl reader::Clock for ScriptedClock {
    fn now_millis(&mut self) -> u64 {
        self.samples += 1;
        self.instant
    }
}

/// The reader adapter's own opaque failure, declared scripted data.
#[derive(Debug)]
struct ReadFailure;

/// What the scripted reader answers: the declared report or its failure.
/// The report rides boxed: a full [`StatusReport`] is a large payload the
/// enum must not inflate.
enum Script {
    Report(Box<StatusReport>),
    Fail,
}

/// The scripted reader: hands back exactly its declared answer.
struct ScriptedReader {
    script: Script,
    calls: Vec<(String, u64)>,
}

impl reader::ClusterReader for ScriptedReader {
    type Error = ReadFailure;

    fn read(&mut self, target: &str, at: u64) -> Result<StatusReport, ReadFailure> {
        self.calls.push((target.to_string(), at));
        match &self.script {
            Script::Report(report) => Ok((**report).clone()),
            Script::Fail => Err(ReadFailure),
        }
    }
}

/// One full pipeline step: the scripted reader and clock through the real
/// `read_sampled` (exactly one clock sample per attempt, the report stamped
/// with that same instant), then `project_reading`, then the engine.
fn drive(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
    mode: ObservationMode,
) -> EngineBatch {
    let mut clock = ScriptedClock {
        instant: checked_at,
        samples: 0,
    };
    let mut reader = ScriptedReader {
        script: Script::Report(Box::new(report.clone())),
        calls: Vec::new(),
    };
    let sampled = reader::read_sampled(&mut reader, &mut clock, TARGET)
        .expect("the scripted reader answers for its target");
    assert_eq!(clock.samples, 1, "exactly one clock sample per attempt");
    assert_eq!(sampled.checked_at, checked_at, "the sampled instant");
    assert_eq!(reader.calls, [(TARGET.to_string(), checked_at)]);
    assert_eq!(
        &sampled.report, report,
        "the sampled Core report is unmodified"
    );
    let reading = project_reading(&sampled.report, sampled.checked_at);
    engine
        .observe(&reading, found_at, mode)
        .expect("the reading answers for the engine's own target")
}

/// An actual check through the whole scripted pipeline.
fn check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> EngineBatch {
    drive(
        engine,
        report,
        checked_at,
        found_at,
        ObservationMode::ActualCheck {
            effective_cadence_ms: CADENCE,
        },
    )
}

/// An already-provided snapshot: no new reader call or clock sample. Its
/// checked_at belongs to the supplied data, not to a new physical check.
fn view(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> EngineBatch {
    engine
        .observe(
            &project_reading(report, checked_at),
            found_at,
            ObservationMode::ProvidedView,
        )
        .expect("the provided snapshot answers for its target")
}

/// A direct observation, for the refusal paths the pipeline cannot reach
/// (a foreign target, a zero cadence): no reader, no clock, no invention.
fn try_observe(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
    mode: ObservationMode,
) -> Result<EngineBatch, EngineError> {
    let reading = project_reading(report, checked_at);
    engine.observe(&reading, found_at, mode)
}

// ── Batch inspection helpers ────────────────────────────────────────────

/// The batch's kinds, in its deterministic group order.
fn kinds(batch: &EngineBatch) -> Vec<InboxKind> {
    batch.drafts.iter().map(EventDraft::kind).collect()
}

/// Asserts the batch carries exactly `expected`, in order.
fn expect_kinds(why: &str, batch: &EngineBatch, expected: &[InboxKind]) {
    assert_eq!(kinds(batch), expected, "{why}: {batch:?}");
}

/// Asserts the batch is empty — no fact, no duplicate, no stand-in.
fn expect_empty(why: &str, batch: &EngineBatch) {
    expect_kinds(why, batch, &[]);
}

/// The approval fact at `at`, failing loudly on any other draft.
fn as_approval(batch: &EngineBatch, at: usize) -> &approvals::ApprovalFound {
    match &batch.drafts[at] {
        EventDraft::Approval(fact) => fact,
        other => panic!("an approval draft: {other:?}"),
    }
}

/// The degraded fact at `at`.
fn as_degraded(batch: &EngineBatch, at: usize) -> &applications::DegradedFact {
    match &batch.drafts[at] {
        EventDraft::Degraded(fact) => fact,
        other => panic!("a degraded draft: {other:?}"),
    }
}

/// The platform condition fact at `at`.
fn as_condition(batch: &EngineBatch, at: usize) -> &platform::ConditionFact {
    match &batch.drafts[at] {
        EventDraft::Platform(platform::PlatformFact::Condition(fact)) => fact,
        other => panic!("a platform condition draft: {other:?}"),
    }
}

/// The platform update fact at `at`.
fn as_update(batch: &EngineBatch, at: usize) -> &platform::UpdateFact {
    match &batch.drafts[at] {
        EventDraft::Platform(platform::PlatformFact::Update(fact)) => fact,
        other => panic!("an update draft: {other:?}"),
    }
}

/// The recovered fact at `at`.
fn as_recovered(batch: &EngineBatch, at: usize) -> &applications::RecoveredFact {
    match &batch.drafts[at] {
        EventDraft::Recovered(fact) => fact,
        other => panic!("a recovered draft: {other:?}"),
    }
}

/// The offline fact at `at`.
fn as_offline(batch: &EngineBatch, at: usize) -> &reach::OfflineFact {
    match &batch.drafts[at] {
        EventDraft::Offline(fact) => fact,
        other => panic!("an offline draft: {other:?}"),
    }
}

/// The back-online fact at `at`.
fn as_back_online(batch: &EngineBatch, at: usize) -> &reach::BackOnlineFact {
    match &batch.drafts[at] {
        EventDraft::BackOnline(fact) => fact,
        other => panic!("a back-online draft: {other:?}"),
    }
}

/// The backup-failed fact at `at`.
fn as_backup_failed(batch: &EngineBatch, at: usize) -> &backup_health::BackupFailedFact {
    match &batch.drafts[at] {
        EventDraft::BackupFailed(fact) => fact,
        other => panic!("a backup-failed draft: {other:?}"),
    }
}

/// The warn fact at `at`.
fn as_warn(batch: &EngineBatch, at: usize) -> &backup_health::WarnFact {
    match &batch.drafts[at] {
        EventDraft::Warn(fact) => fact,
        other => panic!("a warn draft: {other:?}"),
    }
}

/// The backup completion fact at `at`.
fn as_completion(batch: &EngineBatch, at: usize) -> &backup_completion::CompletionFact {
    match &batch.drafts[at] {
        EventDraft::Backup(fact) => fact,
        other => panic!("a completion draft: {other:?}"),
    }
}

/// The integrity fact at `at`.
fn as_integrity(batch: &EngineBatch, at: usize) -> &backup_integrity::IntegrityFailedFact {
    match &batch.drafts[at] {
        EventDraft::IntegrityFailed(fact) => fact,
        other => panic!("an integrity draft: {other:?}"),
    }
}

/// The gap fact at `at`.
fn as_gap(batch: &EngineBatch, at: usize) -> &gaps::GapFact {
    match &batch.drafts[at] {
        EventDraft::Gap(fact) => fact,
        other => panic!("a gap draft: {other:?}"),
    }
}

/// A token from declared protected-pause history, not proof of a real hook
/// or capture time: the factory trusts its supplied predicate.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

/// The mandatory all13 pipeline: one engine, one target, every reading an
/// actual [`StatusReport`] through the scripted reader seam. The frozen
/// kind set collects to exactly the thirteen; stored fields, occurrence
/// marks, extreme `found_at`s, initial markers and the no-duplicate repeat
/// are inspected on the actual drafts; the source report is never touched.
#[test]
fn one_scripted_pipeline_produces_all_thirteen_kinds() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    let pristine = format!("{base:?}");
    let mut seen: HashSet<InboxKind> = HashSet::new();

    // R0 — first reached read: known-empty plans and apps, healthy
    // platform, backups enabled and working at STAMP_1. Every component
    // baselines honestly and silently; the first ever check is the gap
    // baseline, never a gap from epoch zero.
    let batch = check(&mut engine, &base, 1_000, 1_000);
    expect_empty("the first reached read baselines silently", &batch);
    seen.extend(kinds(&batch));

    // R1 — plans gain A, a held app A appears, Synced turns bad,
    // NodeDiskPressure turns True and Core provides the candidate.
    let mut changed = base.clone();
    with_plans(&mut changed, vec![a_plan()]);
    with_problems(&mut changed, vec![held_row_a()]);
    with_platform(&mut changed, bad_stack());
    with_upgrade(&mut changed, UPGRADE);
    let batch = check(&mut engine, &changed, 61_000, 2_000);
    expect_kinds(
        "the changed reading emits in the documented group order",
        &batch,
        &[
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
        ],
    );
    let approval = as_approval(&batch, 0);
    assert_eq!(approval.target, TARGET);
    assert_eq!(approval.namespace, A_NS);
    assert_eq!(approval.name, A_NAME);
    assert_eq!(approval.created, A_MARK);
    assert_eq!(approval.classification.as_deref(), Some("destructive"));
    assert_eq!(approval.found_at, 2_000, "the caller's exact found_at");
    assert_eq!(approval.kind, InboxKind::Approval);
    assert!(
        !approval.initial,
        "the known-empty baseline made A new, not initial (B93)"
    );
    let degraded = as_degraded(&batch, 1);
    assert_eq!(degraded.namespace, A_NS);
    assert_eq!(degraded.source, applications::OccurrenceSource::Held);
    assert_eq!(degraded.occurrence, MARK_A);
    assert_eq!(degraded.reason, "ProgressDeadlineExceeded");
    assert_eq!(degraded.found_at, 2_000);
    let pressure = as_condition(&batch, 2);
    assert_eq!(pressure.kind, InboxKind::Pressure);
    assert_eq!(pressure.condition_type, "NodeDiskPressure");
    assert_eq!(pressure.last_transition, PRESSURE_LTT);
    assert_eq!(pressure.status, "True");
    let synced = as_condition(&batch, 3);
    assert_eq!(synced.kind, InboxKind::Platform);
    assert_eq!(synced.condition_type, "Synced");
    assert_eq!(synced.last_transition, BAD_LTT);
    assert_eq!(
        synced.status, "True",
        "a negative condition is bad when True"
    );
    assert_eq!(synced.polarity, Some(ConditionPolarity::Negative));
    let update = as_update(&batch, 4);
    seen.extend(kinds(&batch));
    assert_eq!(update.kind, InboxKind::Update);
    assert_eq!(update.candidate, UPGRADE);
    assert_eq!(update.found_at, 2_000);

    // R1b — the same reading again: no component duplicates its facts.
    let batch = check(&mut engine, &changed, 62_000, 2_001);
    expect_empty("the same reading never duplicates", &batch);
    seen.extend(kinds(&batch));

    // R2 — the backup verdict fails with the weekly check true: one
    // BackupFailed (new episode after known Working) plus one
    // IntegrityFailed (keyed bad on a known baseline).
    let mut failing_read = changed.clone();
    with_backups(&mut failing_read, failing(MARK_A, true));
    let batch = check(&mut engine, &failing_read, 121_000, 3_000);
    expect_kinds(
        "the failing verdict emits health then integrity",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    let failed = as_backup_failed(&batch, 0);
    assert_eq!(failed.kind, InboxKind::BackupFailed);
    assert_eq!(failed.occurrences, 1, "the health occurrence mark");
    assert!(
        !failed.initial,
        "known Working went before: no first-known episode"
    );
    assert_eq!(failed.reason, "RunnerOOMKilled");
    assert_eq!(failed.since.as_deref(), Some(MARK_A));
    assert!(failed.check_verdict);
    let integrity = as_integrity(&batch, 1);
    assert_eq!(integrity.kind, InboxKind::IntegrityFailed);
    assert_eq!(integrity.last_transition, MARK_A);
    assert_eq!(integrity.found_at, 3_000);
    seen.extend(kinds(&batch));

    // R3 — the first distinct bad reach stays pending; nothing else moves.
    let mut down = failing_read.clone();
    with_reach(&mut down, bad_reach());
    let batch = check(&mut engine, &down, 181_000, 4_000);
    expect_empty("the first bad is pending only", &batch);
    seen.extend(kinds(&batch));

    // R4 — the second distinct bad confirms Offline occurrence 1.
    let mut downed = down.clone();
    with_reach(&mut downed, unauthorized_reach());
    let batch = check(&mut engine, &downed, 241_000, 5_000);
    expect_kinds(
        "the second bad confirms offline",
        &batch,
        &[InboxKind::Offline],
    );
    let offline = as_offline(&batch, 0);
    assert_eq!(offline.kind, InboxKind::Offline);
    assert_eq!(offline.occurrences, 1);
    assert_eq!(offline.source, inputs::ReachKind::Unauthorized);
    assert!(!offline.initial, "the baseline read went before the streak");
    seen.extend(kinds(&batch));

    // R5 — reached again, apps actually cleared, the runner reports a
    // strictly newer success: recovered, back-online 2, completion.
    let mut healing = downed.clone();
    with_reach(&mut healing, ClusterReach::Reached);
    with_no_problems(&mut healing);
    with_backups(&mut healing, working(STAMP_2));
    let batch = check(&mut engine, &healing, 301_000, 6_000);
    expect_kinds(
        "the reached healing read emits recovery, reach and completion",
        &batch,
        &[
            InboxKind::Recovered,
            InboxKind::BackOnline,
            InboxKind::Backup,
        ],
    );
    let recovered = as_recovered(&batch, 0);
    assert_eq!(recovered.namespace, A_NS);
    assert_eq!(recovered.source, applications::OccurrenceSource::Held);
    assert_eq!(
        recovered.reason,
        applications::RecoveryReason::NoLongerReported
    );
    assert_eq!(recovered.occurrence, MARK_A);
    assert!(!recovered.remaining_problem, "the ledger stayed empty");
    let online = as_back_online(&batch, 1);
    assert_eq!(online.kind, InboxKind::BackOnline);
    assert_eq!(online.occurrences, 2, "the reach occurrence mark");
    let completion = as_completion(&batch, 2);
    assert_eq!(completion.kind, InboxKind::Backup);
    assert_eq!(completion.last_success, STAMP_2, "the raw mark verbatim");
    assert_eq!(completion.found_at, 6_000);
    seen.extend(kinds(&batch));

    // R6 — the known enabled -> disabled flip warns once; found_at 0 is a
    // legitimate exact value and rides through untouched.
    let mut off = healing.clone();
    with_backups(&mut off, disabled_backups());
    let batch = check(&mut engine, &off, 361_000, 0);
    expect_kinds("the disable flip warns", &batch, &[InboxKind::Warn]);
    let warn = as_warn(&batch, 0);
    assert_eq!(warn.kind, InboxKind::Warn);
    assert_eq!(warn.occurrences, 2, "the health counter's second emission");
    assert_eq!(warn.found_at, 0, "found_at 0 rides through exactly");
    seen.extend(kinds(&batch));

    // R7 — before any protected pause, already-provided snapshots diff the
    // plan facts without a new reader or a recorded check.
    let mut paused = off.clone();
    with_plans(&mut paused, vec![a_plan(), b_plan()]);
    let batch = view(&mut engine, &paused, 421_000, 7_000);
    expect_kinds(
        "the view diffs facts without a check",
        &batch,
        &[InboxKind::Approval],
    );
    let added = as_approval(&batch, 0);
    assert_eq!(added.name, B_NAME);
    assert!(!added.initial);
    seen.extend(kinds(&batch));

    // R8 — the same view again: still no duplicates, still no check.
    let batch = view(&mut engine, &paused, 441_000, 7_001);
    expect_empty("the repeated view stays silent", &batch);
    seen.extend(kinds(&batch));

    // Only NOW declare the protected pause. No input/reader/view is offered
    // while it is held; the next actual check is the catch-up below.
    assert!(CapturedCause::capture_lock_pause(Some(false)).is_none());
    assert!(CapturedCause::capture_lock_pause(None).is_none());
    assert!(engine.capture_cause(Some(locked())));
    assert!(!engine.capture_cause(Some(CapturedCause::capture_not_running())));

    // R9 — the actual check after more than three effective cadences of
    // silence closes the typed gap over the LAST ACTUAL check's bounds:
    // the views never moved the cursor.
    let batch = check(&mut engine, &paused, 542_000, u64::MAX);
    expect_kinds(
        "the long span closes as a typed gap",
        &batch,
        &[InboxKind::Gap],
    );
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.kind(), InboxKind::Gap);
    assert_eq!(gap.target(), TARGET);
    assert_eq!(
        gap.gap().from,
        361_000,
        "the bound is the last ACTUAL check"
    );
    assert_eq!(gap.gap().to, 542_000, "the closing check's exact stamp");
    assert_eq!(gap.gap().reason, GapReason::Locked, "the captured cause");
    assert_eq!(gap.found_at(), u64::MAX, "the extreme found_at rides whole");
    assert!(gap.read(), "a gap row is never unread (B39)");
    seen.extend(kinds(&batch));

    // The frozen kind set is exactly the thirteen: every kind the engine
    // emitted across the whole pipeline, collected, is the frozen table —
    // none missing, none extra.
    let frozen: HashSet<InboxKind> = ALL_THIRTEEN.iter().copied().collect();
    assert_eq!(frozen.len(), 13, "the frozen table holds thirteen");
    assert_eq!(seen, frozen, "exactly the thirteen kinds appeared");

    // The scripted source was only ever borrowed: its facts are exactly
    // where they were.
    assert_eq!(
        format!("{base:?}"),
        pristine,
        "the source report is immutable"
    );
}

/// The declared unknown matrix: `NotRead`/`NotChecked` sections and a
/// missing backups view are unknown, never empty or healthy — every
/// last-known key rides across them, the honest first-comparable baseline
/// emits its initial marker, and unknown health never resets an episode.
#[test]
fn the_unknown_matrix_carries_known_keys_and_baselines_honestly() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");

    // R0 — the very first comparable read carries plan A: the honest B93
    // initial marker emits; the other components baseline silently.
    let mut first = scripted_base();
    with_plans(&mut first, vec![a_plan()]);
    let batch = check(&mut engine, &first, 1_000, 100);
    expect_kinds(
        "the first comparable read marks its approval initial",
        &batch,
        &[InboxKind::Approval],
    );
    let approval = as_approval(&batch, 0);
    assert!(approval.initial, "B93: the first comparable read's marker");
    assert_eq!(approval.name, A_NAME);

    // R1 — every section unknown at once: nothing emits, nothing resets.
    let mut unknown = first.clone();
    with_plans_not_read(&mut unknown);
    with_apps_not_read(&mut unknown);
    with_platform_not_read(&mut unknown);
    with_no_backups(&mut unknown);
    let batch = check(&mut engine, &unknown, 2_000, 101);
    expect_empty("unknown sections never read as empty", &batch);

    // R2 — plans return with A and B: A rides across the unknown, only B
    // is new, and B is not an initial marker.
    let mut both = unknown.clone();
    with_plans(&mut both, vec![a_plan(), b_plan()]);
    let batch = check(&mut engine, &both, 3_000, 102);
    expect_kinds(
        "A carried across, B is the only news",
        &batch,
        &[InboxKind::Approval],
    );
    let added = as_approval(&batch, 0);
    assert_eq!(added.name, B_NAME);
    assert!(!added.initial);

    // R3 — the platform returns with Core's candidate: one update, the
    // candidate's unknown stretch having retained nothing to emit early.
    let mut candidate = both.clone();
    with_platform(&mut candidate, healthy_stack());
    with_upgrade(&mut candidate, UPGRADE);
    let batch = check(&mut engine, &candidate, 4_000, 103);
    expect_kinds(
        "the candidate arrives as one update",
        &batch,
        &[InboxKind::Update],
    );
    assert_eq!(as_update(&batch, 0).candidate, UPGRADE);

    // R4 — the verdict fails after all those unknown views: the health
    // episode is new but not initial (Working knowledge rode across the
    // unknowns) and the keyed bad is one integrity fact.
    let mut failing_read = candidate.clone();
    with_backups(&mut failing_read, failing(MARK_A, true));
    let batch = check(&mut engine, &failing_read, 5_000, 104);
    expect_kinds(
        "unknown views never reset the health knowledge",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    let failed = as_backup_failed(&batch, 0);
    assert!(!failed.initial);
    assert_eq!(failed.occurrences, 1);

    // R5 — an unknown verdict of an enabled backup: nothing emits and the
    // failing knowledge is retained.
    let mut murky = failing_read.clone();
    with_backups(&mut murky, not_known_backups());
    let batch = check(&mut engine, &murky, 6_000, 105);
    expect_empty("NotKnown retains failing knowledge", &batch);

    // R6 — the same failing mark again: still inside the known episode, no
    // duplicate health or integrity fact — the unknown did not reset.
    let mut again = murky.clone();
    with_backups(&mut again, failing(MARK_A, true));
    let batch = check(&mut engine, &again, 7_000, 106);
    expect_empty("the same episode never duplicates", &batch);

    // R7 — a strictly newer valid success: the completion cursor retained
    // its baseline through every unknown view and advances once.
    let mut healed = again.clone();
    with_backups(&mut healed, working(STAMP_2));
    let batch = check(&mut engine, &healed, 8_000, 107);
    expect_kinds(
        "the retained cursor advances once",
        &batch,
        &[InboxKind::Backup],
    );
    assert_eq!(as_completion(&batch, 0).last_success, STAMP_2);
}

/// Unknown must preserve already-known bad app/condition keys and a known
/// candidate, not just a first known-empty baseline. Same reach pair and
/// ProvidedView keep unrelated check bookkeeping stable for exact equality.
#[test]
fn provided_unknowns_preserve_every_already_known_domain_key() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).unwrap();
    let base = scripted_base();
    expect_empty("baseline", &check(&mut engine, &base, 1_000, 0));
    let mut known = base.clone();
    with_plans(&mut known, vec![a_plan()]);
    with_problems(&mut known, vec![held_row_a()]);
    with_platform(&mut known, bad_stack());
    with_upgrade(&mut known, UPGRADE);
    with_backups(&mut known, failing(MARK_A, true));
    expect_kinds(
        "known keys before unknown",
        &view(&mut engine, &known, 2_000, 1),
        &[
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
            InboxKind::BackupFailed,
            InboxKind::IntegrityFailed,
        ],
    );
    let saved = format!("{engine:?}");
    for not_checked in [false, true] {
        for backups in [
            None,
            Some(not_known_backups()),
            Some(BackupsView {
                enabled: true,
                health: None,
                retention: None,
            }),
            Some(BackupsView {
                enabled: true,
                health: Some(BackupHealth::NotReported {
                    predates: None,
                    stale_left: false,
                }),
                retention: None,
            }),
        ] {
            let mut unknown = known.clone();
            with_plans_not_read(&mut unknown);
            with_apps_not_read(&mut unknown);
            with_platform_not_read(&mut unknown);
            if not_checked {
                unknown.plans = Section::NotChecked;
                unknown.apps = Section::NotChecked;
                unknown.platform = Section::NotChecked;
            }
            unknown.backups = backups;
            let source = serde_json::to_value(&unknown).unwrap();
            expect_empty(
                "unknown emits nothing",
                &view(&mut engine, &unknown, 2_000, u64::MAX),
            );
            assert_eq!(
                format!("{engine:?}"),
                saved,
                "all retained keys, not silent rebaseline"
            );
            assert_eq!(serde_json::to_value(&unknown).unwrap(), source);
            expect_empty(
                "same known facts never re-emit",
                &view(&mut engine, &known, 2_000, 0),
            );
            assert_eq!(format!("{engine:?}"), saved);
        }
    }
}

/// Reach bookkeeping through provided views: an exact replayed pair is a
/// private no-op, a changed pair at the same or a backwards stamp stays
/// distinct, and no provided view ever records a check — the cursor only
/// ever moves on an actual check, so the gap's `from` names the last one.
#[test]
fn views_diff_reach_without_recording_checks() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();

    // The only actual check: the baseline at 1_000.
    let batch = check(&mut engine, &base, 1_000, 900);
    expect_empty("the baseline", &batch);

    // A provided first bad: pending, no fact, no check recorded.
    let mut down = base.clone();
    with_reach(&mut down, bad_reach());
    let batch = view(&mut engine, &down, 60_000, 901);
    expect_empty("the first bad is pending", &batch);

    // The exact same pair again: a private replay, not a confirmation.
    let batch = view(&mut engine, &down, 60_000, 902);
    expect_empty("the replayed pair cannot confirm", &batch);

    // A changed kind at the SAME stamp is distinct: it confirms offline 1.
    let mut downed = down.clone();
    with_reach(&mut downed, unauthorized_reach());
    let batch = view(&mut engine, &downed, 60_000, 903);
    expect_kinds(
        "the changed pair is distinct at the same stamp",
        &batch,
        &[InboxKind::Offline],
    );
    assert_eq!(as_offline(&batch, 0).occurrences, 1);

    // A changed stamp going BACKWARDS is still distinct — the sampling
    // clock is opaque and no staleness gate is invented; the latch holds,
    // so no duplicate offline.
    let batch = view(&mut engine, &downed, 1_000, 904);
    expect_empty(
        "the backwards pair stays distinct without a duplicate",
        &batch,
    );

    // Before declaring any pause, a provided snapshot diffs reach facts —
    // back-online 2 — without a reader call or recorded check.
    let mut healed = downed.clone();
    with_reach(&mut healed, ClusterReach::Reached);
    let batch = view(&mut engine, &healed, 601_000, 905);
    expect_kinds(
        "the view confirms the return",
        &batch,
        &[InboxKind::BackOnline],
    );
    assert_eq!(as_back_online(&batch, 0).occurrences, 2);

    assert!(engine.capture_cause(Some(locked())));
    // The one actual check after all those views: the gap's span starts at
    // the LAST ACTUAL check (1_000), never at any view's stamp — the
    // cursor never moved on a provided view.
    let batch = check(&mut engine, &healed, 542_000, 906);
    expect_kinds(
        "only the actual check mints the gap",
        &batch,
        &[InboxKind::Gap],
    );
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.gap().from, 1_000, "no view stamp ever became a bound");
    assert_eq!(gap.gap().to, 542_000);
    assert_eq!(gap.gap().reason, GapReason::Locked);
}

/// A backwards actual check is a structured error after every domain step
/// ran on the local draft: the whole engine is exactly as it was, and the
/// very facts the failed attempt held emit on the corrected retry —
/// retention, not silence.
#[test]
fn a_backwards_actual_check_rolls_back_and_retries_positively() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();

    // The baseline check and one plan A introduction.
    let batch = check(&mut engine, &base, 1_000, 10);
    expect_empty("the baseline", &batch);
    let mut grew = base.clone();
    with_plans(&mut grew, vec![a_plan()]);
    let batch = check(&mut engine, &grew, 61_000, 11);
    expect_kinds("plan A arrives", &batch, &[InboxKind::Approval]);

    // The backwards actual check: every domain would have run on the local
    // draft (B would be new), but the gap check refuses the span and the
    // whole engine stays byte-identical.
    let before = format!("{engine:?}");
    let mut grew_more = grew.clone();
    with_plans(&mut grew_more, vec![a_plan(), b_plan()]);
    let outcome = try_observe(
        &mut engine,
        &grew_more,
        60_000,
        12,
        ObservationMode::ActualCheck {
            effective_cadence_ms: CADENCE,
        },
    );
    assert!(
        matches!(
            outcome,
            Err(EngineError::Gap(GapError::ClockWentBack {
                previous_checked_at: 61_000,
                checked_at: 60_000,
            }))
        ),
        "the structured backwards refusal: {outcome:?}"
    );
    assert_eq!(format!("{engine:?}"), before, "the whole engine unchanged");

    // The corrected retry: the same facts the failed attempt held emit now.
    let batch = check(&mut engine, &grew_more, 62_000, 13);
    expect_kinds(
        "the corrected retry emits the retained facts",
        &batch,
        &[InboxKind::Approval],
    );
    assert_eq!(as_approval(&batch, 0).name, B_NAME);
}

/// The critical atomic case: a reading that would emit new approval, app,
/// platform and backup facts while the first bad reach goes pending, but
/// whose LAST gap check is invalid (a zero cadence). The whole engine is
/// unchanged, and the exact same facts emit on the corrected retry.
#[test]
fn a_late_invalid_gap_check_rolls_everything_back_for_the_retry() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    let batch = check(&mut engine, &base, 1_000, 20);
    expect_empty("the baseline", &batch);

    // The loaded reading: plan A, held app A, bad platform, candidate,
    // failing verdict — and the first bad reach, pending.
    let mut loaded = base.clone();
    with_plans(&mut loaded, vec![a_plan()]);
    with_problems(&mut loaded, vec![held_row_a()]);
    with_platform(&mut loaded, bad_stack());
    with_upgrade(&mut loaded, UPGRADE);
    with_backups(&mut loaded, failing(MARK_A, true));
    with_reach(&mut loaded, bad_reach());

    // Attempt one: the zero cadence poisons the LAST step after every
    // domain already emitted on the local draft.
    let before = format!("{engine:?}");
    let outcome = try_observe(
        &mut engine,
        &loaded,
        61_000,
        21,
        ObservationMode::ActualCheck {
            effective_cadence_ms: 0,
        },
    );
    assert!(
        matches!(
            outcome,
            Err(EngineError::Gap(GapError::InvalidCadence { cadence_ms: 0 }))
        ),
        "the structured zero-cadence refusal: {outcome:?}"
    );
    assert_eq!(format!("{engine:?}"), before, "no partial commit anywhere");

    // Attempt two, corrected: the exact same facts emit, proving they were
    // retained — not merely silenced — by the failed transaction.
    let batch = check(&mut engine, &loaded, 61_000, 22);
    expect_kinds(
        "the corrected retry emits everything the failed attempt held",
        &batch,
        &[
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
            InboxKind::BackupFailed,
            InboxKind::IntegrityFailed,
        ],
    );
    assert!(!as_approval(&batch, 0).initial);
    assert!(!as_backup_failed(&batch, 5).initial);

    // The pending first bad survived the rollback too: the next distinct
    // bad confirms offline 1.
    let mut downed = loaded.clone();
    with_reach(&mut downed, unauthorized_reach());
    let batch = check(&mut engine, &downed, 121_000, 23);
    expect_kinds(
        "the pending bad survived the rollback",
        &batch,
        &[InboxKind::Offline],
    );
    let offline = as_offline(&batch, 0);
    assert_eq!(offline.occurrences, 1);
    assert!(!offline.initial, "the baseline read went before the streak");
}

/// A late missing-cause error occurs AFTER a local confirmed Offline and
/// backup failure would increment both counters. A corrected retry must emit
/// occurrence 1 for each, not just retain pending state without an emission.
#[test]
fn a_late_unclassified_gap_rolls_back_real_counter_emissions() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).unwrap();
    let base = scripted_base();
    expect_empty("baseline", &check(&mut engine, &base, 1_000, 0));
    let mut pending = base.clone();
    with_reach(&mut pending, bad_reach());
    expect_empty(
        "first bad pending",
        &check(&mut engine, &pending, 61_000, 1),
    );
    let before = format!("{engine:?}");
    let mut loaded = pending.clone();
    with_reach(&mut loaded, unauthorized_reach());
    with_plans(&mut loaded, vec![a_plan()]);
    with_problems(&mut loaded, vec![held_row_a()]);
    with_platform(&mut loaded, bad_stack());
    with_upgrade(&mut loaded, UPGRADE);
    with_backups(&mut loaded, failing(MARK_A, true));
    let outcome = try_observe(
        &mut engine,
        &loaded,
        242_001,
        u64::MAX,
        ObservationMode::ActualCheck {
            effective_cadence_ms: CADENCE,
        },
    );
    match outcome {
        Err(EngineError::Gap(GapError::UnclassifiedGap { from, to })) => {
            assert_eq!((from, to), (61_000, 242_001));
        }
        other => panic!("expected unclassified span, got {other:?}"),
    }
    assert_eq!(format!("{engine:?}"), before);
    // Declared catch-up history supplied for a corrected attempt, not a
    // guessed default and not a real store/lock hook.
    assert!(engine.capture_cause(Some(CapturedCause::capture_not_running())));
    let batch = check(&mut engine, &loaded, 242_001, 2);
    expect_kinds(
        "all discarded facts return on retry",
        &batch,
        &[
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
            InboxKind::Offline,
            InboxKind::BackupFailed,
            InboxKind::IntegrityFailed,
            InboxKind::Gap,
        ],
    );
    assert_eq!(as_offline(&batch, 5).occurrences, 1);
    assert_eq!(as_backup_failed(&batch, 6).occurrences, 1);
    assert!(!as_offline(&batch, 5).initial);
    assert!(!as_backup_failed(&batch, 6).initial);
    assert_eq!(as_gap(&batch, 8).gap().reason, GapReason::NotRunning);
    let retained = format!("{engine:?}");
    expect_empty("same pair replay", &view(&mut engine, &loaded, 242_001, 3));
    assert_eq!(format!("{engine:?}"), retained);
    let mut healed = loaded.clone();
    with_reach(&mut healed, ClusterReach::Reached);
    with_no_problems(&mut healed);
    with_backups(&mut healed, working(STAMP_2));
    let online = check(&mut engine, &healed, 303_001, 4);
    expect_kinds(
        "return counter remains next",
        &online,
        &[
            InboxKind::Recovered,
            InboxKind::BackOnline,
            InboxKind::Backup,
        ],
    );
    assert_eq!(as_back_online(&online, 1).occurrences, 2);
}

/// The constructor's zero cadence is the cursor's own structured
/// `InvalidCadence`; a foreign reading is refused by the engine's target
/// guard BEFORE anything else — even a zero-cadence actual check — and
/// leaves the whole engine unchanged.
#[test]
fn the_constructor_refuses_zero_cadence_and_the_guard_precedes_everything() {
    assert_eq!(
        TargetEngine::new(TARGET, 0).err().map(|error| matches!(
            error,
            EngineError::Gap(GapError::InvalidCadence { cadence_ms: 0 })
        )),
        Some(true),
        "no engine without a threshold"
    );

    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    let batch = check(&mut engine, &base, 1_000, 30);
    expect_empty("the baseline", &batch);
    let before = format!("{engine:?}");

    // A foreign-named report, offered with a poisoned zero-cadence actual
    // check: the target guard wins, nothing else is judged.
    let mut foreign = base.clone();
    foreign.target.name = "another-target".to_string();
    let outcome = try_observe(
        &mut engine,
        &foreign,
        61_000,
        31,
        ObservationMode::ActualCheck {
            effective_cadence_ms: 0,
        },
    );
    assert!(
        matches!(outcome, Err(EngineError::TargetMismatch)),
        "the guard precedes the poisoned check: {outcome:?}"
    );
    assert_eq!(format!("{engine:?}"), before, "the refusal changed nothing");
}

/// A cloned engine is a deep independent draft — the same new reading
/// emits in BOTH engines, one side's unknown keeps its own keys while the
/// other's known-empty clears its own — and two engines on different
/// targets isolate each other through the same guard.
#[test]
fn a_cloned_engine_is_an_independent_per_target_draft() {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    let mut started = base.clone();
    with_plans(&mut started, vec![a_plan()]);
    let batch = check(&mut engine, &started, 1_000, 40);
    expect_kinds(
        "A is new to the fresh engine",
        &batch,
        &[InboxKind::Approval],
    );
    assert!(as_approval(&batch, 0).initial);

    // An unchanged clone formats exactly as its source.
    let mut clone = engine.clone();
    assert_eq!(format!("{engine:?}"), format!("{clone:?}"));

    // The same NEW reading must emit B in BOTH engines independently.
    let mut both = started.clone();
    with_plans(&mut both, vec![a_plan(), b_plan()]);
    for (name, engine) in [("original", &mut engine), ("clone", &mut clone)] {
        let batch = check(engine, &both, 2_000, 41);
        expect_kinds(name, &batch, &[InboxKind::Approval]);
        assert_eq!(as_approval(&batch, 0).name, B_NAME, "{name}");
        assert!(!as_approval(&batch, 0).initial, "{name}");
    }
    assert_eq!(format!("{engine:?}"), format!("{clone:?}"));

    // Divergence: the original's plans go unknown (retains both keys),
    // the clone's plans go known-empty (clears its own keys).
    let mut murky = both.clone();
    with_plans_not_read(&mut murky);
    let batch = check(&mut engine, &murky, 3_000, 42);
    expect_empty("the unknown retains", &batch);
    let cleared = base.clone();
    let batch = check(&mut clone, &cleared, 3_000, 42);
    expect_empty("the known-empty clears silently", &batch);

    // Plans return to just A: the clone re-meets A as news; the original
    // still knows both keys and stays silent.
    let mut only_a = both.clone();
    with_plans(&mut only_a, vec![a_plan()]);
    let batch = check(&mut clone, &only_a, 4_000, 43);
    expect_kinds(
        "the clone's own cleared state re-meets A",
        &batch,
        &[InboxKind::Approval],
    );
    let batch = check(&mut engine, &only_a, 4_000, 43);
    expect_empty("the original's retained keys stay exact", &batch);

    // Per-target isolation: a foreign reading is refused by the guard, on
    // both engines, changing nothing.
    let mut other_engine = TargetEngine::new("another-target", CADENCE).expect("a cadence");
    let before = format!("{engine:?}");
    let foreign = try_observe(
        &mut engine,
        &base_with_target("another-target"),
        5_000,
        44,
        ObservationMode::ProvidedView,
    );
    assert!(
        matches!(foreign, Err(EngineError::TargetMismatch)),
        "the foreign reading is refused: {foreign:?}"
    );
    let foreign_to_other = try_observe(
        &mut other_engine,
        &started,
        5_000,
        45,
        ObservationMode::ProvidedView,
    );
    assert!(
        matches!(foreign_to_other, Err(EngineError::TargetMismatch)),
        "the other engine refuses too: {foreign_to_other:?}"
    );
    assert_eq!(
        format!("{engine:?}"),
        before,
        "the mismatch changed nothing"
    );
}

/// The fixture read renamed to `target`, for the isolation refusals.
fn base_with_target(target: &str) -> StatusReport {
    let mut report = scripted_base();
    report.target.name = target.to_string();
    report
}

/// The scripted reader's own failure rides out of `read_sampled` opaque
/// and untouched, and the engine is never called for it; the clock is
/// sampled exactly once per attempt.
#[test]
fn the_reader_failure_rides_out_and_the_engine_is_never_called() {
    let engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let before = format!("{engine:?}");
    {
        let mut clock = ScriptedClock {
            instant: 1_000,
            samples: 0,
        };
        let mut reader = ScriptedReader {
            script: Script::Fail,
            calls: Vec::new(),
        };
        let outcome = reader::read_sampled(&mut reader, &mut clock, TARGET);
        assert!(
            matches!(outcome, Err(SampleError::Reader(_))),
            "the adapter's own error, opaque: {outcome:?}"
        );
        assert_eq!(clock.samples, 1, "exactly one clock sample per attempt");
        assert_eq!(reader.calls, [(TARGET.to_string(), 1_000)]);
    }
    assert_eq!(format!("{engine:?}"), before, "the engine was never called");

    // The sampler's own target guard still binds the scripted reader: a
    // report answering for another target is refused before any engine.
    let mut clock = ScriptedClock {
        instant: 1_000,
        samples: 0,
    };
    let mut wrong = ScriptedReader {
        script: Script::Report(Box::new(base_with_target("another-target"))),
        calls: Vec::new(),
    };
    let outcome = reader::read_sampled(&mut wrong, &mut clock, TARGET);
    assert!(
        matches!(outcome, Err(SampleError::TargetMismatch { .. })),
        "the sampler refuses a foreign report: {outcome:?}"
    );
    assert_eq!(clock.samples, 1, "one more attempt, one more sample");
}
