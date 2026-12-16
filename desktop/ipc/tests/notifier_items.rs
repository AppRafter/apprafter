// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-783: the item projection, pinned from outside the app crate beside
//! its accepted siblings. Every [`InboxItem`](apprafter_desktop_ipc::InboxItem)
//! here comes out of the real [`items::render_item`] over an actual
//! [`EventDraft`] the diff engine produced — through the scripted reader
//! seam, the real `read_sampled`, the actual [`TargetEngine`] trackers and
//! the pure core fixture reads — never a prebuilt business record and never
//! a hand-written item. The caller context (opaque id, append stamp, read
//! flag, optional historical gap, optional registration) is explicit test
//! fixture data, not a store mint.
//!
//! Seeded credentials are DECLARED SYNTHETIC TEST DATA shaped like real
//! ones (a three-part JWT, a kubeconfig `client_key_data` block, kubectl
//! stderr and UiError surfaces). Every guard first proves the RAW input
//! carries the seed and that the actual producer still returned the
//! relevant typed fact, then inspects the ENTIRE returned item in BOTH
//! whole-value forms — the frozen serialization and the Debug spelling,
//! every field and key — for the seed's absence. Zero events, failed
//! fixtures or absence of output is never a pass, and no synthetic payload
//! is printed on a passing path. Greek and CJK Unicode fixtures carry the
//! cap proofs; no Cyrillic appears anywhere in this file.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::convert::Infallible;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, ProblemApp, PROBLEM_HORIZON_HOURS,
};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{InboxId, InboxItem, InboxKind, NavigationSection};
use serde_json::{json, Value};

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
#[path = "../../src-tauri/src/notifier/items.rs"]
pub mod items;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;
#[path = "../../src-tauri/src/notifier/reader.rs"]
pub mod reader;
#[path = "../../src-tauri/src/notifier/redact.rs"]
pub mod redact;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;
#[path = "../../src-tauri/src/notifier/words.rs"]
pub mod words;

use engine::{EngineBatch, EventDraft, ObservationMode, TargetEngine};
use gaps::{close_gap, CapturedCause, GapFact};
use inputs::project_reading;
use items::{render_item, RenderContext, RenderError};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so the engine, the reading and the scripted reader agree.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, the strict 3× gap threshold.
const CADENCE: u64 = 60_000;

const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// The held problem row's raw `lastTransitionTime`, also the failing
/// backup's `since` mark and the integrity occurrence mark.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// A strictly later last-success instant.
const STAMP_2: &str = "2026-10-16T09:00:00Z";
/// The `Synced` condition's raw mark on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw mark.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";

/// The historical gap span the closer is fed: a real stamp and a span four
/// cadences long (strictly beyond the 3× threshold).
const GAP_FROM: u64 = 1_767_225_600_000;
const GAP_TO: u64 = GAP_FROM + 4 * CADENCE;

/// The caller-owned render context every no-gap render uses: an opaque id,
/// an append stamp deliberately unlike any fact's found_at, and an unread
/// flag — all explicit fixture data.
const CALLER_ID: &str = "inbox-0001";
const CALLER_AT: u64 = 77_700_000_000;

/// A synthetic three-part JWT: token-shaped, declared test data.
const JWT_SEED: &str = "eyJhbGciOiJIUzI1NiJ9.eyJ3aTc4MyI6InNlY3JldCJ9.wi783-secret-payload-tail";
/// The JWT seed's distinctive tail, safe to assert absence of.
const JWT_MARKER: &str = "wi783-secret-payload-tail";
/// A synthetic kubeconfig-shaped credential block: declared test data.
const KUBE_SEED: &str = "users:\n- name: k8s\n  user:\n    client_key_data: \
    wi783kubeconfig-secret-payload-MIIBdGVzdA==";
/// The kubeconfig seed's distinctive marker.
const KUBE_MARKER: &str = "wi783kubeconfig-secret-payload";
/// A long tail placed beyond the 160-scalar head bound.
const OVERLONG_MARKER: &str = "wi783-overlong-tail-secret";
/// A CJK tail placed beyond the 160-scalar head bound.
const CJK_MARKER: &str = "wi783-cjk-marker-secret";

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

/// The frozen nine-field wire shape of the returned item.
const WIRE_KEYS: [&str; 9] = [
    "id", "at", "target", "kind", "title", "body", "read", "section", "afterGap",
];

/// The accepted redactor's whole-input bound: every seeded surface below is
/// asserted finite against it before the producer runs.
const FINITE_INPUT_BOUND: usize = 64 * 1024;

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean for [`TARGET`]). Declared synthetic fixture data.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// The scenario's scripted base: the fixture read with the healthy platform
/// stack and backups enabled and working at [`STAMP_1`] — reached, plans
/// and apps known-empty.
fn scripted_base() -> StatusReport {
    let mut report = fixture_report();
    with_platform(&mut report, healthy_stack());
    with_backups(&mut report, working(STAMP_1));
    report
}

/// A clean synthetic refusal payload for the plain half of a bad pair.
fn plain_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed (forbidden): the app list".into(),
        help: None,
        causes: vec![],
        fields: BTreeMap::new(),
    }
}

/// Scripted input: overwrite the platform section with a known stack.
fn with_platform(report: &mut StatusReport, stack: PlatformStackView) {
    report.platform = Section::Read { value: Some(stack) };
}

/// Scripted input: Core's own summary carries the update candidate.
fn with_upgrade(report: &mut StatusReport, candidate: &str) {
    report.summary.upgrade_available = Some(candidate.to_string());
}

/// Scripted input: overwrite the plans section with actual Core plans.
fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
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

/// Scripted input: overwrite the backups view.
fn with_backups(report: &mut StatusReport, view: BackupsView) {
    report.backups = Some(view);
}

/// Scripted input: override the reach answer.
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

/// The tests' workhorse plan A (a clean classification).
fn a_plan() -> PendingPlan {
    plan(A_NS, A_NAME, A_MARK, "destructive")
}

/// Plan B with the seeded classification: the classification surface.
fn b_plan_seeded(classification: &str) -> PendingPlan {
    plan(A_NS, B_NAME, B_MARK, classification)
}

/// One actual [`HeldReconcile`] with the given raw cause words.
fn held(message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: "ProgressDeadlineExceeded".to_string(),
        message: message.to_string(),
        since: Some(MARK_A.to_string()),
    }
}

