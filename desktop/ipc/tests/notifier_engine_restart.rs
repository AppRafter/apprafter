// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-776: the whole-engine restart story, pinned from outside the app crate
//! beside its accepted siblings [`notifier_engine_checkpoint`] and
//! [`notifier_engine`]. The file mounts every real notifier module by path —
//! `applications`, `approvals`, `backup_completion`, `backup_health`,
//! `backup_integrity`, `gaps`, `inputs`, `platform`, `reach`, `time` and the
//! `engine` — so the engine's `super::` siblings are the very modules
//! compiled here, and the story drives the inherent
//! [`TargetEngine::checkpoint`]/[`TargetEngine::restore_checkpoint`] pair on
//! the actual eight pure components.
//!
//! The story: one caller-owned engine produces real typed event drafts over
//! declared core fixture readings; ONE owned owner-only (0600) file under the
//! git-ignored `desktop/target` carries the whole engine state across
//! restarts; every restart is a genuinely NEW engine — a fresh constructor,
//! never a clone — that reads the file and is inspected IMMEDIATELY (full
//! Debug state and all eight canonical child keys) BEFORE any observe. The
//! same file carries the fresh-null frame and the known-empty/known-none
//! baseline frame before any history exists, and a real restart sits strictly
//! BETWEEN the two offline/back-online flaps. All thirteen frozen inbox
//! kinds are seen over that one coherent story, each from the actual Rust
//! producers: the known-empty baseline, the combined bad reading, two
//! offline/back-online flaps, the held-ledger absorption and Core's 24 h
//! horizon, the failed-then-warned backup health, the completion advance,
//! the new integrity marks, the unknown stretch that retains every domain
//! key across the file, and the silent replayed provided views. ALL FOUR
//! historical gap causes — locked, not-running, store-refused and
//! target-off — each ride the file through their own restore and are closed
//! by their own catch-up actual check as a REAL typed gap over the last
//! actual check's bounds. The loaded restored engine also refuses a
//! backwards actual check and a zero-cadence actual check as structured
//! rollbacks, with the source report asserted equal on every direct
//! refusal, and the very facts the failed attempts held emit on the
//! corrected retries.
//!
//! Every input is declared scripted test data projected through the real
//! pipeline; the source report is asserted exactly equal after every
//! observe and refusal; no store, filesystem outside the owned fixture,
//! clock, thread, OS notification, mutant or native adapter is involved
//! anywhere. The synthetic seeded UI-error words ride the actual raw source
//! input (all fields, map entries and causes precondition-checked) and are
//! proven to reach the pipeline — they arm the real pending streak — while
//! the file bytes keep the exact key-only root and child schemas and echo
//! no diagnostic payload. Two engines on two targets isolate each other and
//! the file through the exact guards. The frozen kind set, collected over
//! the whole story, is exactly the thirteen.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::Path;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::PendingPlan;
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{
    AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
    PROBLEM_HORIZON_SECS,
};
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
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use engine::{
    EngineBatch, EngineCheckpointError, EngineError, EventDraft, ObservationMode, TargetEngine,
};
use gaps::CapturedCause;
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so the engine, the readings and the frame header agree without
/// any invention here.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, pinning the strict 3× gap
/// threshold at 180 000 ms of silence.
const CADENCE: u64 = 60_000;
/// A different positive configured cadence a restarted engine is built
/// with: the stored cadence must survive the file, not the new configuration.
const OTHER_CADENCE: u64 = 90_000;
/// A foreign target no engine of this story ever serves.
const FOREIGN: &str = "wi776-elsewhere";

/// Plan A's identity pieces (namespace, name, raw creation mark).
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace, the fact
/// the loaded rollbacks hold and emit on their corrected retries.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// The held problem row's raw `lastTransitionTime` — also the first failing
/// backup's `since` mark and the first integrity occurrence mark.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The second failing backup's `since` mark (a new keyed integrity mark).
const MARK_B: &str = "2026-10-16T10:30:00Z";
/// The third failing backup's `since` mark, first seen after a restart.
const MARK_C: &str = "2026-10-16T10:45:00Z";
/// The ledger's raw `firstSeen` mark — also the horizon recovery's
/// occurrence mark.
const LEDGER_FIRST: &str = "2026-10-16T11:00:00Z";
/// The ledger's raw `lastSeen` mark: strictly past Core's 24 h horizon at
/// the horizon reading's own `checked_at`.
const LEDGER_LAST: &str = "2026-10-16T12:00:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// A strictly later last-success instant: the completion advance.
const STAMP_2: &str = "2026-10-16T09:00:00Z";
/// The `Synced` condition's raw `lastTransitionTime` on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw `lastTransitionTime`.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";

/// Synthetic seeded error words, declared test data only: every UiError
/// field — code, message, help, causes and a structured field entry — rides
/// the actual raw source input in the privacy story, and none of the words
/// may ever reach the owned file. No generic credential rule is claimed or
/// proven; this is the finite error-privacy proof only.
const SEEDED_CODE: &str = "apprafter::cluster::kube_failed";
const SEEDED_MESSAGE: &str = "wi776 seeded diagnostic message words";
const SEEDED_HELP: &str = "wi776 seeded help words";
const SEEDED_CAUSE: &str = "wi776 seeded cause words";
const SEEDED_FIELD_KEY: &str = "wi776SeededField";
const SEEDED_FIELD_VALUE: &str = "wi776 seeded field value";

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

/// The ten required root keys, in canonical export order.
const ROOT_KEYS: [&str; 10] = [
    "version",
    "target",
    "approvalsKeys",
    "appsKeys",
    "platformKeys",
    "reachKeys",
    "healthKeys",
    "completionKeys",
    "integrityKeys",
    "gapKeys",
];

/// The envelope slot of the gap child, for per-slot compares.
const GAP: usize = 7;

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean). Declared synthetic fixture data.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic for a `NotRead` section or reach, declared
/// input.
fn refusal_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed: connection refused".into(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::new(),
    }
}

/// The synthetic seeded diagnostic: every [`UiError`] field carries a
/// declared word — the message, the help, one cause, and one structured
/// field entry — so the privacy story can prove the whole payload rides the
/// input and none of it rides the file.
fn seeded_error() -> UiError {
    UiError {
        code: Some(SEEDED_CODE.into()),
        message: SEEDED_MESSAGE.into(),
        help: Some(SEEDED_HELP.into()),
        causes: vec![SEEDED_CAUSE.into()],
        fields: BTreeMap::from([(
            SEEDED_FIELD_KEY.into(),
            serde_json::Value::String(SEEDED_FIELD_VALUE.into()),
        )]),
    }
}

/// Scripted reach: the read never answered — a confirmed bad observation
/// carrying exactly the given declared diagnostic.
fn reach_unreachable(error: UiError) -> ClusterReach {
    ClusterReach::Unreachable { error }
}

/// Scripted reach: a 401 stopped the read — the other bad observation.
fn reach_unauthorized(error: UiError) -> ClusterReach {
    ClusterReach::Unauthorized { error }
}

/// Scripted override: set the report's reach to exactly the given class.
fn with_reach(report: &mut StatusReport, reach: ClusterReach) {
    report.reach = reach;
}

/// One actual [`PendingPlan`] with a complete identity and classification.
fn a_plan() -> PendingPlan {
    PendingPlan {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        classification: Some("destructive".to_string()),
        created: Some(A_MARK.to_string()),
    }
}

/// The story's second plan B, new to a loaded engine mid-story.
fn b_plan() -> PendingPlan {
    PendingPlan {
        namespace: Some(B_NS.to_string()),
        name: Some(B_NAME.to_string()),
        classification: Some("routine".to_string()),
        created: Some(B_MARK.to_string()),
    }
}

/// Scripted input: overwrite the plans section with the given actual plans.
fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: apprafter_core::migration::PendingPlans { plans },
    };
}

/// Scripted input: the plans section was asked for and refused (unknown).
fn plans_not_read(report: &mut StatusReport, error: UiError) {
    report.plans = Section::NotRead { error };
}

/// Scripted input: the plans section was never asked (unknown).
fn plans_not_checked(report: &mut StatusReport) {
    report.plans = Section::NotChecked;
}

/// One actual [`HeldReconcile`] with a raw, nonempty `since` mark.
fn held(since: &str) -> HeldReconcile {
    HeldReconcile {
        reason: "ProgressDeadlineExceeded".to_string(),
        message: "rollout stuck".to_string(),
        since: Some(since.to_string()),
    }
}

/// One actual [`LedgerProblem`] with raw, nonempty occurrence marks.
fn ledger(first: &str, last: &str) -> LedgerProblem {
    LedgerProblem {
        reason: "BackOff".to_string(),
        message: "container restarting".to_string(),
        first_seen: Some(first.to_string()),
        last_seen: last.to_string(),
        count: 3,
    }
}

/// The story's row A: the operator's hold AND the freshest ledger entry,
/// both carrying raw marks — the held channel dominates, so the ledger mark
/// observed on the same held read is absorbed by it.
fn held_row_with_ledger() -> ProblemApp {
    ProblemApp {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        registration: None,
        held: Some(held(MARK_A)),
        newest: Some(ledger(LEDGER_FIRST, LEDGER_LAST)),
        ledger_count: 1,
    }
}