/// The tests' held problem row A, with the given raw message words.
fn held_row(message: &str) -> ProblemApp {
    ProblemApp {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        registration: None,
        held: Some(held(message)),
        newest: None,
        ledger_count: 0,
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

/// The healthy stack: `Ready`/`Synced`/`UpgradeAvailable` all quiet, marked.
fn healthy_stack() -> PlatformStackView {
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

/// The bad stack for the pipeline: `Synced` turned bad under Core's own
/// `Negative` polarity and `NodeDiskPressure` turned `True`, neutral words.
fn bad_stack() -> PlatformStackView {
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
            Some(BAD_LTT),
            "FixtureReason",
            "raw words",
        ),
        condition(
            "NodeDiskPressure",
            "True",
            None,
            Some(PRESSURE_LTT),
            "FixtureReason",
            "raw words",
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

/// Only the pressure condition fires: everything else stays as baselined.
fn pressure_stack(pressure_message: &str) -> PlatformStackView {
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
            "NodeDiskPressure",
            "True",
            None,
            Some(PRESSURE_LTT),
            "FixtureReason",
            pressure_message,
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

/// Only the `Synced` condition fires: it turns bad under Core's own
/// `Negative` polarity with the given raw reason, while disk pressure
/// stays quietly `False`.
fn synced_stack(synced_reason: &str) -> PlatformStackView {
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
            Some(BAD_LTT),
            synced_reason,
            "raw words",
        ),
        condition(
            "NodeDiskPressure",
            "False",
            None,
            Some(PRESSURE_LTT),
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

/// The known disabled view: the enabled flag is authoritative.
fn disabled_backups() -> BackupsView {
    BackupsView {
        enabled: false,
        health: None,
        retention: None,
    }
}

/// A token from declared protected-pause history, not proof of a real hook.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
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

/// The scripted reader: hands back exactly its declared report.
struct ScriptedReader {
    report: Box<StatusReport>,
}

impl reader::ClusterReader for ScriptedReader {
    type Error = Infallible;

    fn read(&mut self, _target: &str, _at: u64) -> Result<StatusReport, Infallible> {
        Ok((*self.report).clone())
    }
}

/// One full pipeline step: the scripted reader and clock through the real
/// `read_sampled` (exactly one clock sample, the report stamped with that
/// same instant and moved through unmodified), then `project_reading`,
/// then the actual engine as one actual check.
fn check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> EngineBatch {
    let mut clock = ScriptedClock {
        instant: checked_at,
        samples: 0,
    };
    let mut scripted = ScriptedReader {
        report: Box::new(report.clone()),
    };
    let sampled = reader::read_sampled(&mut scripted, &mut clock, TARGET)
        .expect("the scripted reader answers for its target");
    assert_eq!(clock.samples, 1, "exactly one clock sample per attempt");
    assert_eq!(sampled.checked_at, checked_at, "the sampled instant");
    assert_eq!(
        &sampled.report, report,
        "the source report moved through unmodified"
    );
    engine
        .observe(
            &project_reading(&sampled.report, sampled.checked_at),
            found_at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
}

// ── Batch inspection helpers ────────────────────────────────────────────

/// Asserts the batch carries exactly `expected`, in order.
fn expect_kinds(why: &str, batch: &EngineBatch, expected: &[InboxKind]) {
    let kinds: Vec<InboxKind> = batch.drafts.iter().map(EventDraft::kind).collect();
    assert_eq!(kinds, expected, "{why}");
}

/// The one draft of the given kind, cloned out of the pipeline's drafts.
fn one_of(drafts: &[EventDraft], kind: InboxKind) -> EventDraft {
    let matches: Vec<&EventDraft> = drafts.iter().filter(|d| d.kind() == kind).collect();
    assert_eq!(matches.len(), 1, "exactly one draft of the kind");
    matches[0].clone()
}

/// The fact's actual target, delegated test-side exactly as the renderer
/// must — never a found_at or a date.
fn fact_target(draft: &EventDraft) -> String {
    match draft {
        EventDraft::Approval(fact) => fact.target.clone(),
        EventDraft::Degraded(fact) => fact.target.clone(),
        EventDraft::Recovered(fact) => fact.target.clone(),
        EventDraft::Platform(platform::PlatformFact::Condition(fact)) => fact.target.clone(),
        EventDraft::Platform(platform::PlatformFact::Update(fact)) => fact.target.clone(),
        EventDraft::Offline(fact) => fact.target.clone(),
        EventDraft::BackOnline(fact) => fact.target.clone(),
        EventDraft::BackupFailed(fact) => fact.target.clone(),
        EventDraft::Warn(fact) => fact.target.clone(),
        EventDraft::Backup(fact) => fact.target.clone(),
        EventDraft::IntegrityFailed(fact) => fact.target.clone(),
        EventDraft::Gap(fact) => fact.target().to_string(),
    }
}

/// The canonical words for the draft, delegated to the accepted words
/// helpers exactly as the renderer must — the delegate proof's own oracle.
fn fact_words(draft: &EventDraft, registration: Option<&AppRegistration>) -> (String, String) {
    let words = match draft {
        EventDraft::Approval(fact) => words::approval_words(fact),
        EventDraft::Degraded(fact) => words::degraded_words(fact),
        EventDraft::Recovered(fact) => words::recovered_words(fact, registration),
        EventDraft::Platform(platform::PlatformFact::Condition(fact)) => {
            words::condition_words(fact)
        }
        EventDraft::Platform(platform::PlatformFact::Update(fact)) => words::update_words(fact),
        EventDraft::Offline(fact) => words::offline_words(fact),
        EventDraft::BackOnline(fact) => words::back_online_words(fact),
        EventDraft::BackupFailed(fact) => words::backup_failed_words(fact),
        EventDraft::Warn(fact) => words::warn_words(fact),
        EventDraft::Backup(fact) => words::completion_words(fact),
        EventDraft::IntegrityFailed(fact) => words::integrity_failed_words(fact),
        EventDraft::Gap(fact) => words::gap_words(fact),
    };
    (words.title, words.body)
}

/// The frozen section map, test-side, to pin the renderer's own map.
fn expected_section(kind: InboxKind) -> NavigationSection {
    match kind {
        InboxKind::Approval => NavigationSection::Approvals,
        InboxKind::Degraded | InboxKind::Recovered => NavigationSection::Apps,
        InboxKind::Platform | InboxKind::Update => NavigationSection::Platform,
        InboxKind::Backup
        | InboxKind::BackupFailed
        | InboxKind::IntegrityFailed
        | InboxKind::Warn => NavigationSection::Backups,
        InboxKind::Offline | InboxKind::BackOnline | InboxKind::Pressure | InboxKind::Gap => {
            NavigationSection::Overview
        }
    }
}

// ── Render helpers ──────────────────────────────────────────────────────

/// The explicit caller-owned context, exactly as a later inbox caller would
/// hold it: an opaque id, an append stamp, a read flag, an optional
/// historical gap and an optional render-only registration.
fn context<'a>(
    id: &str,
    at: u64,
    read: bool,
    after_gap: Option<&'a GapFact>,
    registration: Option<&'a AppRegistration>,
) -> RenderContext<'a> {
    RenderContext {
        id: InboxId(id.to_string()),
        at,
        read,
        after_gap,
        registration,
    }
}

/// The plain render: the caller's fixture context, no gap, no registration.
fn render(draft: &EventDraft, at: u64, read: bool, id: &str) -> InboxItem {
    render_item(draft, &context(id, at, read, None, None))
        .expect("a same-world context always renders")
}

/// Asserts the returned item serializes to exactly the frozen nine keys.
fn assert_nine_wire_keys(item: &InboxItem) {
    let value = serde_json::to_value(item).expect("the frozen InboxItem serializes");
    let keys: BTreeSet<&str> = value
        .as_object()
        .expect("a struct serializes to an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, WIRE_KEYS.into_iter().collect::<BTreeSet<&str>>());
}

/// The B94 whole-item inspection: BOTH whole-value forms — the frozen
/// serialization and the Debug spelling — plus every string-bearing field
/// individually, must nowhere carry any seed. Static messages only: the
/// synthetic payload is never spelled out on any path.
fn assert_item_clean(item: &InboxItem, seeds: &[&str]) {
    let serialized = serde_json::to_string(item).expect("the frozen InboxItem serializes");
    let debug = format!("{item:?}");
    for seed in seeds {
        assert!(
            !serialized.contains(seed),
            "serialized item carries seed material"
        );
        assert!(!debug.contains(seed), "Debug item carries seed material");
        assert!(
            !item.id.0.contains(seed),
            "the caller id carries seed material"
        );
        assert!(
            !item.target.contains(seed),
            "the target carries seed material"
        );
        assert!(
            !item.title.contains(seed),
            "the title carries seed material"
        );
        assert!(!item.body.contains(seed), "the body carries seed material");
    }
}

/// The finite-input precondition every seeded surface asserts first.
fn assert_finite(raw: &str) {
    assert!(
        raw.len() < FINITE_INPUT_BOUND,
        "the seeded input stays within the accepted redactor's finite bound"
    );
}

// ── The all-thirteen pipeline through the actual engine ─────────────────

/// One engine, one target, every reading an actual [`StatusReport`] through
/// the scripted seam. Collects exactly one draft per frozen kind — thirteen
/// in all — and asserts each batch's group order on the way.
pub(crate) fn pipeline() -> Vec<EventDraft> {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let mut drafts = Vec::new();
    let base = scripted_base();

    // R0 — the first reached read baselines every component silently; the
    // first ever check is the gap baseline, never a gap from epoch zero.
    let batch = check(&mut engine, &base, 1_000, 1_000);
    expect_kinds("the first reached read baselines silently", &batch, &[]);

    // R1 — plan A appears, app A degrades, Synced turns bad, disk pressure
    // turns True and Core provides the candidate.
    let mut changed = base.clone();
    with_plans(&mut changed, vec![a_plan()]);
    with_problems(&mut changed, vec![held_row("rollout stuck")]);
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
    drafts.extend(batch.drafts);

    // R1b — the same reading again: no component duplicates its facts.
    let batch = check(&mut engine, &changed, 62_000, 2_001);
    expect_kinds("the same reading never duplicates", &batch, &[]);

    // R2 — the backup verdict fails with the weekly check true.
    let mut failing_read = changed.clone();
    with_backups(&mut failing_read, failing("RunnerOOMKilled", MARK_A, true));
    let batch = check(&mut engine, &failing_read, 121_000, 3_000);
    expect_kinds(
        "the failing verdict emits health then integrity",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    drafts.extend(batch.drafts);

    // R3 — the first distinct bad reach stays pending.
    let mut down = failing_read.clone();
    with_reach(
        &mut down,
        ClusterReach::Unreachable {
            error: plain_error(),
        },
    );
    let batch = check(&mut engine, &down, 181_000, 4_000);
    expect_kinds("the first bad is pending only", &batch, &[]);

    // R4 — the second distinct bad confirms Offline.
    let mut downed = down.clone();
    with_reach(
        &mut downed,
        ClusterReach::Unauthorized {
            error: plain_error(),
        },
    );
    let batch = check(&mut engine, &downed, 241_000, 5_000);
    expect_kinds(
        "the second bad confirms offline",
        &batch,
        &[InboxKind::Offline],
    );
    drafts.extend(batch.drafts);

    // R5 — reached again, apps actually cleared, a strictly newer success.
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
    drafts.extend(batch.drafts);

    // R6 — the enabled -> disabled flip warns once; found_at 0 is exact.
    let mut off = healing.clone();
    with_backups(&mut off, disabled_backups());
    let batch = check(&mut engine, &off, 361_000, 0);
    expect_kinds("the disable flip warns", &batch, &[InboxKind::Warn]);
    drafts.extend(batch.drafts);

    // R9 — after a declared protected pause, the long-silence check closes
    // the typed gap over the last ACTUAL check's bounds.
    assert!(engine.capture_cause(Some(locked())));
    let batch = check(&mut engine, &off, 542_000, u64::MAX);
    expect_kinds(
        "the long span closes as a typed gap",
        &batch,
        &[InboxKind::Gap],
    );
    drafts.extend(batch.drafts);

    let seen: HashSet<InboxKind> = drafts.iter().map(EventDraft::kind).collect();
    assert_eq!(drafts.len(), 13, "one draft per kind");
    assert_eq!(seen.len(), 13, "all thirteen kinds are distinct");
    assert_eq!(
        seen,
        ALL_THIRTEEN.iter().copied().collect::<HashSet<_>>(),
        "exactly the frozen thirteen kinds"
    );
    drafts
}

// ── The frozen wire shape over all thirteen kinds ───────────────────────

/// Every kind renders into the frozen nine-field item: the exact key set,
/// the fact's own target, the caller's id/at/read verbatim, the canonical
/// words delegate, the frozen section map (exhaustively, one kind each),
/// and a null `afterGap` without a gap context. The warn fact's found_at 0
/// and the gap fact's found_at `u64::MAX` ride the FACTS, never the items'
/// `at`. The source report and every draft stay untouched.
#[test]
fn all_thirteen_kinds_render_the_frozen_wire_shape() {
    let drafts = pipeline();
    let mut seen: HashSet<InboxKind> = HashSet::new();
    for draft in &drafts {
        let before = format!("{draft:?}");
        let item = render(draft, CALLER_AT, false, CALLER_ID);
        assert_eq!(
            format!("{draft:?}"),
            before,
            "render left the draft untouched"
        );
        assert_eq!(item.kind, draft.kind(), "the frozen kind, delegated");
        assert_eq!(item.target, fact_target(draft), "the fact's actual target");
        assert_eq!(
            item.target, TARGET,
            "every pipeline fact answers for the target"
        );
        let (title, body) = fact_words(draft, None);
        assert_eq!(
            item.title, title,
            "the title delegates to the accepted words"
        );
        assert_eq!(item.body, body, "the body delegates to the accepted words");
        assert_eq!(
            item.id,
            InboxId(CALLER_ID.to_string()),
            "the caller's opaque id"
        );
        assert_eq!(
            item.at, CALLER_AT,
            "the caller's append stamp, not a found_at"
        );
        // The caller asked for unread: every row carries it, except the gap
        // row, which the accepted semantics always keep read (B39).
        let expected_read = item.kind == InboxKind::Gap;
        assert_eq!(
            item.read, expected_read,
            "the caller's unread state carried"
        );
        assert_eq!(
            item.section,
            expected_section(item.kind),
            "the frozen section map"
        );
        assert_nine_wire_keys(&item);
        let value = serde_json::to_value(&item).expect("the frozen InboxItem serializes");
        assert_eq!(
            value.get("afterGap"),
            Some(&Value::Null),
            "no gap: present null"
        );
        assert_eq!(value["kind"], serde_json::to_value(item.kind).unwrap());
        assert_eq!(
            value["section"],
            serde_json::to_value(item.section).unwrap()
        );
        seen.insert(item.kind);
    }
    assert_eq!(seen.len(), 13, "every frozen kind rendered");
    assert_eq!(
        seen,
        ALL_THIRTEEN.iter().copied().collect::<HashSet<_>>(),
        "exactly the thirteen kinds were rendered"
    );
    // The facts keep their extreme found_at values while the items carry
    // only the caller's stamp — the two are independent.
    let warn = one_of(&drafts, InboxKind::Warn);
    let EventDraft::Warn(fact) = &warn else {
        panic!("a warn draft");
    };
    assert_eq!(
        fact.found_at, 0,
        "the caller's extreme found_at rode the fact"
    );
    let gap = one_of(&drafts, InboxKind::Gap);
    let EventDraft::Gap(fact) = &gap else {
        panic!("a gap draft");
    };
    assert_eq!(
        fact.found_at(),
        u64::MAX,
        "the extreme found_at rode the fact"
    );
    let rendered_warn = render(&warn, u64::MAX, false, CALLER_ID);
    assert_eq!(
        rendered_warn.at,
        u64::MAX,
        "the caller's stamp, not the fact's"
    );
}

/// The caller context is preserved exactly at its extremes: `at` `0` and
/// `u64::MAX`, id string bytes of any shape (Greek, CJK), and the read
/// flag both ways on non-gap rows — with title, target, kind and body
/// identical across the extremes. A gap row alone is always read (B39).
#[test]
fn caller_id_at_and_read_are_preserved_at_their_extremes() {
    let drafts = pipeline();
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let gap = one_of(&drafts, InboxKind::Gap);

    let zero = render(&degraded, 0, false, "inbox-α-0000");
    assert_eq!(zero.at, 0, "an explicit 0 append stamp rides verbatim");
    assert_eq!(
        zero.id,
        InboxId("inbox-α-0000".to_string()),
        "id bytes verbatim"
    );
    assert!(!zero.read, "the caller's unread state carried");
    let max = render(&degraded, u64::MAX, true, "收件箱-MAX");
    assert_eq!(
        max.at,
        u64::MAX,
        "an explicit MAX append stamp rides verbatim"
    );
    assert_eq!(
        max.id,
        InboxId("收件箱-MAX".to_string()),
        "id bytes verbatim"
    );
    assert!(max.read, "the caller's read state carried");
    assert_eq!(
        zero.title, max.title,
        "the words never depend on the caller's at"
    );
    assert_eq!(
        zero.body, max.body,
        "the words never depend on the caller's at"
    );
    assert_eq!(
        zero.target, max.target,
        "the target never depends on the caller's at"
    );
    assert_eq!(
        zero.kind, max.kind,
        "the kind never depends on the caller's at"
    );

    // A gap row is always read, whatever the caller asked (B39).
    let item = render(&gap, 0, false, "inbox-gap");
    assert!(item.read, "a gap row is never created unread");
    assert_eq!(item.at, 0, "the caller's stamp still rides verbatim");
    let item = render(&gap, u64::MAX, true, "inbox-gap");
    assert!(item.read, "a gap row is always read");
    assert_eq!(item.at, u64::MAX, "the caller's stamp rides verbatim");
}

// ── Historical gap contexts ─────────────────────────────────────────────

/// All four historical gap reasons, each an actual [`GapFact`] from the
/// accepted closer: a non-gap row copies the historical [`CheckGap`] whole
/// and appends the Rust found-after words as its own line; a row whose
/// words named no body carries the found-after line AS the body; titles
/// stay the row's own words.
#[test]
fn all_four_gap_reasons_append_the_historical_found_after_words() {
    let drafts = pipeline();
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let back_online = one_of(&drafts, InboxKind::BackOnline);
    let cases = [
        (
            CapturedCause::capture_lock_pause(Some(true))
                .expect("a protected pause mints the token"),
            "locked",
            "found after AppRafter was locked",
        ),
        (
            CapturedCause::capture_not_running(),
            "not_running",
            "found after AppRafter was not running",
        ),
        (
            CapturedCause::capture_store_refused(),
            "store_refused",
            "found after the target store could not be used",
        ),
        (
            CapturedCause::capture_target_off(),
            "target_off",
            "found after notifications were off for fixture-prod",
        ),
    ];
    for (cause, tag, line) in cases {
        let gap = close_gap(TARGET, Some(GAP_FROM), GAP_TO, CADENCE, Some(cause), 9_999)
            .expect("the qualified span closes")
            .expect("into a gap fact");
        assert_eq!(gap.target(), TARGET);

        // The degraded row has words; the found-after line is appended.
        let (title, body) = fact_words(&degraded, None);
        let item = render_item(
            &degraded,
            &context(CALLER_ID, 5_000, false, Some(&gap), None),
        )
        .expect("a same-target gap context renders");
        assert_eq!(
            item.body,
            format!("{body}\n{line}"),
            "the appended line: {line}"
        );
        assert_eq!(item.title, title, "the title stays the row's own words");
        assert_eq!(
            item.after_gap,
            Some(*gap.gap()),
            "the historical span copied whole"
        );
        assert_eq!(gap.gap().from, GAP_FROM);
        assert_eq!(gap.gap().to, GAP_TO);
        assert!(
            !item.read,
            "a non-gap row carries the caller's unread state"
        );
        assert_nine_wire_keys(&item);
        let value = serde_json::to_value(&item).expect("the frozen InboxItem serializes");
        assert_eq!(
            value["afterGap"],
            json!({"from": GAP_FROM, "to": GAP_TO, "reason": tag}),
            "the historical span, verbatim on the wire"
        );

        // The back-online row names no body; the line IS the body.
        let item = render_item(
            &back_online,
            &context(CALLER_ID, 5_000, true, Some(&gap), None),
        )
        .expect("a same-target gap context renders");
        assert_eq!(item.body, line, "the whole body: {line}");
        assert_eq!(
            item.after_gap,
            Some(*gap.gap()),
            "the historical span copied whole"
        );
        assert!(item.read, "the caller's read state carried");
    }
}

/// A gap row never shows a found-after of itself: its own span and captured
/// reason are the words, `after_gap` stays null even with a same-target
/// historical context offered, and `read` is forced true.
#[test]
fn a_gap_row_shows_only_its_own_gap_and_is_always_read() {
    let drafts = pipeline();
    let gap_draft = one_of(&drafts, InboxKind::Gap);
    let EventDraft::Gap(own) = &gap_draft else {
        panic!("a gap draft");
    };
    assert_eq!(own.target(), TARGET);
    assert!(own.read(), "the accepted gap semantics: always read");
    let historical = close_gap(
        TARGET,
        Some(GAP_FROM),
        GAP_TO,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        9_999,
    )
    .expect("the qualified span closes")
    .expect("into a gap fact");

    let item = render_item(
        &gap_draft,
        &context(CALLER_ID, CALLER_AT, false, Some(&historical), None),
    )
    .expect("a same-target context renders");
    let (title, body) = fact_words(&gap_draft, None);
    assert_eq!(item.title, title, "the gap row's own words");
    assert_eq!(item.body, body, "the gap row's own body");
    assert!(item.read, "read is forced true, context asked false or not");
    assert_eq!(item.after_gap, None, "no redundant found-after-self");
    let value = serde_json::to_value(&item).expect("the frozen InboxItem serializes");
    assert_eq!(
        value.get("afterGap"),
        Some(&Value::Null),
        "the key stays present null"
    );
    let item = render_item(
        &gap_draft,
        &context(CALLER_ID, CALLER_AT, true, Some(&historical), None),
    )
    .expect("a same-target context renders");
    assert!(item.read, "read is true");
    assert_eq!(item.after_gap, None, "still no found-after-self");
}

/// A gap context answering for another target refuses the WHOLE render with
/// the unit-coded error — no names, no raw echo, no partial item — and the
/// fresh inputs are exactly unchanged afterwards.
#[test]
fn a_cross_target_gap_context_refuses_without_a_partial_item() {
    let drafts = pipeline();
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let gap_draft = one_of(&drafts, InboxKind::Gap);
    let cross = close_gap(
        "other-cluster",
        Some(GAP_FROM),
        GAP_TO,
        CADENCE,
        Some(locked()),
        1,
    )
    .expect("the qualified span closes")
    .expect("into a gap fact");
    assert_eq!(cross.target(), "other-cluster");

    let cross_before = cross.clone();
    let degraded_before = format!("{degraded:?}");
    let error = render_item(
        &degraded,
        &context(CALLER_ID, 5_000, false, Some(&cross), None),
    )
    .expect_err("a cross-target gap context refuses");
    assert_eq!(
        error,
        RenderError::GapTargetMismatch,
        "the unit-coded refusal"
    );
    assert_eq!(
        format!("{degraded:?}"),
        degraded_before,
        "the draft is untouched"
    );
    assert_eq!(cross, cross_before, "the gap fact is untouched");

    let gap_before = format!("{gap_draft:?}");
    let error = render_item(
        &gap_draft,
        &context(CALLER_ID, 5_000, false, Some(&cross), None),
    )
    .expect_err("the gap row refuses a foreign gap context too");
    assert_eq!(
        error,
        RenderError::GapTargetMismatch,
        "the unit-coded refusal"
    );
    assert_eq!(
        format!("{gap_draft:?}"),
        gap_before,
        "the draft is untouched"
    );
    assert_eq!(cross, cross_before, "the gap fact is untouched");
}

// ── B94 seeded output guards ────────────────────────────────────────────

/// A pressure condition whose message carries the given seed still produces
/// the real typed fact through the actual platform tracker, and the whole
/// returned item — serialization, Debug, every field — carries no trace of
/// the seed: the body is exactly the accepted redactor's head.
fn seeded_pressure_run(seed_message: &str, marker: &str) -> InboxItem {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    assert!(
        seed_message.contains(marker),
        "the raw input carries the seed"
    );
    assert_finite(seed_message);
    let mut changed = base.clone();
    with_platform(&mut changed, pressure_stack(seed_message));
    let mut batch = check(&mut engine, &changed, 61_000, 2_000);
    expect_kinds(
        "the pressure condition still fires",
        &batch,
        &[InboxKind::Pressure],
    );
    let EventDraft::Platform(platform::PlatformFact::Condition(fact)) =
        batch.drafts.pop().expect("the draft")
    else {
        panic!("a condition draft");
    };
    assert_eq!(
        fact.kind,
        InboxKind::Pressure,
        "the typed fact, still produced"
    );
    assert!(
        fact.message.contains(seed_message),
        "the producer carries the raw words whole"
    );
    let draft = EventDraft::Platform(platform::PlatformFact::Condition(fact));
    let item = render(&draft, CALLER_AT, false, CALLER_ID);
    assert_eq!(item.kind, InboxKind::Pressure);
    assert_eq!(item.title, "Disk pressure on fixture-prod");
    assert_eq!(
        item.body,
        format!("reason: {}", redact::message_head(seed_message)),
        "the body is the accepted redactor's head"
    );
    assert_item_clean(&item, &[marker]);
    item
}

/// A `Synced` condition whose reason carries the given seed still produces
/// the Platform fact, and the whole returned item carries no trace of the
/// seed: the body is exactly the accepted redactor's head.
fn seeded_synced_reason_run(seed_reason: &str, marker: &str) -> InboxItem {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    assert!(
        seed_reason.contains(marker),
        "the raw input carries the seed"
    );
    assert_finite(seed_reason);
    let mut changed = base.clone();
    with_platform(&mut changed, synced_stack(seed_reason));
    let mut batch = check(&mut engine, &changed, 61_000, 2_000);
    expect_kinds(
        "the unhealthy condition still fires",
        &batch,
        &[InboxKind::Platform],
    );
    let EventDraft::Platform(platform::PlatformFact::Condition(fact)) =
        batch.drafts.pop().expect("the draft")
    else {
        panic!("a condition draft");
    };
    assert_eq!(
        fact.kind,
        InboxKind::Platform,
        "the typed fact, still produced"
    );
    assert!(
        fact.reason.contains(seed_reason),
        "the producer carries the raw words whole"
    );
    let draft = EventDraft::Platform(platform::PlatformFact::Condition(fact));
    let item = render(&draft, CALLER_AT, false, CALLER_ID);
    assert_eq!(item.kind, InboxKind::Platform);
    assert_eq!(item.title, "fixture-prod: Synced is not healthy");
    assert_eq!(
        item.body,
        format!("reason: {}", redact::message_head(seed_reason)),
        "the body is the accepted redactor's head"
    );
    assert_item_clean(&item, &[marker]);
    item
}

/// A held problem row whose message carries the given seed still degrades
/// through the actual apps tracker; the typed fact keeps the raw words.
fn seeded_degraded_fact(seed_message: &str) -> applications::DegradedFact {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    let mut changed = base.clone();
    with_problems(&mut changed, vec![held_row(seed_message)]);
    let mut batch = check(&mut engine, &changed, 61_000, 2_000);
    expect_kinds(
        "the held row still degrades",
        &batch,
        &[InboxKind::Degraded],
    );
    let EventDraft::Degraded(fact) = batch.drafts.pop().expect("the draft") else {
        panic!("a degraded draft");
    };
    assert!(
        fact.message.contains(seed_message),
        "the producer carries the raw problem words whole"
    );
    fact
}

/// Two distinct bad reads with the given seeded UiErrors still confirm a
/// REAL offline through the actual reach tracker — never a manufactured
/// fact — and the first bad read alone stays pending.
fn offline_from_two_bad_reads(first: UiError, second: UiError) -> reach::OfflineFact {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    let mut down = base.clone();
    with_reach(&mut down, ClusterReach::Unreachable { error: first });
    let batch = check(&mut engine, &down, 181_000, 4_000);
    expect_kinds("the first bad read stays pending", &batch, &[]);
    let mut downed = down.clone();
    with_reach(&mut downed, ClusterReach::Unauthorized { error: second });
    let mut batch = check(&mut engine, &downed, 241_000, 5_000);
    expect_kinds(
        "the second distinct bad read confirms offline",
        &batch,
        &[InboxKind::Offline],
    );
    let EventDraft::Offline(fact) = batch.drafts.pop().expect("the draft") else {
        panic!("an offline draft");
    };
    fact
}

/// Token- and kubeconfig-shaped seeds in the condition message surface:
/// each seeded independently, the producer still answers, nothing leaks.
#[test]
fn seeded_condition_message_stays_whole_in_the_fact_and_gone_from_the_item() {
    let jwt = seeded_pressure_run(JWT_SEED, JWT_MARKER);
    assert_eq!(
        jwt.body, "reason: [redacted]",
        "the whole token is one marker"
    );
    assert_nine_wire_keys(&jwt);
    let kube = seeded_pressure_run(KUBE_SEED, KUBE_MARKER);
    assert!(kube.body.contains("[redacted]"), "the value is redacted");
    assert_nine_wire_keys(&kube);
    // Neither seed leaks into the other run's item either.
    assert_item_clean(&jwt, &[KUBE_MARKER]);
    assert_item_clean(&kube, &[JWT_MARKER]);
    assert!(
        KUBE_SEED.contains(KUBE_MARKER),
        "the kubeconfig seed is kubeconfig-shaped"
    );
}
/// Token- and kubeconfig-shaped seeds in the condition reason surface,
/// each seeded independently: the fact stays, the item is clean.
#[test]
fn seeded_condition_reason_stays_whole_in_the_fact_and_gone_from_the_item() {
    let jwt = seeded_synced_reason_run(JWT_SEED, JWT_MARKER);
    assert_nine_wire_keys(&jwt);
    let kube = seeded_synced_reason_run(KUBE_SEED, KUBE_MARKER);
    assert_nine_wire_keys(&kube);
    assert_item_clean(&jwt, &[KUBE_MARKER]);
    assert_item_clean(&kube, &[JWT_MARKER]);
}

/// Token- and kubeconfig-shaped seeds in the problem-message surface: the
/// degraded fact keeps the raw words, the rendered body redacts them, and
/// no field anywhere carries the payload.
#[test]
fn seeded_problem_message_stays_whole_in_the_fact_and_gone_from_the_item() {
    let raw = format!("held {JWT_SEED}");
    assert!(raw.contains(JWT_MARKER), "the raw input carries the seed");
    assert_finite(&raw);
    let fact = seeded_degraded_fact(&raw);
    let before = format!("{fact:?}");
    let draft = EventDraft::Degraded(fact.clone());
    let item = render(&draft, CALLER_AT, false, CALLER_ID);
    assert_eq!(
        format!("{fact:?}"),
        before,
        "render left the fact untouched"
    );
    assert_eq!(item.title, "shop/shop-1 reports a problem on fixture-prod");
    assert_eq!(
        item.body, "reason: ProgressDeadlineExceeded: held [redacted]",
        "the reason rides, the payload does not"
    );
    assert_item_clean(&item, &[JWT_MARKER]);

    let raw = format!("held {KUBE_SEED}");
    assert!(raw.contains(KUBE_MARKER), "the raw input carries the seed");
    assert_finite(&raw);
    let fact = seeded_degraded_fact(&raw);
    let item = render(&EventDraft::Degraded(fact), CALLER_AT, false, CALLER_ID);
    // The accepted finite grammar consumes the sensitive bare value to the
    // end of input and replaces it; the fact's own reason words and the
    // structural words stay, per the accepted words-leaf precedent.
    assert_eq!(
        item.body,
        format!(
            "reason: {}",
            redact::message_head(&format!("ProgressDeadlineExceeded: held {KUBE_SEED}"))
        ),
        "the body is the accepted redactor's head over the whole fragment"
    );
    assert!(
        item.body.contains("[redacted]"),
        "the kubeconfig value is redacted in the body"
    );
    assert_item_clean(&item, &[KUBE_MARKER, JWT_MARKER]);
}

/// In-cap and beyond-160 seeded heads on the problem-message surface:
/// whole-input redaction first, then the exact 160-Unicode-scalar cap —
/// ASCII and Greek/CJK alike — with the beyond-bound tail dropped.
#[test]
fn problem_message_heads_are_capped_at_160_unicode_scalars_after_whole_redaction() {
    // Beyond the cap, ASCII: long plain padding no credential shape can
    // claim, with the seed tail past the scalar bound. Whole-input
    // redaction runs first; the cap then cuts the tail exactly.
    let raw = format!("{}tail {OVERLONG_MARKER}", "word ".repeat(41));
    assert!(
        raw.contains(OVERLONG_MARKER),
        "the raw input carries the seed"
    );
    assert_finite(&raw);
    let fact = seeded_degraded_fact(&raw);
    let item = render(&EventDraft::Degraded(fact), CALLER_AT, false, CALLER_ID);
    assert!(
        item.body.starts_with("reason: ProgressDeadlineExceeded: "),
        "the head keeps the reason prefix"
    );
    assert_eq!(
        item.body.chars().count(),
        "reason: ".chars().count() + 160,
        "the head is capped at exactly 160 scalars after the whole input"
    );
    assert!(
        !item.body.contains(OVERLONG_MARKER),
        "the beyond-bound tail is dropped"
    );
    assert_item_clean(&item, &[OVERLONG_MARKER]);

    // Beyond the cap, Unicode: 200 Greek scalars plus a CJK tail. A byte
    // cap would cut differently; the scalar count proves the semantics.
    let raw = format!("{}{}", "π".repeat(200), CJK_MARKER);
    assert!(raw.contains(CJK_MARKER), "the raw input carries the seed");
    assert_finite(&raw);
    let fact = seeded_degraded_fact(&raw);
    let item = render(&EventDraft::Degraded(fact), CALLER_AT, false, CALLER_ID);
    assert_eq!(
        item.body.chars().count(),
        "reason: ".chars().count() + 160,
        "the cap counts Unicode scalars, not bytes"
    );
    assert!(
        item.body.contains('π'),
        "the Greek head content survived the cap"
    );
    assert!(
        !item.body.contains(CJK_MARKER),
        "the beyond-bound tail is dropped"
    );
    assert_item_clean(&item, &[CJK_MARKER]);

    // In cap: a short seeded head is redacted whole within the bound.
    let raw = format!("held {JWT_SEED}");
    assert!(raw.contains(JWT_MARKER), "the raw input carries the seed");
    assert_finite(&raw);
    let fact = seeded_degraded_fact(&raw);
    let item = render(&EventDraft::Degraded(fact), CALLER_AT, false, CALLER_ID);
    assert_eq!(
        item.body, "reason: ProgressDeadlineExceeded: held [redacted]",
        "the in-cap seed is redacted whole"
    );
    assert_item_clean(&item, &[JWT_MARKER]);
}

/// The kubectl/cluster-error stderr surface: token- and kubeconfig-shaped
/// seeds in the raw UiErrors of two DISTINCT bad reads still confirm a real
/// offline through the actual tracker, and the item names only the class.
#[test]
fn seeded_stderr_payloads_still_produce_a_real_offline_and_suppress_everywhere() {
    let first_message = format!("kubectl get plans stderr: {JWT_SEED}");
    assert!(
        first_message.contains(JWT_MARKER),
        "the raw stderr carries the seed"
    );
    assert_finite(&first_message);
    let first = UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: first_message,
        help: None,
        causes: vec![],
        fields: BTreeMap::new(),
    };
    let second_message = format!("kubeconfig parse failed: {KUBE_SEED}");
    assert!(
        second_message.contains(KUBE_MARKER),
        "the raw stderr carries the seed"
    );
    assert_finite(&second_message);
    let second = UiError {
        code: Some("apprafter::cluster::unauthorized".into()),
        message: second_message,
        help: None,
        causes: vec![],
        fields: BTreeMap::new(),
    };
    let fact = offline_from_two_bad_reads(first, second);
    assert_eq!(
        fact.source,
        inputs::ReachKind::Unauthorized,
        "the confirming class"
    );
    assert_eq!(fact.occurrences, 1, "the real occurrence counter");
    assert_eq!(fact.target, TARGET);
    let item = render(&EventDraft::Offline(fact), CALLER_AT, false, CALLER_ID);
    assert_eq!(item.kind, InboxKind::Offline);
    assert_eq!(item.title, "fixture-prod became unreachable");
    assert_eq!(
        item.body, "the cluster API refused access",
        "the words name the class, never the diagnostic"
    );
    assert_item_clean(&item, &[JWT_MARKER, KUBE_MARKER]);
    assert_nine_wire_keys(&item);
}

/// The negative UiError sources — code, help, causes and the fields map —
/// each seeded independently with finite preconditions: the actual
/// two-distinct-bad-read producer still confirms offline and the item
/// carries no trace of any of them.
#[test]
fn seeded_negative_error_sources_still_produce_offline_and_suppress_everywhere() {
    fn run(seeded: impl FnOnce() -> (UiError, String), marker: &str) -> InboxItem {
        let (first, field) = seeded();
        assert!(
            field.contains(marker),
            "the raw negative source carries the seed"
        );
        assert_finite(&field);
        let fact = offline_from_two_bad_reads(first, plain_error());
        assert_eq!(
            fact.source,
            inputs::ReachKind::Unauthorized,
            "the producer still confirmed offline"
        );
        let item = render(&EventDraft::Offline(fact), CALLER_AT, false, CALLER_ID);
        assert_eq!(item.body, "the cluster API refused access");
        assert_item_clean(&item, &[marker]);
        item
    }
    let code = run(
        || {
            let field = format!("apprafter::stderr::{JWT_MARKER}");
            let error = UiError {
                code: Some(field.clone()),
                ..plain_error()
            };
            (error, field)
        },
        JWT_MARKER,
    );
    assert_nine_wire_keys(&code);
    let help = run(
        || {
            let field = format!("rotate the {KUBE_MARKER} credential");
            let error = UiError {
                help: Some(field.clone()),
                ..plain_error()
            };
            (error, field)
        },
        KUBE_MARKER,
    );
    assert_nine_wire_keys(&help);
    let causes = run(
        || {
            let field = format!("underlying {JWT_MARKER} failure");
            let error = UiError {
                causes: vec![field.clone()],
                ..plain_error()
            };
            (error, field)
        },
        JWT_MARKER,
    );
    assert_nine_wire_keys(&causes);
    let fields = run(
        || {
            let field = format!("kubectl: {JWT_MARKER}");
            let mut map = BTreeMap::new();
            map.insert("stderr".to_string(), Value::String(field.clone()));
            let error = UiError {
                fields: map,
                ..plain_error()
            };
            (error, field)
        },
        JWT_MARKER,
    );
    assert_nine_wire_keys(&fields);
}

/// The remaining reachable reason and classification surfaces — the update
/// candidate, the plan classification and the failing-backup reason (with
/// the integrity occurrence) — each keep their typed fact whole while the
/// rendered items stay clean.
#[test]
fn seeded_candidate_classification_and_backup_reason_surfaces_stay_suppressed() {
    // The update candidate rides Core's summary; the fact keeps it, the
    // title redacts it.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    assert!(
        JWT_SEED.contains(JWT_MARKER),
        "the raw input carries the seed"
    );
    let mut changed = base.clone();
    with_upgrade(&mut changed, JWT_SEED);
    let mut batch = check(&mut engine, &changed, 61_000, 2_000);
    expect_kinds("the candidate still arrives", &batch, &[InboxKind::Update]);
    let EventDraft::Platform(platform::PlatformFact::Update(fact)) =
        batch.drafts.pop().expect("the draft")
    else {
        panic!("an update draft");
    };
    assert!(
        fact.candidate.contains(JWT_MARKER),
        "the fact keeps the raw candidate"
    );
    let item = render(
        &EventDraft::Platform(platform::PlatformFact::Update(fact)),
        CALLER_AT,
        false,
        CALLER_ID,
    );
    assert_eq!(
        item.title,
        "Platform [redacted] is available on fixture-prod"
    );
    assert_eq!(item.body, "", "the approved pattern names no body");
    assert_item_clean(&item, &[JWT_MARKER]);

    // The plan classification: the approval fact keeps it, the body
    // redacts it.
    let mut tracker = approvals::ApprovalTracker::new(TARGET);
    let first = tracker
        .observe(&project_reading(&base, 1_000), 1_000)
        .expect("the reading answers for the tracker's own target");
    assert!(
        first.found.is_empty(),
        "the known-empty baseline emits nothing"
    );
    let mut with_b = base.clone();
    with_plans(&mut with_b, vec![a_plan(), b_plan_seeded(KUBE_SEED)]);
    assert!(
        KUBE_SEED.contains(KUBE_MARKER),
        "the raw input carries the seed"
    );
    let second = tracker
        .observe(&project_reading(&with_b, 61_000), 2_000)
        .expect("the reading answers for the tracker's own target");
    let last = second.found.last().expect("plan B is newly introduced");
    assert!(!last.initial, "the baseline made B a non-initial fact");
    assert!(
        last.classification
            .as_deref()
            .is_some_and(|c| c.contains(KUBE_MARKER)),
        "the fact keeps the raw classification"
    );
    let item = render(
        &EventDraft::Approval(last.clone()),
        CALLER_AT,
        false,
        CALLER_ID,
    );
    assert_eq!(item.kind, InboxKind::Approval);
    assert_eq!(item.section, NavigationSection::Approvals);
    assert_eq!(
        item.body,
        format!("shop/shop-2 · {}", redact::message_head(KUBE_SEED)),
        "the identity rides, the classification is the accepted head"
    );
    assert!(
        item.body.contains("[redacted]"),
        "the classification value is redacted"
    );
    assert_item_clean(&item, &[KUBE_MARKER, JWT_MARKER]);

    // The failing-backup reason and the integrity occurrence from one
    // seeded verdict: both facts stay, both items stay clean.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    expect_kinds(
        "the baseline stays quiet",
        &check(&mut engine, &base, 1_000, 1_000),
        &[],
    );
    let raw = format!("RunnerOOMKilled: {JWT_SEED}");
    assert!(raw.contains(JWT_MARKER), "the raw input carries the seed");
    assert_finite(&raw);
    let mut failing_read = base.clone();
    with_backups(&mut failing_read, failing(&raw, MARK_A, true));
    let batch = check(&mut engine, &failing_read, 61_000, 3_000);
    expect_kinds(
        "the seeded verdict still emits health then integrity",
        &batch,
        &[InboxKind::BackupFailed, InboxKind::IntegrityFailed],
    );
    let EventDraft::BackupFailed(failed) = batch.drafts[0].clone() else {
        panic!("a backup-failed draft");
    };
    assert!(
        failed.reason.contains(JWT_MARKER),
        "the fact keeps the raw reason"
    );
    let item = render(
        &EventDraft::BackupFailed(failed),
        CALLER_AT,
        false,
        CALLER_ID,
    );
    assert_eq!(item.title, "Backups are failing on fixture-prod");
    assert_eq!(
        item.body, "reason: RunnerOOMKilled: [redacted]",
        "the reason label rides, the whole seeded token does not"
    );
    assert_item_clean(&item, &[JWT_MARKER]);
    let EventDraft::IntegrityFailed(integrity) = batch.drafts[1].clone() else {
        panic!("an integrity draft");
    };
    assert!(
        integrity.reason.contains(JWT_MARKER),
        "the fact keeps the raw reason"
    );
    let item = render(
        &EventDraft::IntegrityFailed(integrity),
        CALLER_AT,
        false,
        CALLER_ID,
    );
    assert_eq!(item.title, "A backup check failed on fixture-prod");
    assert_eq!(item.body, "", "the approved pattern names the title only");
    assert_item_clean(&item, &[JWT_MARKER]);
    // The completion stamp surface is producer-gated to parseable stamps,
    // so seeded shapes there cannot produce a fact at all — it is not
    // claimed as a redaction surface (the words tests pin its redaction).
}

/// The pure B100 approval notice over ACTUAL tracker batches: quiet on the
/// initial-only and zero-eligible batches, and on the eligible one it
/// carries only the target and the count — no plan, namespace,
/// classification or seeded payload anywhere in its Debug spelling. No
/// second ending path exists: the notice stays words' batch-only helper.
#[test]
fn the_approval_notice_stays_quiet_and_payload_free_over_actual_batches() {
    let mut tracker = approvals::ApprovalTracker::new(TARGET);
    let base = scripted_base();
    let mut seeded = base.clone();
    with_plans(&mut seeded, vec![a_plan()]);
    let mut seeded_more = seeded.clone();
    with_plans(&mut seeded_more, vec![a_plan(), b_plan_seeded(KUBE_SEED)]);

    // First comparable read: initial facts only — quiet, and zero
    // eligible.
    let initial = tracker
        .observe(&project_reading(&seeded, 1_000), 1_000)
        .expect("the reading answers for the tracker's own target");
    assert!(
        initial.found.iter().all(|found| found.initial),
        "the first comparable read marks its facts initial"
    );
    assert!(
        words::approval_notice(&initial).is_none(),
        "initial facts never notify"
    );

    // The eligible read: one non-initial fact with the seeded
    // classification.
    let eligible = tracker
        .observe(&project_reading(&seeded_more, 61_000), 2_000)
        .expect("the reading answers for the tracker's own target");
    assert_eq!(eligible.found.len(), 1, "only plan B is news");
    let notice = words::approval_notice(&eligible).expect("one eligible fact notifies");
    assert_eq!(notice.target, TARGET, "only the batch's own target");
    assert_eq!(notice.eligible, 1, "the eligible count");
    assert_eq!(notice.title, "Approval needed", "the fixed title");
    assert_eq!(
        notice.body, "fixture-prod: 1 change waits for your approval",
        "the body names the target and the count alone"
    );
    let debug = format!("{notice:?}");
    for secret in [
        JWT_MARKER,
        KUBE_MARKER,
        JWT_SEED,
        "shop",
        "shop-2",
        "destructive",
    ] {
        assert!(
            !debug.contains(secret),
            "the notice carries only the target and the count"
        );
    }

    // The identical read again: nothing newly introduced — zero eligible,
    // quiet.
    let again = tracker
        .observe(&project_reading(&seeded_more, 121_000), 3_000)
        .expect("the reading answers for the tracker's own target");
    assert!(again.found.is_empty(), "a repeated read introduces nothing");
    assert!(
        words::approval_notice(&again).is_none(),
        "zero eligible is quiet"
    );
}

// ── Registration display and projection purity ──────────────────────────

/// The context's registration is recovery display only: the recovered row
/// uses it for the display name, the fallback is the CR identity, and a
/// degraded row keeps its own join untouched by the context.
#[test]
fn the_context_registration_is_recovery_display_only() {
    let drafts = pipeline();
    let recovered = one_of(&drafts, InboxKind::Recovered);
    let registration = AppRegistration {
        application: Some("shop-app".to_string()),
        environment: Some("prod".to_string()),
    };
    let item = render_item(
        &recovered,
        &context(CALLER_ID, CALLER_AT, false, None, Some(&registration)),
    )
    .expect("a same-world context renders");
    assert_eq!(item.title, "shop-app (prod) recovered on fixture-prod");
    let item = render(&recovered, CALLER_AT, false, CALLER_ID);
    assert_eq!(item.title, "shop/shop-1 recovered on fixture-prod");
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let item = render_item(
        &degraded,
        &context(CALLER_ID, CALLER_AT, false, None, Some(&registration)),
    )
    .expect("a same-world context renders");
    assert_eq!(
        item.title, "shop/shop-1 reports a problem on fixture-prod",
        "the degraded row keeps its own join"
    );
}

/// The words stay the accepted helpers' output for every kind and the
/// projection never mutates: source report Eq, draft Debug and gap-fact
/// equality unchanged across renders.
#[test]
fn the_projection_is_pure_over_its_accepted_inputs() {
    let drafts = pipeline();
    for draft in &drafts {
        let before = format!("{draft:?}");
        let item = render(draft, CALLER_AT, true, CALLER_ID);
        let (title, body) = fact_words(draft, None);
        assert_eq!(item.title, title, "the accepted words helper's title");
        assert_eq!(item.body, body, "the accepted words helper's body");
        assert_eq!(format!("{draft:?}"), before, "the draft is untouched");
    }
    // A gap fact is Eq and untouched by a render that used it.
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let gap = close_gap(
        TARGET,
        Some(GAP_FROM),
        GAP_TO,
        CADENCE,
        Some(CapturedCause::capture_store_refused()),
        9_999,
    )
    .expect("the qualified span closes")
    .expect("into a gap fact");
    let before = gap.clone();
    let item = render_item(
        &degraded,
        &context(CALLER_ID, 5_000, false, Some(&gap), None),
    )
    .expect("a same-target gap context renders");
    assert_eq!(gap, before, "the gap fact is untouched");
    assert_eq!(
        item.after_gap,
        Some(*before.gap()),
        "the copied span equals the source"
    );
}