/// Row A with the hold cleared and the absorbed ledger entry still present:
/// the clearance must recover alone, with no duplicate degradation of the
/// absorbed mark, and `remaining_problem` keeps the still-present ledger
/// from reading as full health.
fn cleared_hold_row() -> ProblemApp {
    ProblemApp {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        registration: None,
        held: None,
        newest: Some(ledger(LEDGER_FIRST, LEDGER_LAST)),
        ledger_count: 1,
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
fn apps_not_read(report: &mut StatusReport, error: UiError) {
    report.apps = Section::NotRead { error };
}

/// Scripted input: the apps section was never asked (unknown).
fn apps_not_checked(report: &mut StatusReport) {
    report.apps = Section::NotChecked;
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
/// and `NodeDiskPressure` became `True`, both with raw marks.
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

/// Scripted input: the platform section was asked for and refused (unknown).
fn platform_not_read(report: &mut StatusReport, error: UiError) {
    report.platform = Section::NotRead { error };
}

/// Scripted input: the platform section was never asked (unknown).
fn platform_not_checked(report: &mut StatusReport) {
    report.platform = Section::NotChecked;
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

/// An enabled, failing backup with the given raw `since` mark and Core's own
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
/// reached, plans and apps known-empty, no candidate.
fn scripted_base() -> StatusReport {
    let mut report = fixture_report();
    with_platform(&mut report, healthy_stack());
    with_backups(&mut report, working(STAMP_1));
    report
}

/// The combined bad reading: plans gain A, a held row with its ledger
/// appears, `Synced` turns bad, `NodeDiskPressure` turns `True`, Core
/// provides the candidate and the backup verdict fails.
fn combined_report() -> StatusReport {
    let mut report = scripted_base();
    with_plans(&mut report, vec![a_plan()]);
    with_problems(&mut report, vec![held_row_with_ledger()]);
    with_platform(&mut report, bad_stack());
    with_upgrade(&mut report, UPGRADE);
    with_backups(&mut report, failing(MARK_A, true));
    report
}

// ── The real engine seam, scripted (no reader, no clock) ────────────────

/// An actual check: the projected reading recorded as real gap bookkeeping
/// at the supplied effective cadence. The source report is asserted exactly
/// equal after the call, so the projection can never be shown to have
/// normalized the caller's facts.
fn check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
    effective_cadence_ms: u64,
) -> EngineBatch {
    let source = report.clone();
    let batch = engine
        .observe(
            &project_reading(report, checked_at),
            found_at,
            ObservationMode::ActualCheck {
                effective_cadence_ms,
            },
        )
        .expect("the actual check answers for the engine's own target");
    assert_eq!(
        &source, report,
        "the projected source report is untouched by the check"
    );
    batch
}

/// An already-provided snapshot: facts diff, the gap cursor never moves.
/// The source report is asserted exactly equal after the call.
fn observe_view(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> EngineBatch {
    let source = report.clone();
    let batch = engine
        .observe(
            &project_reading(report, checked_at),
            found_at,
            ObservationMode::ProvidedView,
        )
        .expect("the provided snapshot answers for its target");
    assert_eq!(
        &source, report,
        "the projected source report is untouched by the view"
    );
    batch
}

/// A direct observation, for the refusal paths the pipeline cannot reach (a
/// foreign target, a backwards clock, a zero cadence): no reader, no clock,
/// no invention. The source report is asserted exactly equal after the
/// call — on the refusal paths too, so a direct refusal is shown never to
/// have normalized the caller's facts.
fn try_observe(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
    mode: ObservationMode,
) -> Result<EngineBatch, EngineError> {
    let source = report.clone();
    let reading = project_reading(report, checked_at);
    let outcome = engine.observe(&reading, found_at, mode);
    assert_eq!(
        &source, report,
        "the projected source report is untouched by the direct observation"
    );
    outcome
}

// ── Batch inspection helpers ────────────────────────────────────────────

/// Asserts the batch carries exactly `expected`, in order.
fn expect_kinds(why: &str, batch: &EngineBatch, expected: &[InboxKind]) {
    let kinds: Vec<InboxKind> = batch.drafts.iter().map(EventDraft::kind).collect();
    assert_eq!(kinds, expected, "{why}: {batch:?}");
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

/// The recovered fact at `at`.
fn as_recovered(batch: &EngineBatch, at: usize) -> &applications::RecoveredFact {
    match &batch.drafts[at] {
        EventDraft::Recovered(fact) => fact,
        other => panic!("a recovered draft: {other:?}"),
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

// ── Canonical state inspection ──────────────────────────────────────────

/// The engine's whole canonical frame: header plus all eight child texts.
fn canonical(engine: &TargetEngine) -> Vec<u8> {
    engine.checkpoint().expect("a valid engine export")
}

/// The engine's full state as one Debug text, for immediate unchanged-state
/// asserts before any observe can move a loaded state.
fn debug_of(engine: &TargetEngine) -> String {
    format!("{engine:?}")
}

/// The frame decoded as a JSON value (own canonical frames only).
fn decode(frame: &[u8]) -> serde_json::Value {
    serde_json::from_slice(frame).expect("an own canonical frame")
}

/// One child's opaque text, decoded as a JSON value.
fn child(slot_key: &str, root: &serde_json::Value) -> serde_json::Value {
    serde_json::from_str(root[slot_key].as_str().expect("an opaque child text"))
        .expect("a decodable own child text")
}

/// A raw JSON string value, for decoded child value compares.
fn s(value: &str) -> serde_json::Value {
    serde_json::Value::String(value.to_string())
}

/// Escapes a text into the JSON string value that carries it opaquely.
fn json_text(inner: &str) -> String {
    // Serialize a STRING, never parse or normalize its JSON contents.
    serde_json::to_string(inner).expect("a JSON string value")
}

/// The declared envelope: ten required keys, the children embedded as
/// escaped JSON strings, no codec help — built from OWN exports only.
fn declared_root(target: &str, children: [String; 8]) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":{},"approvalsKeys":{},"appsKeys":{},"platformKeys":{},"reachKeys":{},"healthKeys":{},"completionKeys":{},"integrityKeys":{},"gapKeys":{}}}"#,
        json_text(target),
        json_text(&children[0]),
        json_text(&children[1]),
        json_text(&children[2]),
        json_text(&children[3]),
        json_text(&children[4]),
        json_text(&children[5]),
        json_text(&children[6]),
        json_text(&children[7]),
    )
    .into_bytes()
}

/// The eight children's own canonical texts of an OWN canonical frame,
/// extracted for the rebuild proof and per-slot compares only — never an
/// incoming frame.
fn child_texts_of(frame: &[u8]) -> [String; 8] {
    let root = decode(frame);
    let text = |key: &str| {
        root[key]
            .as_str()
            .expect("an opaque child text")
            .to_string()
    };
    [
        text("approvalsKeys"),
        text("appsKeys"),
        text("platformKeys"),
        text("reachKeys"),
        text("healthKeys"),
        text("completionKeys"),
        text("integrityKeys"),
        text("gapKeys"),
    ]
}

/// The frame's own header target, extracted from an OWN canonical frame.
fn header_target(frame: &[u8]) -> String {
    decode(frame)["target"]
        .as_str()
        .expect("the header target")
        .to_string()
}

/// The root carries exactly the ten required keys, in the canonical export
/// order, on the actual bytes: every `"key":` occurrence is found at a
/// strictly advancing offset (the root's `version`/`target` precede the
/// nested child texts that also carry those two keys), and the exact key
/// set is pinned by the rebuild equality beside it.
fn assert_root_keys(frame: &[u8], why: &str) {
    let text = String::from_utf8(frame.to_vec()).expect("utf-8 frame");
    let mut cursor = 0;
    for key in ROOT_KEYS {
        let needle = format!("\"{key}\":");
        let at = text[cursor..]
            .find(&needle)
            .unwrap_or_else(|| panic!("{why}: root key {key} missing"));
        cursor += at + needle.len();
    }
}

/// Every child text on these bytes carries exactly its own key set — the
/// key-only schemas, no diagnostic payload, no extra field.
fn assert_child_key_sets(frame: &[u8], why: &str) {
    let texts = child_texts_of(frame);
    let expected: [&[&str]; 8] = [
        &["version", "target", "lastKnown"],
        &["version", "target", "lastKnown"],
        &["version", "target", "conditions", "candidate"],
        &[
            "version",
            "target",
            "lastObservation",
            "pendingInitial",
            "offlineEmitted",
            "occurrences",
        ],
        &[
            "version",
            "target",
            "lastKnownEnabled",
            "lastKnownFailing",
            "occurrences",
        ],
        &["version", "target", "highest"],
        &["version", "target", "baselineKnown", "lastKnownBadMark"],
        &[
            "version",
            "target",
            "lastCheckedAt",
            "effectiveCadenceMs",
            "capturedCause",
        ],
    ];
    for (slot, text) in texts.iter().enumerate() {
        let value: serde_json::Value = serde_json::from_str(text)
            .unwrap_or_else(|error| panic!("{why}: child slot {slot} undecodable: {error}"));
        let mut actual: Vec<&str> = value
            .as_object()
            .expect("a flat child object")
            .keys()
            .map(String::as_str)
            .collect();
        actual.sort_unstable();
        let mut wanted = expected[slot].to_vec();
        wanted.sort_unstable();
        assert_eq!(actual, wanted, "{why}: child slot {slot} key set");
    }
}

/// The whole frame's exact declared shape: rebuild it from its own decoded
/// children and compare — the canonical export IS the declared ten-key root.
fn assert_declared_shape(frame: &[u8], why: &str) {
    assert_root_keys(frame, why);
    let rebuilt = declared_root(&header_target(frame), child_texts_of(frame));
    assert_eq!(
        frame,
        rebuilt.as_slice(),
        "{why}: the declared ten-key root"
    );
    assert_child_key_sets(frame, why);
}

// ── The owned fixture file ──────────────────────────────────────────────

/// An owned scratch directory under the git-ignored `desktop/target` (built
/// from the compile-time manifest path; `/tmp` may not exist inside Nix).
fn owned_dir() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(1)
        .expect("desktop/ above the ipc crate")
        .join("target");
    tempfile::Builder::new()
        .prefix("wi776-engine-restart-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("engine-restart-state.json")
}

/// The first write of the fixture file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed and the handle dropped.
fn write_first(path: &Path, bytes: &[u8]) {
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of the fixture file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi776-engine", Some(0o600))
        .expect("the atomic rewrite");
}

/// Reopens and reads the fixture file's actual bytes from disk.
fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("the fixture file reopened")
}

/// The file's Unix mode, for the owner-only assertion.
#[cfg(unix)]
fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .expect("the fixture file's metadata")
        .permissions()
        .mode()
        & 0o777
}

/// The instant `stamp` names, in the tests' own millisecond arithmetic.
fn stamp_ms(stamp: &str) -> u64 {
    u64::try_from(
        chrono::DateTime::parse_from_rfc3339(stamp)
            .expect("the test stamp parses")
            .timestamp_millis(),
    )
    .expect("the test stamp epoch fits u64")
}

/// Core's own horizon, in the same millisecond arithmetic.
fn horizon_ms() -> u64 {
    u64::try_from(PROBLEM_HORIZON_SECS).expect("the horizon fits u64") * 1_000
}

/// The fixture read renamed to `target`, for the isolation refusals.
fn base_with_target(target: &str) -> StatusReport {
    let mut report = scripted_base();
    report.target.name = target.to_string();
    report
}

/// The stored `capturedCause` child value of the frame (decoded).
fn captured_cause(frame: &[u8]) -> serde_json::Value {
    child("gapKeys", &decode(frame))["capturedCause"].clone()
}

/// Restarts the story engine from the file: a genuinely NEW engine — the
/// fresh constructor call itself, never a clone (no engine is ever
/// `clone`d into a restart) — reads the file's actual bytes and is
/// inspected IMMEDIATELY, before any observe: full Debug state, the whole
/// canonical frame, the declared ten-key root order and all eight
/// children's exact key sets. No inequality precondition is imposed: a
/// legitimate fresh-frame restart may land byte-identical to a fresh
/// constructor, and that is exactness, not suspicion. Returns the new
/// engine.
fn restart_from_file(
    path: &Path,
    constructor_cadence: u64,
    saved_debug: &str,
    saved_bytes: &[u8],
    why: &str,
) -> TargetEngine {
    let mut restarted =
        TargetEngine::new(TARGET, constructor_cadence).expect("a positive constructor cadence");
    restarted
        .restore_checkpoint(&read_file(path))
        .unwrap_or_else(|error| panic!("{why}: the file restarts the engine: {error:?}"));
    assert_eq!(
        debug_of(&restarted),
        saved_debug,
        "{why}: immediate full Debug state, before any observe"
    );
    assert_eq!(
        canonical(&restarted),
        saved_bytes,
        "{why}: all eight canonical child keys and the header whole"
    );
    assert_declared_shape(&canonical(&restarted), why);
    restarted
}

/// A token from declared protected-pause history, not proof of a real hook
/// or capture time: the factory trusts its supplied predicate.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

// ── The story ───────────────────────────────────────────────────────────

/// One owned owner-only file carries one engine through the whole
/// thirteen-kind story across many real restarts: the fresh-null frame and
/// the known-empty/known-none baseline frame each cross the SAME file
/// before any history exists; the combined bad reading, no replay, two
/// offline/back-online flaps with a REAL restart strictly between them,
/// the held-ledger absorption and the 24 h horizon, the failed-then-warned
/// health with the completion advance, the new integrity marks, the loaded
/// backwards and zero-cadence rollbacks with their corrected retries, the
/// unknown stretch retaining every domain key across the file, and the
/// silent replayed views. ALL FOUR historical causes — locked,
/// not-running, store-refused and target-off — each cross the file through
/// their own restore and close their own REAL typed gap at their own
/// catch-up actual check over the last actual check's bounds. Every
/// restart is a genuinely new engine inspected immediately before any
/// observe; every batch's kinds are exact; the collected kind set is
/// exactly the thirteen.
#[test]
fn one_owned_owner_only_file_carries_all_thirteen_kinds_across_restarts() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let base_t = stamp_ms(STAMP_1);
    let mut seen: HashSet<InboxKind> = HashSet::new();

    // The fresh engine's own canonical export is the declared ten-key root
    // whose never-comparable knowledge is `null`/`unknown` — not empty.
    let engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let fresh = canonical(&engine);
    assert_declared_shape(&fresh, "the fresh frame");
    assert_eq!(header_target(&fresh), TARGET, "the header target");
    assert_eq!(
        decode(&fresh)["approvalsKeys"],
        s(child_texts_of(&fresh)[0].as_str()),
        "the approvals child rides as an opaque string"
    );
    assert_eq!(
        child("approvalsKeys", &decode(&fresh))["lastKnown"],
        serde_json::Value::Null,
        "never-comparable approvals knowledge is null, not empty"
    );
    assert_eq!(
        child("platformKeys", &decode(&fresh))["candidate"]["kind"],
        "unknown",
        "no current candidate knowledge on a fresh engine"
    );
    assert_eq!(
        child("gapKeys", &decode(&fresh))["lastCheckedAt"],
        serde_json::Value::Null,
        "no invented epoch-zero check on a fresh engine"
    );

    // The FRESH-NULL frame itself crosses the SAME file: the whole
    // never-touched state is written owner-only and a genuinely new engine
    // lands exactly there, inspected immediately before any observe.
    let fresh_debug = debug_of(&engine);
    write_first(&path, &fresh);
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the fresh write is owner-only");
    assert_eq!(read_file(&path), fresh, "the fresh bytes are the frame");
    let mut engine = restart_from_file(
        &path,
        OTHER_CADENCE,
        &fresh_debug,
        &fresh,
        "the fresh-null restart",
    );
    let root = decode(&fresh);
    assert_eq!(
        child("approvalsKeys", &root)["lastKnown"],
        serde_json::Value::Null,
        "the fresh-null approvals knowledge crossed the file"
    );
    assert_eq!(
        child("platformKeys", &root)["candidate"]["kind"],
        "unknown",
        "the fresh unknown candidate crossed the file"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::Null,
        "no invented epoch-zero check crossed the file"
    );
    assert_eq!(
        child("completionKeys", &root)["highest"],
        serde_json::Value::Null,
        "the never-baselined completion cursor crossed the file"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(0),
        "the fresh zero occurrence counter crossed the file"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownEnabled"],
        serde_json::Value::Null,
        "the fresh unknown health knowledge crossed the file"
    );
    assert_eq!(
        child("integrityKeys", &root)["baselineKnown"],
        serde_json::Value::Bool(false),
        "the fresh unknown integrity baseline crossed the file"
    );
    assert_eq!(
        child("gapKeys", &root)["capturedCause"],
        serde_json::Value::Null,
        "no invented cause crossed the file"
    );

    // R0 — the first reached actual check baselines honestly and silently:
    // known-empty is stored as empty (not null), the candidate's absence is
    // known (`none`), the backup knowledge is known true/false, the
    // completion cursor holds STAMP_1, and the first check's stamp is the
    // baseline — never a gap from epoch zero.
    let batch = check(&mut engine, &scripted_base(), base_t, 1_000, CADENCE);
    expect_empty("the first reached read baselines silently", &batch);
    let baseline = canonical(&engine);
    let root = decode(&baseline);
    assert_eq!(
        child("approvalsKeys", &root)["lastKnown"],
        serde_json::Value::Array(Vec::new()),
        "a known-empty read stores an empty set, not null"
    );
    assert_eq!(
        child("appsKeys", &root)["lastKnown"],
        serde_json::Value::Array(Vec::new()),
        "known-empty apps knowledge, not null"
    );
    assert_eq!(
        child("platformKeys", &root)["candidate"]["kind"],
        "none",
        "the candidate's known absence, not unknown"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownEnabled"],
        serde_json::Value::Bool(true),
        "the enabled knowledge is known"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownFailing"],
        serde_json::Value::Bool(false),
        "the failing knowledge is known false"
    );
    assert_eq!(
        child("completionKeys", &root)["highest"],
        s(STAMP_1),
        "the completion baseline"
    );
    assert_eq!(
        child("integrityKeys", &root)["baselineKnown"],
        serde_json::Value::Bool(true),
        "the integrity baseline is known"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::from(base_t),
        "the first actual check's exact stamp"
    );

    // The KNOWN-EMPTY/KNOWN-NONE frame crosses the SAME file: the honest
    // baseline state is rewritten owner-only and another genuinely new
    // engine lands exactly there, inspected immediately before any observe.
    let baseline_debug = debug_of(&engine);
    rewrite(&path, &baseline);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the baseline write stays owner-only"
    );
    assert_eq!(
        read_file(&path),
        baseline,
        "the baseline bytes are the frame"
    );
    let mut engine = restart_from_file(
        &path,
        CADENCE,
        &baseline_debug,
        &baseline,
        "the known-empty restart",
    );
    let root = decode(&baseline);
    assert_eq!(
        child("approvalsKeys", &root)["lastKnown"],
        serde_json::Value::Array(Vec::new()),
        "the known-empty approvals key crossed the file"
    );
    assert_eq!(
        child("appsKeys", &root)["lastKnown"],
        serde_json::Value::Array(Vec::new()),
        "the known-empty apps key crossed the file"
    );
    assert_eq!(
        child("platformKeys", &root)["candidate"]["kind"],
        "none",
        "the candidate's known absence crossed the file"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownFailing"],
        serde_json::Value::Bool(false),
        "the known-false health knowledge crossed the file"
    );
    assert_eq!(
        child("completionKeys", &root)["highest"],
        s(STAMP_1),
        "the completion baseline crossed the file"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::from(base_t),
        "the first actual check's stamp crossed the file"
    );

    // R1 — the combined bad reading emits in the documented group order,
    // every fact from the actual producers. The held row's ledger mark is
    // absorbed by the held read: exactly ONE degraded fact fires, on the
    // held channel.
    let mut pending = combined_report();
    with_reach(&mut pending, reach_unreachable(refusal_error()));
    let batch = check(&mut engine, &pending, base_t + 60_000, 2_000, CADENCE);
    expect_kinds(
        "the combined reading emits in the documented group order",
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
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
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
        "the known-empty baseline made A new, not initial"
    );
    let degraded = as_degraded(&batch, 1);
    assert_eq!(degraded.target, TARGET);
    assert_eq!(degraded.namespace, A_NS);
    assert_eq!(degraded.name, A_NAME);
    assert_eq!(degraded.source, applications::OccurrenceSource::Held);
    assert_eq!(degraded.occurrence, MARK_A, "the held channel's raw mark");
    assert_eq!(degraded.reason, "ProgressDeadlineExceeded");
    assert_eq!(degraded.found_at, 2_000);
    assert_eq!(degraded.kind, InboxKind::Degraded);
    let pressure = as_condition(&batch, 2);
    assert_eq!(pressure.target, TARGET);
    assert_eq!(pressure.kind, InboxKind::Pressure);
    assert_eq!(pressure.condition_type, "NodeDiskPressure");
    assert_eq!(pressure.last_transition, PRESSURE_LTT);
    assert_eq!(pressure.status, "True");
    assert_eq!(pressure.found_at, 2_000);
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
    assert_eq!(update.target, TARGET);
    assert_eq!(update.kind, InboxKind::Update);
    assert_eq!(update.candidate, UPGRADE);
    assert_eq!(update.found_at, 2_000);
    let failed = as_backup_failed(&batch, 5);
    assert_eq!(failed.kind, InboxKind::BackupFailed);
    assert_eq!(failed.occurrences, 1, "the health occurrence mark");
    assert!(
        !failed.initial,
        "known Working went before: no first-known episode"
    );
    assert_eq!(failed.reason, "RunnerOOMKilled");
    assert_eq!(failed.since.as_deref(), Some(MARK_A));
    assert!(failed.check_verdict);
    assert_eq!(failed.found_at, 2_000);
    let integrity = as_integrity(&batch, 6);
    assert_eq!(integrity.kind, InboxKind::IntegrityFailed);
    assert_eq!(integrity.last_transition, MARK_A);
    assert_eq!(integrity.reason, "RunnerOOMKilled");
    assert_eq!(integrity.found_at, 2_000);

    // R1b — the exact same reading at the exact same stamp is a private
    // replay: no duplicate anywhere, no reach confirmation, no change.
    let mut replayed = combined_report();
    with_reach(&mut replayed, reach_unreachable(refusal_error()));
    let batch = check(&mut engine, &replayed, base_t + 60_000, 2_001, CADENCE);
    expect_empty("the replayed reading never duplicates", &batch);

    // R2 — the second distinct bad confirms Offline occurrence 1, naming
    // the confirming bad class, not initial after the baseline read.
    let mut confirmed = combined_report();
    with_reach(&mut confirmed, reach_unauthorized(refusal_error()));
    let batch = check(&mut engine, &confirmed, base_t + 121_000, 2_100, CADENCE);
    expect_kinds(
        "the second distinct bad confirms offline",
        &batch,
        &[InboxKind::Offline],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let offline = as_offline(&batch, 0);
    assert_eq!(offline.target, TARGET);
    assert_eq!(offline.kind, InboxKind::Offline);
    assert_eq!(offline.occurrences, 1);
    assert_eq!(offline.source, inputs::ReachKind::Unauthorized);
    assert!(!offline.initial, "the baseline read went before the streak");
    assert_eq!(offline.found_at, 2_100);

    // R3 — a reached provided view closes flap one: the hold clears while
    // the absorbed ledger entry stays (recovery alone, remaining_problem
    // true, no duplicate degraded), the return confirms (occurrence 2) and
    // the strictly newer success advances the completion cursor. The view
    // diffs the domains but leaves the gap cursor's exact state unchanged.
    let mut healing = combined_report();
    with_reach(&mut healing, ClusterReach::Reached);
    with_problems(&mut healing, vec![cleared_hold_row()]);
    with_backups(&mut healing, working(STAMP_2));
    let gap_before = canonical(&engine);
    let batch = observe_view(&mut engine, &healing, base_t + 181_000, 2_200);
    expect_kinds(
        "the view recovers, confirms the return and advances completion",
        &batch,
        &[
            InboxKind::Recovered,
            InboxKind::BackOnline,
            InboxKind::Backup,
        ],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let recovered = as_recovered(&batch, 0);
    assert_eq!(recovered.target, TARGET);
    assert_eq!(recovered.namespace, A_NS);
    assert_eq!(recovered.name, A_NAME);
    assert_eq!(recovered.reason, applications::RecoveryReason::HeldCleared);
    assert_eq!(recovered.source, applications::OccurrenceSource::Held);
    assert_eq!(recovered.occurrence, MARK_A, "the retired held mark");
    assert!(
        recovered.remaining_problem,
        "the still-present ledger keeps the problem"
    );
    assert_eq!(recovered.found_at, 2_200);
    let online = as_back_online(&batch, 1);
    assert_eq!(online.kind, InboxKind::BackOnline);
    assert_eq!(online.occurrences, 2, "the reach occurrence mark");
    assert_eq!(online.source, inputs::ReachKind::Reached);
    assert!(!online.initial);
    let completion = as_completion(&batch, 2);
    assert_eq!(completion.kind, InboxKind::Backup);
    assert_eq!(completion.last_success, STAMP_2, "the raw mark verbatim");
    assert_eq!(completion.found_at, 2_200);
    assert_eq!(
        child_texts_of(&gap_before)[GAP],
        child_texts_of(&canonical(&engine))[GAP],
        "the provided view never moved the gap cursor"
    );

    // R4 — the row is gone entirely at a reached reading whose own
    // `checked_at` is strictly past Core's 24 h horizon over the ledger's
    // raw `lastSeen`: the honest horizon recovery names the ledger channel
    // and its `firstSeen` mark, with no remaining problem. Still no check
    // recorded.
    let mut horizon = healing.clone();
    with_problems(&mut horizon, Vec::new());
    let horizon_at = stamp_ms(LEDGER_LAST) + horizon_ms() + 1_000;
    let gap_before = canonical(&engine);
    let batch = observe_view(&mut engine, &horizon, horizon_at, 3_000);
    expect_kinds(
        "the aged-out ledger row recovers over Core's horizon",
        &batch,
        &[InboxKind::Recovered],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let recovered = as_recovered(&batch, 0);
    assert_eq!(
        recovered.reason,
        applications::RecoveryReason::HorizonElapsed
    );
    assert_eq!(recovered.source, applications::OccurrenceSource::Ledger);
    assert_eq!(recovered.occurrence, LEDGER_FIRST);
    assert!(!recovered.remaining_problem, "no ledger remains");
    assert_eq!(recovered.found_at, 3_000);
    assert_eq!(
        child_texts_of(&gap_before)[GAP],
        child_texts_of(&canonical(&engine))[GAP],
        "the view still never moved the gap cursor"
    );

    // The loaded history crosses the SAME file and a genuinely new engine
    // lands exactly there — a REAL RESTART BETWEEN THE FLAPS: flap one is
    // fully closed (offline 1, back-online 2), flap two has not opened.
    let loaded_debug = debug_of(&engine);
    let loaded_bytes = canonical(&engine);
    rewrite(&path, &loaded_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the between-flaps write stays owner-only"
    );
    let mut engine = restart_from_file(
        &path,
        OTHER_CADENCE,
        &loaded_debug,
        &loaded_bytes,
        "the between-flaps restart",
    );
    let root = decode(&canonical(&engine));
    assert_eq!(
        child("approvalsKeys", &root)["lastKnown"]
            .as_array()
            .expect("the known plan key")
            .len(),
        1,
        "exactly plan A's key crossed the between-flaps write"
    );
    assert_eq!(
        child("reachKeys", &root)["offlineEmitted"],
        serde_json::Value::Bool(false),
        "flap one's cleared latch crossed"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(2),
        "the reach counter crossed"
    );
    assert_eq!(
        child("completionKeys", &root)["highest"],
        s(STAMP_2),
        "the advanced completion cursor crossed"
    );
    assert_eq!(
        child("integrityKeys", &root)["lastKnownBadMark"],
        s(MARK_A),
        "the first keyed mark crossed"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::from(base_t + 121_000),
        "the last actual check's stamp crossed"
    );
    assert_eq!(
        child("gapKeys", &root)["effectiveCadenceMs"],
        serde_json::Value::from(CADENCE),
        "the stored cadence crossed, not the constructor's"
    );

    // The LOADED, file-restored engine refuses a backwards actual check as a
    // structured error AFTER every domain step ran on the local draft: the
    // whole engine stays byte-identical, the direct refusal leaves the
    // caller's report exactly equal, and the fact the failed attempt held
    // (plan B) emits on the corrected retry — retention, not silence.
    let mut backwards = horizon.clone();
    with_plans(&mut backwards, vec![a_plan(), b_plan()]);
    let before = debug_of(&engine);
    let before_bytes = canonical(&engine);
    let outcome = try_observe(
        &mut engine,
        &backwards,
        base_t + 120_000,
        3_100,
        ObservationMode::ActualCheck {
            effective_cadence_ms: CADENCE,
        },
    );
    assert!(
        matches!(
            outcome,
            Err(EngineError::Gap(gaps::GapError::ClockWentBack {
                previous_checked_at,
                checked_at,
            })) if previous_checked_at == base_t + 121_000 && checked_at == base_t + 120_000
        ),
        "the structured backwards refusal: {outcome:?}"
    );
    assert_eq!(
        debug_of(&engine),
        before,
        "the backwards refusal changed nothing"
    );
    assert_eq!(
        canonical(&engine),
        before_bytes,
        "the backwards refusal left the canonical bytes exact"
    );
    let batch = check(&mut engine, &backwards, base_t + 182_000, 3_200, CADENCE);
    expect_kinds(
        "the corrected retry emits the fact the failed attempt held",
        &batch,
        &[InboxKind::Approval],
    );
    let added = as_approval(&batch, 0);
    assert_eq!(added.name, B_NAME, "the held plan B");
    assert!(!added.initial);

    // The LOADED restored engine also refuses a zero-cadence actual check
    // after every domain step ran on the local draft: byte-identical, the
    // direct refusal leaves the caller's report exactly equal, and the held
    // episode (a new keyed mark) emits whole on the corrected retry.
    let mut zero = backwards.clone();
    with_backups(&mut zero, failing(MARK_B, true));
    let before = debug_of(&engine);
    let before_bytes = canonical(&engine);
    let outcome = try_observe(
        &mut engine,
        &zero,
        base_t + 183_000,
        3_300,
        ObservationMode::ActualCheck {
            effective_cadence_ms: 0,
        },
    );
    assert!(
        matches!(
            outcome,
            Err(EngineError::Gap(gaps::GapError::InvalidCadence {
                cadence_ms: 0
            }))
        ),
        "the structured zero-cadence refusal: {outcome:?}"
    );
    assert_eq!(
        debug_of(&engine),
        before,
        "the zero-cadence refusal changed nothing"
    );
    assert_eq!(
        canonical(&engine),
        before_bytes,
        "the zero-cadence refusal left the canonical bytes exact"
    );
    let batch = check(&mut engine, &zero, base_t + 183_000, 3_400, CADENCE);
    expect_kinds(
        "the corrected retry emits the held episode",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let failed = as_backup_failed(&batch, 0);
    assert_eq!(failed.occurrences, 2);
    assert!(!failed.initial);
    assert_eq!(failed.since.as_deref(), Some(MARK_B));
    let integrity = as_integrity(&batch, 1);
    assert_eq!(integrity.last_transition, MARK_B, "the new keyed mark");
    assert_eq!(integrity.found_at, 3_400);

    // R5 — the second streak's first distinct bad stays pending and the
    // already-known failing episode never duplicates: nothing fires. The
    // short span is no gap.
    let mut loaded = zero.clone();
    with_reach(&mut loaded, reach_unreachable(refusal_error()));
    let batch = check(&mut engine, &loaded, base_t + 243_000, 4_000, CADENCE);
    expect_empty("the pending bad and the same episode stay silent", &batch);

    // R6 — the second distinct bad confirms the second offline: occurrence
    // 3, and `found_at` 0 is a legitimate exact value riding through.
    let mut confirmed2 = loaded.clone();
    with_reach(&mut confirmed2, reach_unauthorized(refusal_error()));
    let batch = check(&mut engine, &confirmed2, base_t + 301_000, 0, CADENCE);
    expect_kinds("flap two opens", &batch, &[InboxKind::Offline]);
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let offline = as_offline(&batch, 0);
    assert_eq!(offline.occurrences, 3);
    assert_eq!(offline.found_at, 0, "found_at 0 rides through exactly");

    // R7 — the known enabled → disabled flip warns once, at the supplied
    // doubled cadence: the cursor stores the incoming value, never a
    // recomputed one. The offline latch holds: the distinct bad neither
    // duplicates nor confirms, and the pending streak re-arms.
    let mut off = loaded.clone();
    with_reach(&mut off, reach_unauthorized(refusal_error()));
    with_backups(&mut off, disabled_backups());
    let batch = check(&mut engine, &off, base_t + 361_000, 7_000, CADENCE * 2);
    expect_kinds("the disable flip warns", &batch, &[InboxKind::Warn]);
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let warn = as_warn(&batch, 0);
    assert_eq!(warn.kind, InboxKind::Warn);
    assert_eq!(warn.occurrences, 3, "the health counter's third emission");
    assert_eq!(warn.found_at, 7_000);
    let root = decode(&canonical(&engine));
    assert_eq!(
        child("gapKeys", &root)["effectiveCadenceMs"],
        serde_json::Value::from(CADENCE * 2),
        "the supplied cadence is stored, not recomputed"
    );
    assert_eq!(
        child("reachKeys", &root)["offlineEmitted"],
        serde_json::Value::Bool(true),
        "the offline latch holds"
    );
    assert_eq!(
        child("reachKeys", &root)["pendingInitial"],
        serde_json::Value::Bool(false),
        "the pending streak re-armed, not initial"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(3),
        "no duplicate offline"
    );

    // The four historical gap causes through the public capture factories:
    // the protected pause mints the Locked token (Some(true)) into the
    // empty slot, a files app-lock (Some(false)) and an unknown (None) mint
    // nothing, and the first captured cause wins — no other factory's token
    // overwrites it until an actual successful check consumes it.
    assert!(
        captured_cause(&canonical(&engine)).is_null(),
        "precondition: the cause slot is still empty"
    );
    assert!(
        engine.capture_cause(Some(locked())),
        "the protected pause fills the empty slot"
    );
    let after_capture = canonical(&engine);
    assert!(
        !captured_cause(&after_capture).is_null(),
        "the held cause rides the canonical gap keys"
    );
    assert!(
        !engine.capture_cause(Some(gaps::CapturedCause::capture_not_running())),
        "first cause wins over not-running"
    );
    assert!(
        !engine.capture_cause(Some(gaps::CapturedCause::capture_store_refused())),
        "first cause wins over store-refused"
    );
    assert!(
        !engine.capture_cause(Some(gaps::CapturedCause::capture_target_off())),
        "first cause wins over target-off"
    );
    assert!(
        !engine.capture_cause(Some(locked())),
        "first cause wins over a second locked token"
    );
    assert_eq!(
        canonical(&engine),
        after_capture,
        "the refused captures changed nothing"
    );
    assert!(
        gaps::CapturedCause::capture_lock_pause(Some(false)).is_none(),
        "a files app-lock is not a notifier pause: nothing is minted"
    );
    assert!(
        gaps::CapturedCause::capture_lock_pause(None).is_none(),
        "an unknown pause mints nothing: an unknown never guesses"
    );
    assert!(
        !engine.capture_cause(None),
        "capturing nothing fills no slot"
    );
    let held_frame = canonical(&engine);
    assert!(
        !captured_cause(&held_frame).is_null(),
        "the held cause rides the canonical gap keys"
    );
    let held_texts = child_texts_of(&held_frame);
    let before_texts = child_texts_of(&after_capture);
    for (slot, (held_child, before_child)) in held_texts.iter().zip(before_texts.iter()).enumerate()
    {
        if slot == GAP {
            continue;
        }
        assert_eq!(held_child, before_child, "child slot {slot} unchanged");
    }

    // CYCLE ONE — the captured cause crosses the SAME file atomically,
    // staying owner-only.
    let saved_debug = debug_of(&engine);
    let saved_bytes = held_frame.clone();
    rewrite(&path, &saved_bytes);
    assert_eq!(
        read_file(&path),
        saved_bytes,
        "the saved bytes are the frame"
    );
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the cause write stays owner-only");

    // RESTART ONE — a genuinely new engine at a DIFFERENT configured cadence
    // reads the file and is inspected immediately, before any observe: the
    // stored cadence, the captured cause, and the armed-and-latched reach
    // state all survived.
    let mut restarted = restart_from_file(
        &path,
        OTHER_CADENCE,
        &saved_debug,
        &saved_bytes,
        "restart one",
    );
    let root = decode(&canonical(&restarted));
    assert_eq!(
        captured_cause(&canonical(&restarted)),
        s("locked"),
        "the locked cause rode the file as its own tag"
    );
    assert_eq!(
        child("gapKeys", &root)["effectiveCadenceMs"],
        serde_json::Value::from(CADENCE * 2),
        "the stored cadence survived, not the constructor's"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::from(base_t + 361_000),
        "the last actual check's stamp survived"
    );
    assert_eq!(
        child("reachKeys", &root)["pendingInitial"],
        serde_json::Value::Bool(false),
        "the armed pending streak survived"
    );
    assert_eq!(
        child("reachKeys", &root)["offlineEmitted"],
        serde_json::Value::Bool(true),
        "the latched offline state survived"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(3),
        "the occurrence counter survived"
    );

    // The catch-up: an actual check after more than three effective
    // cadences of silence closes the FIRST REAL GAP over the LAST ACTUAL
    // check's bounds with the captured historical reason, at `found_at`
    // u64::MAX. The latched offline state keeps the distinct bad from
    // duplicating.
    let mut catchup = off.clone();
    with_no_problems(&mut catchup);
    let batch = check(
        &mut restarted,
        &catchup,
        base_t + 542_000,
        u64::MAX,
        CADENCE,
    );
    expect_kinds(
        "the long span closes as the typed gap and nothing else",
        &batch,
        &[InboxKind::Gap],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.target(), TARGET);
    assert_eq!(gap.kind(), InboxKind::Gap);
    assert_eq!(gap.gap().from, base_t + 361_000, "the last ACTUAL check");
    assert_eq!(gap.gap().to, base_t + 542_000);
    assert_eq!(gap.gap().reason, GapReason::Locked, "the captured cause");
    assert_eq!(gap.found_at(), u64::MAX, "the extreme found_at rides whole");
    assert!(gap.read(), "a gap row is never unread");
    let consumed = canonical(&restarted);
    let root = decode(&consumed);
    assert!(
        captured_cause(&consumed).is_null(),
        "the successful actual check consumed the held cause"
    );
    assert_eq!(
        child("gapKeys", &root)["lastCheckedAt"],
        serde_json::Value::from(base_t + 542_000),
        "the closing check's exact stamp"
    );
    assert_eq!(
        child("gapKeys", &root)["effectiveCadenceMs"],
        serde_json::Value::from(CADENCE),
        "the catch-up's supplied cadence is stored"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(3),
        "the latched offline kept the bad from duplicating"
    );

    // The CONSUMED state itself crosses the SAME file: persist it, land a
    // genuinely new engine exactly there, and the replayed reading stays
    // exactly silent — the consumption crossed the file, the historic
    // reason never re-fires, and no cause rode along.
    let consumed_debug = debug_of(&restarted);
    rewrite(&path, &consumed);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the consumed write stays owner-only"
    );
    let mut consumed_engine = restart_from_file(
        &path,
        CADENCE,
        &consumed_debug,
        &consumed,
        "the consumed restart",
    );
    let consumed_state = debug_of(&consumed_engine);
    let batch = observe_view(&mut consumed_engine, &catchup, base_t + 542_000, 8_500);
    expect_empty(
        "the replayed reading over the consumed state stays silent",
        &batch,
    );
    assert_eq!(
        debug_of(&consumed_engine),
        consumed_state,
        "the consumed replay changed nothing"
    );
    assert!(
        captured_cause(&canonical(&consumed_engine)).is_null(),
        "the consumed state carried no cause across the file"
    );

    // The slot is empty again: the next factory's token is accepted — the
    // capture cycle restarts after a successful actual check.
    assert!(
        restarted.capture_cause(Some(gaps::CapturedCause::capture_not_running())),
        "the consumed slot accepts the next historical cause"
    );

    // CYCLE TWO — the not-running cause crosses the SAME file, a genuinely
    // new engine lands holding it, and the next catch-up actual check after
    // another three cadences of silence closes the next span as its REAL
    // gap: the second historical reason, actually produced and consumed.
    let saved_debug = debug_of(&restarted);
    let saved_bytes = canonical(&restarted);
    rewrite(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the second cause's write stays owner-only"
    );
    let mut engine_c = restart_from_file(&path, CADENCE, &saved_debug, &saved_bytes, "restart two");
    assert_eq!(
        captured_cause(&canonical(&engine_c)),
        s("not_running"),
        "the not-running cause rode the file as its own tag"
    );
    let batch = check(&mut engine_c, &catchup, base_t + 723_000, u64::MAX, CADENCE);
    expect_kinds(
        "the not-running catch-up closes its real gap and nothing else",
        &batch,
        &[InboxKind::Gap],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.gap().from, base_t + 542_000, "the last ACTUAL check");
    assert_eq!(gap.gap().to, base_t + 723_000);
    assert_eq!(
        gap.gap().reason,
        GapReason::NotRunning,
        "the second historical cause"
    );
    assert!(gap.read(), "a gap row is never unread");
    assert!(
        captured_cause(&canonical(&engine_c)).is_null(),
        "the catch-up consumed the held cause"
    );
    assert!(
        engine_c.capture_cause(Some(gaps::CapturedCause::capture_store_refused())),
        "the emptied slot accepts the store-refused cause"
    );

    // CYCLE THREE — the store-refused cause rides its own restore and its
    // own catch-up closes its own real gap.
    let saved_debug = debug_of(&engine_c);
    let saved_bytes = canonical(&engine_c);
    rewrite(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the third cause's write stays owner-only"
    );
    let mut engine_f = restart_from_file(
        &path,
        OTHER_CADENCE,
        &saved_debug,
        &saved_bytes,
        "restart three",
    );
    assert_eq!(
        captured_cause(&canonical(&engine_f)),
        s("store_refused"),
        "the store-refused cause rode the file as its own tag"
    );
    let batch = check(&mut engine_f, &catchup, base_t + 904_000, 5_000, CADENCE);
    expect_kinds(
        "the store-refused catch-up closes its real gap and nothing else",
        &batch,
        &[InboxKind::Gap],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.gap().from, base_t + 723_000, "the last ACTUAL check");
    assert_eq!(gap.gap().to, base_t + 904_000);
    assert_eq!(
        gap.gap().reason,
        GapReason::StoreRefused,
        "the third historical cause"
    );
    assert_eq!(gap.found_at(), 5_000);
    assert!(gap.read());
    assert!(
        captured_cause(&canonical(&engine_f)).is_null(),
        "the catch-up consumed the held cause"
    );
    assert!(
        engine_f.capture_cause(Some(gaps::CapturedCause::capture_target_off())),
        "the emptied slot accepts the target-off cause"
    );

    // CYCLE FOUR — the target-off cause rides its own restore and its own
    // catch-up closes its own real gap: ALL FOUR historical causes have now
    // crossed the file and closed real typed gaps after a restore.
    let saved_debug = debug_of(&engine_f);
    let saved_bytes = canonical(&engine_f);
    rewrite(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the fourth cause's write stays owner-only"
    );
    let mut engine_g =
        restart_from_file(&path, CADENCE, &saved_debug, &saved_bytes, "restart four");
    assert_eq!(
        captured_cause(&canonical(&engine_g)),
        s("target_off"),
        "the target-off cause rode the file as its own tag"
    );
    let batch = check(&mut engine_g, &catchup, base_t + 1_085_000, 6_000, CADENCE);
    expect_kinds(
        "the target-off catch-up closes its real gap and nothing else",
        &batch,
        &[InboxKind::Gap],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let gap = as_gap(&batch, 0);
    assert_eq!(gap.gap().from, base_t + 904_000, "the last ACTUAL check");
    assert_eq!(gap.gap().to, base_t + 1_085_000);
    assert_eq!(
        gap.gap().reason,
        GapReason::TargetOff,
        "the fourth historical cause"
    );
    assert_eq!(gap.found_at(), 6_000);
    assert!(gap.read());
    assert!(
        captured_cause(&canonical(&engine_g)).is_null(),
        "the catch-up consumed the held cause"
    );

    // Flap two closes on a reached provided view — still after the restart
    // that sits between the flaps: the real return clears the latch and
    // confirms the fourth reach occurrence.
    let mut healing2 = catchup.clone();
    with_reach(&mut healing2, ClusterReach::Reached);
    with_backups(&mut healing2, working(STAMP_2));
    let batch = observe_view(&mut engine_g, &healing2, base_t + 1_086_000, 8_000);
    expect_kinds("flap two closes", &batch, &[InboxKind::BackOnline]);
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let online = as_back_online(&batch, 0);
    assert_eq!(online.occurrences, 4);
    assert_eq!(online.source, inputs::ReachKind::Reached);

    // The final state replaces the file atomically, staying owner-only.
    let saved_debug = debug_of(&engine_g);
    let saved_bytes = canonical(&engine_g);
    rewrite(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the atomic rewrite stays owner-only"
    );
    assert_eq!(
        read_file(&path),
        saved_bytes,
        "the file carries the new state"
    );

    // RESTART FIVE — a genuinely new engine lands exactly at the state
    // after all four cause cycles and the closed flap: the latch is
    // cleared, the counter is 4, both plan keys, the completion cursor and
    // the known health knowledge all crossed the file, and no cause is
    // held.
    let mut engine_h =
        restart_from_file(&path, CADENCE, &saved_debug, &saved_bytes, "restart five");
    let root = decode(&canonical(&engine_h));
    assert_eq!(
        child("reachKeys", &root)["offlineEmitted"],
        serde_json::Value::Bool(false),
        "the real return cleared the latch across the file"
    );
    assert_eq!(
        child("reachKeys", &root)["occurrences"],
        serde_json::Value::from(4),
        "the counter crossed the file"
    );
    assert_eq!(
        child("reachKeys", &root)["pendingInitial"],
        serde_json::Value::Null,
        "no pending streak after a reached return"
    );
    assert_eq!(
        child("completionKeys", &root)["highest"],
        s(STAMP_2),
        "the completion cursor crossed the file"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownFailing"],
        serde_json::Value::Bool(false),
        "the known-false health knowledge crossed the file"
    );
    let approvals = child("approvalsKeys", &root)["lastKnown"]
        .as_array()
        .expect("the known plan keys")
        .to_vec();
    assert_eq!(approvals.len(), 2, "both plan keys survived");
    assert_eq!(
        approvals[0]["namespace"],
        s(A_NS),
        "the raw plan A key survived whole"
    );
    assert_eq!(
        approvals[1]["namespace"],
        s(B_NS),
        "the raw plan B key survived whole"
    );
    assert!(
        captured_cause(&canonical(&engine_h)).is_null(),
        "no cause is held after the fourth consumption"
    );

    // The unknown stretch: every section unknown in both spellings emits
    // nothing and keeps the whole loaded state byte-identical — the views
    // replay the same reach pair, so no bookkeeping moves either — and the
    // gap cursor never moves. The retained keys ride across the file AND
    // the unknowns.
    let mut unknown1 = healing2.clone();
    plans_not_read(&mut unknown1, refusal_error());
    apps_not_checked(&mut unknown1);
    platform_not_read(&mut unknown1, refusal_error());
    with_backups(&mut unknown1, not_known_backups());
    let state_before = debug_of(&engine_h);
    let gap_before = canonical(&engine_h);
    let batch = observe_view(&mut engine_h, &unknown1, base_t + 1_086_000, 9_000);
    expect_empty("the unknown stretch emits nothing", &batch);
    assert_eq!(
        debug_of(&engine_h),
        state_before,
        "unknown kept every retained key, not a silent rebaseline"
    );
    assert_eq!(
        child_texts_of(&gap_before)[GAP],
        child_texts_of(&canonical(&engine_h))[GAP],
        "the view never moved the gap cursor"
    );
    let mut unknown2 = unknown1.clone();
    plans_not_checked(&mut unknown2);
    apps_not_read(&mut unknown2, refusal_error());
    platform_not_checked(&mut unknown2);
    with_no_backups(&mut unknown2);
    let batch = observe_view(&mut engine_h, &unknown2, base_t + 1_086_000, 9_001);
    expect_empty("the second unknown spelling emits nothing", &batch);
    assert_eq!(
        debug_of(&engine_h),
        state_before,
        "the whole state is still byte-identical"
    );

    // Plans return with exactly the known A and B: retained across the file
    // and the unknowns, so nothing is new and nothing is initial.
    let mut plans_back = unknown2.clone();
    with_plans(&mut plans_back, vec![a_plan(), b_plan()]);
    let batch = observe_view(&mut engine_h, &plans_back, base_t + 1_086_000, 9_002);
    expect_empty("the retained plan keys never re-emit", &batch);
    assert_eq!(debug_of(&engine_h), state_before);

    // R-final check — a NEW failing episode with a NEW keyed mark, at an
    // actual check after the unknown stretch: health occurrence 4, not
    // initial (the known-false knowledge survived the file and the
    // unknowns), and the new integrity mark fires — while every OTHER
    // domain stays silent because its retained keys compare equal. The
    // short span is an honest no gap with no cause held and none invented.
    let mut marked = plans_back.clone();
    with_no_problems(&mut marked);
    with_platform(&mut marked, bad_stack());
    with_backups(&mut marked, failing(MARK_C, true));
    with_reach(&mut marked, ClusterReach::Reached);
    let batch = check(&mut engine_h, &marked, base_t + 1_146_000, 9_003, CADENCE);
    expect_kinds(
        "the retained keys compare equal; only the new marks fire",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    seen.extend(batch.drafts.iter().map(EventDraft::kind));
    let failed = as_backup_failed(&batch, 0);
    assert_eq!(failed.occurrences, 4);
    assert!(
        !failed.initial,
        "the known-false knowledge crossed the file and the unknowns"
    );
    assert_eq!(failed.since.as_deref(), Some(MARK_C));
    let integrity = as_integrity(&batch, 1);
    assert_eq!(integrity.last_transition, MARK_C, "the new keyed mark");
    assert!(
        captured_cause(&canonical(&engine_h)).is_null(),
        "no cause was held and none was invented"
    );

    // The final write carries the marks across the file one more time.
    let saved_debug = debug_of(&engine_h);
    let saved_bytes = canonical(&engine_h);
    rewrite(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the final rewrite stays owner-only"
    );
    assert_eq!(read_file(&path), saved_bytes);

    // RESTART SIX — a genuinely new engine lands exactly there before any
    // observe: the failing knowledge, the newest keyed mark and the stored
    // cadence all crossed the file.
    let mut engine_i = restart_from_file(
        &path,
        OTHER_CADENCE,
        &saved_debug,
        &saved_bytes,
        "restart six",
    );
    let root = decode(&canonical(&engine_i));
    assert!(
        captured_cause(&canonical(&engine_i)).is_null(),
        "no invented cause rode the final write"
    );
    assert_eq!(
        child("healthKeys", &root)["lastKnownFailing"],
        serde_json::Value::Bool(true),
        "the failing knowledge crossed the file"
    );
    assert_eq!(
        child("integrityKeys", &root)["lastKnownBadMark"],
        s(MARK_C),
        "the newest keyed mark crossed the file"
    );
    assert_eq!(
        child("gapKeys", &root)["effectiveCadenceMs"],
        serde_json::Value::from(CADENCE),
        "the stored cadence, not the constructor's"
    );
    assert_eq!(header_target(&canonical(&engine_i)), TARGET);

    // The exact same reading again as a provided view is silent: no replay,
    // no duplicate, no re-baseline — and the state stays byte-identical.
    let state_before = debug_of(&engine_i);
    let batch = observe_view(&mut engine_i, &marked, base_t + 1_146_000, 9_004);
    expect_empty("the replayed reading stays silent", &batch);
    assert_eq!(debug_of(&engine_i), state_before);

    // A foreign-target reading is refused before anything is judged, the
    // direct refusal leaves the caller's report exactly equal, and the
    // refusal changes nothing.
    let outcome = try_observe(
        &mut engine_i,
        &base_with_target(FOREIGN),
        base_t + 1_147_000,
        9_005,
        ObservationMode::ProvidedView,
    );
    assert!(
        matches!(outcome, Err(EngineError::TargetMismatch)),
        "the guard precedes everything: {outcome:?}"
    );
    assert_eq!(debug_of(&engine_i), state_before);

    // The frozen kind set is exactly the thirteen: every kind the story's
    // real producers emitted, collected, is the frozen table — none missing,
    // none extra.
    let frozen: HashSet<InboxKind> = ALL_THIRTEEN.iter().copied().collect();
    assert_eq!(frozen.len(), 13, "the frozen table holds thirteen");
    assert_eq!(seen, frozen, "exactly the thirteen kinds appeared");
}

/// The seeded diagnostic words ride the ACTUAL raw source input — all
/// fields, the structured map entry and the causes, precondition-checked on
/// the input itself — and they reach the real pipeline (they arm the
/// pending streak and confirm the offline fact), while the owned file,
/// written AFTER the seeded inputs, carries the exact key-only root and
/// child schemas and echoes none of the seeded words. A genuinely new
/// engine restarts from that file and consumes the streak; the rewritten
/// file stays equally free of any diagnostic payload.
#[test]
fn seeded_error_words_ride_the_input_but_never_reach_the_file() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_empty(
        "the baseline",
        &check(&mut engine, &base, 1_000, 1_000, CADENCE),
    );

    // The seeded reading: every unknown-carrying slot carries the SAME
    // seeded diagnostic, and the reach is the seeded bad class.
    let mut seeded = base.clone();
    with_reach(&mut seeded, reach_unreachable(seeded_error()));
    plans_not_read(&mut seeded, seeded_error());
    apps_not_read(&mut seeded, seeded_error());

    // Preconditions: the ACTUAL input carries every seeded word — the whole
    // payload, fields map entry and cause included — verbatim.
    let input_echo = format!("{seeded:?}");
    for word in [
        SEEDED_CODE,
        SEEDED_MESSAGE,
        SEEDED_HELP,
        SEEDED_CAUSE,
        SEEDED_FIELD_KEY,
        SEEDED_FIELD_VALUE,
    ] {
        assert!(
            input_echo.contains(word),
            "precondition: the seeded word rides the actual input: {word}"
        );
    }
    match &seeded.reach {
        ClusterReach::Unreachable { error } => assert_eq!(
            error,
            &seeded_error(),
            "precondition: the reach error is the whole seeded payload"
        ),
        other => panic!("a seeded bad reach: {other:?}"),
    }
    match &seeded.plans {
        Section::NotRead { error } => assert_eq!(
            error,
            &seeded_error(),
            "precondition: the section error is the whole seeded payload"
        ),
        other => panic!("a seeded unknown section: {other:?}"),
    }

    // The seeded input drives the real pipeline: the first bad is pending
    // only — an ephemeral fact precondition, proven below on the decoded
    // state.
    let batch = check(&mut engine, &seeded, 61_000, 1_001, CADENCE);
    expect_empty("the seeded first bad stays pending", &batch);

    // The file is written AFTER the seeded inputs: exact schemas, no words.
    let frame = canonical(&engine);
    assert_eq!(
        child("reachKeys", &decode(&frame))["pendingInitial"],
        serde_json::Value::Bool(false),
        "the seeded bad really armed the pending streak (not initial)"
    );
    write_first(&path, &frame);
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");
    let file_bytes = read_file(&path);
    assert_eq!(file_bytes, frame, "the file carries the state");
    assert_declared_shape(&file_bytes, "the seeded file");
    let file_text = String::from_utf8(file_bytes.clone()).expect("utf-8 file");
    for word in [
        SEEDED_CODE,
        SEEDED_MESSAGE,
        SEEDED_HELP,
        SEEDED_CAUSE,
        SEEDED_FIELD_KEY,
        SEEDED_FIELD_VALUE,
    ] {
        assert!(
            !file_text.contains(word),
            "the file echoes no diagnostic payload: {word}"
        );
    }

    // A genuinely new engine restarts from the file and is inspected
    // immediately, before any observe.
    let saved_debug = debug_of(&engine);
    let mut restarted = restart_from_file(
        &path,
        OTHER_CADENCE,
        &saved_debug,
        &frame,
        "the privacy restart",
    );

    // The confirming seeded bad — the OTHER bad class — confirms the real
    // offline fact: the seeds reached the actual producers.
    let mut confirming = base.clone();
    with_reach(&mut confirming, reach_unauthorized(seeded_error()));
    let batch = check(&mut restarted, &confirming, 121_000, 1_002, CADENCE);
    expect_kinds(
        "the seeded streak confirms offline",
        &batch,
        &[InboxKind::Offline],
    );
    let offline = as_offline(&batch, 0);
    assert_eq!(offline.source, inputs::ReachKind::Unauthorized);
    assert_eq!(offline.occurrences, 1);
    assert!(!offline.initial, "the baseline read went before the streak");

    // The consumed state replaces the file atomically and still echoes no
    // seeded word.
    let consumed = canonical(&restarted);
    rewrite(&path, &consumed);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the atomic rewrite stays owner-only"
    );
    let consumed_text = String::from_utf8(read_file(&path)).expect("utf-8 file");
    for word in [
        SEEDED_MESSAGE,
        SEEDED_HELP,
        SEEDED_CAUSE,
        SEEDED_FIELD_VALUE,
    ] {
        assert!(
            !consumed_text.contains(word),
            "the rewritten file echoes no diagnostic payload: {word}"
        );
    }

    // The exact same seeded reading again as a provided view is a private
    // replay: silent, state byte-identical.
    let state_before = debug_of(&restarted);
    let batch = observe_view(&mut restarted, &confirming, 121_000, 1_003);
    expect_empty("the replayed seeded reading stays silent", &batch);
    assert_eq!(debug_of(&restarted), state_before);
}

/// Two engines on two targets isolate each other and the story file: the
/// second engine refuses the first one's whole frame and its readings
/// through the exact guards, keeps its own independent knowledge, and the
/// first engine's file restart lands exactly where the second engine's
/// activity could never touch it.
#[test]
fn a_second_engine_on_another_target_isolates_the_story_file() {
    let dir = owned_dir();
    let path = fixture_path(&dir);

    // Engine one carries a small real story: the baseline, plan A, and a
    // captured historical cause — all to the file.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_empty(
        "the baseline",
        &check(&mut engine, &base, 1_000, 100, CADENCE),
    );
    let mut grown = base.clone();
    with_plans(&mut grown, vec![a_plan()]);
    let batch = check(&mut engine, &grown, 61_000, 101, CADENCE);
    expect_kinds("plan A arrives", &batch, &[InboxKind::Approval]);
    assert!(
        !as_approval(&batch, 0).initial,
        "the baseline made A new, not initial"
    );
    assert!(
        engine.capture_cause(Some(gaps::CapturedCause::capture_store_refused())),
        "the historical cause is captured"
    );
    let saved_debug = debug_of(&engine);
    let saved_bytes = canonical(&engine);
    write_first(&path, &saved_bytes);
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // Engine two, another target: it refuses engine one's whole frame,
    // keeping its own fresh state and the file bytes exactly as they were.
    let mut other = TargetEngine::new(FOREIGN, CADENCE).expect("a positive cadence");
    let other_fresh = canonical(&other);
    let actual = match other.restore_checkpoint(&read_file(&path)) {
        Err(actual) => actual,
        Ok(()) => panic!("the frame of another target must be refused"),
    };
    assert_eq!(
        actual,
        EngineCheckpointError::TargetMismatch,
        "the coded unit actually returned"
    );
    assert_eq!(
        debug_of(&other),
        debug_of(&TargetEngine::new(FOREIGN, CADENCE).expect("a positive cadence")),
        "the refused restore changed nothing"
    );
    assert_eq!(canonical(&other), other_fresh, "the fresh bytes unchanged");
    assert_eq!(read_file(&path), saved_bytes, "the file untouched");

    // Engine two also refuses engine one's readings: the guard precedes
    // everything, on both engines, changing nothing anywhere.
    let outcome = try_observe(
        &mut other,
        &grown,
        62_000,
        102,
        ObservationMode::ProvidedView,
    );
    assert!(
        matches!(outcome, Err(EngineError::TargetMismatch)),
        "the foreign reading is refused: {outcome:?}"
    );
    let outcome = try_observe(
        &mut engine,
        &base_with_target(FOREIGN),
        62_000,
        103,
        ObservationMode::ProvidedView,
    );
    assert!(
        matches!(outcome, Err(EngineError::TargetMismatch)),
        "engine one refuses the foreign reading too: {outcome:?}"
    );
    assert_eq!(canonical(&other), other_fresh);
    assert_eq!(canonical(&engine), saved_bytes);

    // Engine two lives its own independent story on its own renamed
    // fixture: the same plan A is ITS first comparable marker, and its
    // canonical frame differs from engine one's whole frame.
    let mut own = base_with_target(FOREIGN);
    with_plans(&mut own, vec![a_plan()]);
    let batch = check(&mut other, &own, 62_000, 104, CADENCE);
    expect_kinds("engine two's own knowledge", &batch, &[InboxKind::Approval]);
    assert!(
        as_approval(&batch, 0).initial,
        "its own first comparable read"
    );
    assert_ne!(canonical(&other), saved_bytes, "independent states");
    assert_eq!(read_file(&path), saved_bytes, "the file still untouched");

    // Engine one restarts from its own file and lands exactly at its own
    // state — engine two's whole story never reached it.
    let mut restarted = restart_from_file(
        &path,
        OTHER_CADENCE,
        &saved_debug,
        &saved_bytes,
        "the isolation restart",
    );
    assert!(
        !captured_cause(&canonical(&restarted)).is_null(),
        "the captured cause crossed the file"
    );
    let root = decode(&canonical(&restarted));
    let approvals = child("approvalsKeys", &root)["lastKnown"]
        .as_array()
        .expect("the known plan key")
        .to_vec();
    assert_eq!(approvals.len(), 1, "engine one's own key, alone");
    assert_eq!(
        approvals[0]["namespace"],
        s(A_NS),
        "the raw plan key survived whole"
    );
    assert_eq!(
        restarted
            .observe(
                &project_reading(&base_with_target(FOREIGN), 63_000),
                105,
                ObservationMode::ProvidedView,
            )
            .err()
            .map(|error| matches!(error, EngineError::TargetMismatch)),
        Some(true),
        "the restarted engine keeps its own exact target"
    );
}
