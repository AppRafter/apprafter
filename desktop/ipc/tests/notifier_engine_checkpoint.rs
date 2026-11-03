// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-781: the whole-engine checkpoint envelope, pinned from outside the app
//! crate beside its actual siblings like [`notifier_reach_gap_checkpoint`].
//! The test file mounts every real notifier module by path — `applications`,
//! `approvals`, `backup_completion`, `backup_health`, `backup_integrity`,
//! `gaps`, `inputs`, `platform`, `reach` and the new `engine` — so the
//! engine's `super::` siblings are the very modules compiled here, and the
//! inherent [`TargetEngine::checkpoint`]/[`TargetEngine::restore_checkpoint`]
//! pair is driven on the actual eight pure components.
//!
//! Pinned rules: the private V1 root carries exactly ten required named
//! keys — `version`, `target` and the eight children's checkpoint byte
//! texts as opaque JSON strings — embedding each child's original inner
//! text (duplicate fields included) verbatim for its own strict restore,
//! never pre-parsed or re-encoded. Every refusal — root or child — is a
//! coded unit that leaves the whole engine and its canonical bytes
//! untouched, even after earlier drafts restored. GLOBAL freshness, not
//! per-child freshness, gates adoption: a cause-carrying engine refuses
//! another domain's new history that every child alone would accept, a
//! globally fresh engine adopts the whole candidate, and a live engine
//! accepts only its identically decoded full state back (field order, row
//! order, spacing and escapes aside). The atomic proof includes the case
//! the identical-others controls cannot give: a FRESH receiver, a candidate
//! whose other children are VALID LOADED history differing from the fresh
//! state, and the bad child late in restore order — the first children
//! really adopt into the discarded draft, and the whole receiver stays
//! Debug- and byte-identical. Every raw duplicate and unknown-field
//! fixture — the unknown KEYS themselves seeded, token-shaped and
//! kubeconfig-shaped, carrying a synthetic payload — stays valid JSON by
//! construction, so a refusal proves duplicate-key and unknown-field
//! strictness and never mere wrong syntax, and the coded unit actually
//! returned echoes neither the seeded key nor the payload. The restart proof is a genuinely new engine reading
//! one owned owner-only fixture file under the git-ignored `desktop/target`,
//! inspected immediately before any observe, its stored cause consumed by a
//! real actual check into genuinely new bytes, the consumed state rewritten
//! atomically owner-only. Every input is declared scripted test data
//! projected through the real pipeline; no store, filesystem outside the
//! owned fixture, clock, thread, OS notification, mutant or native adapter
//! is involved anywhere.

use std::path::Path;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::PendingPlan;
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{AppRollup, HeldReconcile, ProblemApp, PROBLEM_HORIZON_HOURS};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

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

use engine::{EngineBatch, EngineCheckpointError, EventDraft, ObservationMode, TargetEngine};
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
/// A foreign target no component of this engine ever serves.
const FOREIGN: &str = "wi775-elsewhere";

/// Synthetic unknown-key names, token-shaped and kubeconfig-shaped, plus a
/// synthetic payload seeded into otherwise-valid fixtures: the coded
/// refusals must echo neither the key nor the payload. Declared test data
/// only — no generic credential rule is claimed or proven.
const SEEDED_TOKEN_KEY: &str = "token";
const SEEDED_KUBECONFIG_KEY: &str = "kubeconfig";
const SEEDED_PAYLOAD: &str = "wi775 synthetic secret payload";

/// Plan A's identity pieces (namespace, name, raw creation mark).
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

/// The held problem row's raw `lastTransitionTime` — also the failing
/// backup's `since` mark and the integrity occurrence mark.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// The `Synced` condition's raw `lastTransitionTime` on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw `lastTransitionTime`.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";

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

/// The envelope slot of the children named by the live-engine cases.
const APPROVALS: usize = 0;
const REACH: usize = 3;
const GAP: usize = 7;

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean). Declared synthetic fixture data.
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
        fields: Default::default(),
    }
}

/// Scripted reach: the read never answered — a confirmed bad observation.
fn unreachable_reach() -> ClusterReach {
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

/// Scripted override: set the report's reach to exactly the given class.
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
        value: apprafter_core::migration::PendingPlans { plans },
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

/// Scripted input: overwrite the backups view.
fn with_backups(report: &mut StatusReport, view: BackupsView) {
    report.backups = Some(view);
}

/// The scenario's scripted base: the fixture read with the synthetic
/// healthy platform stack and backups enabled and working at `STAMP_1`.
fn scripted_base() -> StatusReport {
    let mut report = fixture_report();
    with_platform(&mut report, healthy_stack());
    with_backups(&mut report, working(STAMP_1));
    report
}

/// The loaded combined reading: plans A and B, a held app row, the bad
/// platform stack, Core's candidate, and the failing backup verdict.
fn combined_report() -> StatusReport {
    let mut report = scripted_base();
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    with_problems(&mut report, vec![held_row_a()]);
    with_platform(&mut report, bad_stack());
    with_upgrade(&mut report, UPGRADE);
    with_backups(&mut report, failing(MARK_A, true));
    report
}

// ── The real engine seam, scripted (no reader, no clock) ────────────────

/// An actual check: the projected reading recorded as real gap bookkeeping.
/// The source report is asserted exactly equal after the call, so the
/// projection can never be shown to have normalized the caller's facts.
fn check(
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
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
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

/// Asserts the batch carries exactly `expected`, in order.
fn expect_kinds(why: &str, batch: &EngineBatch, expected: &[InboxKind]) {
    let kinds: Vec<InboxKind> = batch.drafts.iter().map(EventDraft::kind).collect();
    assert_eq!(kinds, expected, "{why}: {batch:?}");
}

/// Asserts the batch is empty — no fact, no duplicate, no stand-in.
fn expect_empty(why: &str, batch: &EngineBatch) {
    expect_kinds(why, batch, &[]);
}

/// A token from declared protected-pause history, not proof of a real hook
/// or capture time: the factory trusts its supplied predicate.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

/// The representative combined engine: the baseline check, the combined
/// reading as a first bad pending, the confirming bad (offline fact 1),
/// then the captured cause — all eight components carrying history.
fn loaded_engine() -> TargetEngine {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = scripted_base();
    expect_empty("the baseline", &check(&mut engine, &base, 1_000, 10));
    let mut pending = combined_report();
    with_reach(&mut pending, unreachable_reach());
    expect_kinds(
        "the combined reading emits in the documented group order",
        &check(&mut engine, &pending, 61_000, 11),
        &[
            InboxKind::Approval,
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
            InboxKind::BackupFailed,
            InboxKind::IntegrityFailed,
        ],
    );
    let mut downed = pending.clone();
    with_reach(&mut downed, unauthorized_reach());
    expect_kinds(
        "the confirming bad emits offline",
        &check(&mut engine, &downed, 121_000, 12),
        &[InboxKind::Offline],
    );
    assert!(
        engine.capture_cause(Some(locked())),
        "the pause cause fills the emptied slot after the checks"
    );
    engine
}

// ── Canonical state inspection ──────────────────────────────────────────

/// The engine's whole canonical frame: header plus all eight child texts.
fn canonical(engine: &TargetEngine) -> Vec<u8> {
    engine.checkpoint().expect("a valid engine export")
}

/// The engine's full state as one Debug text, for immediate unchanged-state
/// asserts before any read can normalize loaded state.
fn debug_of(engine: &TargetEngine) -> String {
    format!("{engine:?}")
}

/// Every refused restore must keep the whole state and the canonical bytes
/// exactly as they were, and the coded unit ACTUALLY returned — never the
/// expected stand-in — must echo nothing: not the target, not the fixture
/// marks, and neither seeded unknown key nor the synthetic payload.
fn reject_unchanged(
    engine: &mut TargetEngine,
    bytes: &[u8],
    expected: EngineCheckpointError,
    why: &str,
) {
    let state = debug_of(engine);
    let keys = canonical(engine);
    let actual = match engine.restore_checkpoint(bytes) {
        Err(actual) => actual,
        Ok(()) => panic!("{why}: the restore adopted bytes it must refuse"),
    };
    assert_eq!(actual, expected, "{why}");
    assert_eq!(debug_of(engine), state, "{why}");
    assert_eq!(canonical(engine), keys, "{why}");
    let echoed = format!("{actual:?}");
    assert!(
        !echoed.contains(TARGET)
            && !echoed.contains("wi775")
            && !echoed.contains(SEEDED_TOKEN_KEY)
            && !echoed.contains(SEEDED_KUBECONFIG_KEY)
            && !echoed.contains(SEEDED_PAYLOAD),
        "{why}: the coded unit echoes: {echoed}"
    );
}

// ── Frame and child-text fixture builders (declared / own exports) ──────

/// The eight children's own canonical texts as opaque strings.
struct ChildTexts {
    approvals: String,
    apps: String,
    platform: String,
    reach: String,
    health: String,
    completion: String,
    integrity: String,
    gap: String,
}

/// A child export's opaque text: always valid UTF-8 JSON.
fn child_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("a utf-8 child text")
}

/// The fresh state of all eight children, each from its own canonical
/// export — the only texts fixture construction may start from.
fn fresh_children() -> ChildTexts {
    let gap = gaps::GapCursor::new(TARGET, CADENCE).expect("a positive cadence");
    ChildTexts {
        approvals: child_text(
            approvals::ApprovalTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        apps: child_text(
            applications::AppTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        platform: child_text(
            platform::PlatformTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        reach: child_text(
            reach::ReachTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        health: child_text(
            backup_health::BackupHealthTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        completion: child_text(
            backup_completion::BackupCompletionTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        integrity: child_text(
            backup_integrity::BackupIntegrityTracker::new(TARGET)
                .checkpoint()
                .expect("a valid fresh export"),
        ),
        gap: child_text(gap.checkpoint().expect("a valid fresh export")),
    }
}

/// The eight child texts of an OWN canonical frame, extracted for fixture
/// construction only — never an incoming frame.
fn child_texts_of(frame: &[u8]) -> ChildTexts {
    let root: serde_json::Value = serde_json::from_slice(frame).expect("an own canonical frame");
    let text = |key: &str| {
        root[key]
            .as_str()
            .expect("an opaque child text")
            .to_string()
    };
    ChildTexts {
        approvals: text("approvalsKeys"),
        apps: text("appsKeys"),
        platform: text("platformKeys"),
        reach: text("reachKeys"),
        health: text("healthKeys"),
        completion: text("completionKeys"),
        integrity: text("integrityKeys"),
        gap: text("gapKeys"),
    }
}

/// The eight slots as borrowed texts, in restore order.
fn slots(c: &ChildTexts) -> [&str; 8] {
    [
        &c.approvals,
        &c.apps,
        &c.platform,
        &c.reach,
        &c.health,
        &c.completion,
        &c.integrity,
        &c.gap,
    ]
}

/// Escapes a child text into the JSON string value that carries it opaquely.
fn json_text(inner: &str) -> String {
    // Serialize a STRING, never parse or normalize its JSON contents.
    serde_json::to_string(inner).expect("a JSON string value")
}

/// The declared envelope: ten required keys, the children embedded as
/// escaped JSON strings, no codec help.
fn declared_root(target: &str, children: [&str; 8]) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":{},"approvalsKeys":{},"appsKeys":{},"platformKeys":{},"reachKeys":{},"healthKeys":{},"completionKeys":{},"integrityKeys":{},"gapKeys":{}}}"#,
        json_text(target),
        json_text(children[0]),
        json_text(children[1]),
        json_text(children[2]),
        json_text(children[3]),
        json_text(children[4]),
        json_text(children[5]),
        json_text(children[6]),
        json_text(children[7]),
    )
    .into_bytes()
}

/// One `"name":value` root fragment with a raw JSON value.
fn fragment(name: &str, value: &str) -> String {
    format!("\"{name}\":{value}")
}

/// The ten canonical root fragments, in export order.
fn root_fragments(c: &ChildTexts) -> Vec<String> {
    vec![
        fragment("version", "1"),
        fragment("target", &json_text(TARGET)),
        fragment("approvalsKeys", &json_text(&c.approvals)),
        fragment("appsKeys", &json_text(&c.apps)),
        fragment("platformKeys", &json_text(&c.platform)),
        fragment("reachKeys", &json_text(&c.reach)),
        fragment("healthKeys", &json_text(&c.health)),
        fragment("completionKeys", &json_text(&c.completion)),
        fragment("integrityKeys", &json_text(&c.integrity)),
        fragment("gapKeys", &json_text(&c.gap)),
    ]
}

/// Joins fragments into a root object's bytes.
fn root_from(fragments: &[String]) -> Vec<u8> {
    format!("{{{}}}", fragments.join(",")).into_bytes()
}

/// A root with one child slot swapped for `text`.
fn root_swapping(base: &ChildTexts, slot: usize, text: &str) -> Vec<u8> {
    let mut children = slots(base);
    children[slot] = text;
    declared_root(TARGET, children)
}

/// Duplicates a top-level key with a separately encoded known value at the
/// end of an otherwise valid child text: corruption a `serde_json::Value`
/// round-trip would silently hide, present verbatim in the raw text while
/// every nested brace stays intact and the text stays valid JSON.
fn with_duplicate_key(text: &str, key: &str, value: &str) -> String {
    let trimmed = text.strip_suffix('}').expect("the closing brace");
    let encoded = serde_json::to_string(value).expect("a JSON string value");
    format!("{trimmed},\"{key}\":{encoded}}}")
}

/// Appends one unknown `"key":value` field to an otherwise valid child
/// text before its one closing brace: every nested brace stays intact and
/// the text stays valid JSON, so the child's own deny-unknown-fields rule
/// — never wrong syntax — is what the typed refusal proves.
fn with_unknown_field(text: &str, key: &str, value: &str) -> String {
    let trimmed = text.strip_suffix('}').expect("the closing brace");
    let encoded = serde_json::to_string(value).expect("a JSON string value");
    format!("{trimmed},\"{key}\":{encoded}}}")
}

/// Rebuilds an OWN canonical child text with another header target.
fn with_child_target(text: &str, target: &str) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(text).expect("an own canonical child text");
    value["target"] = serde_json::Value::String(target.to_string());
    serde_json::to_string(&value).expect("rebuilt child text")
}

/// Rebuilds an OWN canonical child text with another format version.
fn with_child_version(text: &str, version: u64) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(text).expect("an own canonical child text");
    value["version"] = serde_json::Value::from(version);
    serde_json::to_string(&value).expect("rebuilt child text")
}

/// Rebuilds an OWN canonical child text with another numeric key value.
fn with_child_number(text: &str, key: &str, value: u64) -> String {
    let mut root: serde_json::Value =
        serde_json::from_str(text).expect("an own canonical child text");
    root[key] = serde_json::Value::from(value);
    serde_json::to_string(&root).expect("rebuilt child text")
}

/// Drops an OWN canonical child text's last `lastKnown` row.
fn without_last_row(text: &str, expected_rows: usize) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(text).expect("an own canonical child text");
    let rows = value
        .get_mut("lastKnown")
        .and_then(serde_json::Value::as_array_mut)
        .expect("held rows");
    assert_eq!(rows.len(), expected_rows, "precondition: the held rows");
    rows.pop();
    serde_json::to_string(&value).expect("rebuilt child text")
}

/// The same decoded child keys in reverse field order with extra
/// whitespace: the text differs, the decoded state must not.
fn respaced(text: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(text).expect("an own canonical child text");
    let map = value.as_object().expect("a flat child object");
    let mut parts = Vec::new();
    for (key, inner) in map.iter().rev() {
        let raw = serde_json::to_string(inner).expect("a compact value");
        parts.push(format!(" {key:?} : {raw} "));
    }
    format!("{{{}}}", parts.join(","))
}

/// Reverses an OWN canonical child text's `lastKnown` rows: the rows ride
/// as an ordered array on the wire and fold into keyed state on decode.
fn rows_reversed(text: &str) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(text).expect("an own canonical child text");
    let rows = value
        .get_mut("lastKnown")
        .and_then(serde_json::Value::as_array_mut)
        .expect("held rows");
    rows.reverse();
    serde_json::to_string(&value).expect("rebuilt child text")
}

/// An OWN canonical frame rebuilt as fixture data: reverse-ordered child
/// rows, respaced child fields, re-escaped opaque strings — the identical
/// decoded state under a different text.
fn reformatted_frame(frame: &[u8]) -> Vec<u8> {
    let root: serde_json::Value = serde_json::from_slice(frame).expect("an own canonical frame");
    let approvals = rows_reversed(root["approvalsKeys"].as_str().expect("the approvals text"));
    let apps = rows_reversed(root["appsKeys"].as_str().expect("the apps text"));
    let platform = respaced(root["platformKeys"].as_str().expect("the platform text"));
    let reach = respaced(root["reachKeys"].as_str().expect("the reach text"));
    let health = respaced(root["healthKeys"].as_str().expect("the health text"));
    let completion = respaced(
        root["completionKeys"]
            .as_str()
            .expect("the completion text"),
    );
    let integrity = respaced(root["integrityKeys"].as_str().expect("the integrity text"));
    let gap = respaced(root["gapKeys"].as_str().expect("the gap text"));
    declared_root(
        root["target"].as_str().expect("the header target"),
        [
            &approvals,
            &apps,
            &platform,
            &reach,
            &health,
            &completion,
            &integrity,
            &gap,
        ],
    )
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
        .prefix("wi775-engine-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("engine-frame.json")
}

/// The first write of the fixture file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed and the handle dropped.
fn write_first(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of the fixture file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi775-engine", Some(0o600))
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

// ── The strict root envelope ────────────────────────────────────────────

/// The root's own corruption families, each built once from declared fresh
/// texts and own canonical exports: every key missing, null and mistyped,
/// raw duplicates, unknown fields (a free-worded note and seeded
/// token-/kubeconfig-shaped keys), a valid frame whose header answers
/// for a foreign target, both version refusals, a full valid positional
/// array, non-JSON, truncated, non-UTF-8 and empty bytes.
fn root_cases(texts: &ChildTexts) -> Vec<(String, Vec<u8>, EngineCheckpointError)> {
    let full = root_fragments(texts);
    let canon = TargetEngine::new(TARGET, CADENCE)
        .expect("a positive cadence")
        .checkpoint()
        .expect("a valid export");
    let mut cases: Vec<(String, Vec<u8>, EngineCheckpointError)> = Vec::new();
    // Every one of the ten keys: missing, null and mistyped.
    for (index, name) in ROOT_KEYS.iter().enumerate() {
        let mut missing = full.clone();
        missing.remove(index);
        cases.push((
            format!("missing {name}"),
            root_from(&missing),
            EngineCheckpointError::InvalidEncoding,
        ));
        let mut nulled = full.clone();
        nulled[index] = fragment(name, "null");
        cases.push((
            format!("null {name}"),
            root_from(&nulled),
            EngineCheckpointError::InvalidEncoding,
        ));
        let wrong = if *name == "version" { "\"1\"" } else { "5" };
        let mut mistyped = full.clone();
        mistyped[index] = fragment(name, wrong);
        cases.push((
            format!("mistyped {name}"),
            root_from(&mistyped),
            EngineCheckpointError::InvalidEncoding,
        ));
    }
    // Raw duplicate keys, both occurrences present verbatim.
    let mut duplicate_version = full.clone();
    duplicate_version.insert(1, fragment("version", "1"));
    let duplicate_bytes = root_from(&duplicate_version);
    assert_eq!(
        String::from_utf8(duplicate_bytes.clone())
            .expect("utf-8")
            .matches("\"version\"")
            .count(),
        2,
        "precondition: both version occurrences are present raw"
    );
    cases.push((
        "duplicate version key".to_string(),
        duplicate_bytes,
        EngineCheckpointError::InvalidEncoding,
    ));
    let mut duplicate_gap = full.clone();
    duplicate_gap.push(duplicate_gap[GAP + 2].clone());
    let duplicate_gap_bytes = root_from(&duplicate_gap);
    assert_eq!(
        String::from_utf8(duplicate_gap_bytes.clone())
            .expect("utf-8")
            .matches("\"gapKeys\"")
            .count(),
        2,
        "precondition: both gapKeys occurrences are present raw"
    );
    cases.push((
        "duplicate gapKeys key".to_string(),
        duplicate_gap_bytes,
        EngineCheckpointError::InvalidEncoding,
    ));
    // Unknown fields: a benign free-worded note, and unknown KEYS
    // themselves seeded — token-shaped and kubeconfig-shaped — carrying a
    // synthetic payload the coded unit must never echo.
    let mut unknown = full.clone();
    unknown.push(fragment("operatorNote", &json_text("wi775 unknown note")));
    cases.push((
        "unknown root field".to_string(),
        root_from(&unknown),
        EngineCheckpointError::InvalidEncoding,
    ));
    let mut token_key = full.clone();
    token_key.push(fragment(SEEDED_TOKEN_KEY, &json_text(SEEDED_PAYLOAD)));
    let token_frame = root_from(&token_key);
    cases.push((
        "unknown token-shaped root key".to_string(),
        token_frame,
        EngineCheckpointError::InvalidEncoding,
    ));
    let mut kube_key = full.clone();
    kube_key.push(fragment(SEEDED_KUBECONFIG_KEY, &json_text(SEEDED_PAYLOAD)));
    let kube_frame = root_from(&kube_key);
    cases.push((
        "unknown kubeconfig-shaped root key".to_string(),
        kube_frame,
        EngineCheckpointError::InvalidEncoding,
    ));
    // A fully valid frame whose own header answers for another target.
    cases.push((
        "foreign root header".to_string(),
        declared_root(FOREIGN, slots(texts)),
        EngineCheckpointError::TargetMismatch,
    ));
    // Both version refusals: another carried version, and an out-of-range one.
    let mut version_two = full.clone();
    version_two[0] = fragment("version", "2");
    cases.push((
        "version two".to_string(),
        root_from(&version_two),
        EngineCheckpointError::UnsupportedVersion,
    ));
    let mut version_far = full.clone();
    version_far[0] = fragment("version", "300");
    cases.push((
        "version beyond the u8 range".to_string(),
        root_from(&version_far),
        EngineCheckpointError::InvalidEncoding,
    ));
    // The full valid positional counterfactual: all ten values, wrong shape.
    let positional = format!(
        "[1,{},{}]",
        json_text(TARGET),
        slots(texts)
            .iter()
            .map(|text| json_text(text))
            .collect::<Vec<_>>()
            .join(",")
    );
    cases.push((
        "a full valid positional array".to_string(),
        positional.into_bytes(),
        EngineCheckpointError::InvalidEncoding,
    ));
    cases.push((
        "non-JSON bytes".to_string(),
        b"clearly not json".to_vec(),
        EngineCheckpointError::InvalidEncoding,
    ));
    cases.push((
        "truncated frame".to_string(),
        canon[..canon.len() - 1].to_vec(),
        EngineCheckpointError::InvalidEncoding,
    ));
    cases.push((
        "invalid UTF-8".to_string(),
        vec![0x7b, 0xff, 0x7d],
        EngineCheckpointError::InvalidEncoding,
    ));
    cases.push((
        "empty bytes".to_string(),
        Vec::new(),
        EngineCheckpointError::InvalidEncoding,
    ));
    cases
}

/// The canonical export is the declared ten-key root; a fresh engine adopts
/// the whole declared envelope (the stored cadence surviving a different
/// constructor cadence); and every root corruption — each key missing, null
/// and mistyped, raw duplicates, unknown fields (a free-worded note and
/// seeded token-/kubeconfig-shaped keys), a valid foreign header, both
/// version refusals, a full valid positional array, non-JSON, truncated,
/// non-UTF-8 and empty bytes — is a coded unit that changes nothing.
#[test]
fn the_root_envelope_is_strict_ten_required_named_keys() {
    let fresh_texts = fresh_children();
    let fresh_engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let canon = canonical(&fresh_engine);
    let good = declared_root(TARGET, slots(&fresh_texts));
    assert_eq!(
        canon, good,
        "the canonical export is the declared ten-key root"
    );
    assert_eq!(
        canon,
        root_from(&root_fragments(&fresh_texts)),
        "the same fragments in the same compact order"
    );

    // A fresh engine adopts the whole declared envelope at once.
    let mut adopted = TargetEngine::new(TARGET, OTHER_CADENCE).expect("a positive cadence");
    adopted
        .restore_checkpoint(&good)
        .expect("a fresh engine adopts the whole envelope");
    assert_eq!(canonical(&adopted), good);
    assert_eq!(debug_of(&adopted), debug_of(&fresh_engine));

    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    for (why, bytes, expected) in &root_cases(&fresh_texts) {
        reject_unchanged(&mut engine, bytes, *expected, why);
    }
}

/// The root's early refusals cannot reset a holder either: the same root
/// corruption families, against an engine already holding captured history,
/// leave the whole held state and its canonical bytes untouched.
#[test]
fn root_error_families_cannot_reset_a_holding_engine() {
    let fresh_texts = fresh_children();
    let mut holder = loaded_engine();
    let held_frame = canonical(&holder);
    let held_debug = debug_of(&holder);
    for (why, bytes, expected) in &root_cases(&fresh_texts) {
        reject_unchanged(
            &mut holder,
            bytes,
            *expected,
            &format!("{why} (holding engine)"),
        );
    }
    assert_eq!(canonical(&holder), held_frame, "the held frame survived");
    assert_eq!(debug_of(&holder), held_debug, "the held state survived");
}

// ── The eight children's strict restores ────────────────────────────────

/// One child's six corruption classes against `base` texts: malformed,
/// a raw duplicate inner key, an unknown field with a seeded synthetic
/// payload (both valid JSON by construction, asserted as positive parse
/// preconditions), a foreign target, an unsupported version and an
/// impossible reachable-state shape — each mapping to its own coded
/// unit.
fn child_cases(base: &ChildTexts) -> Vec<(String, usize, String, EngineCheckpointError)> {
    let approvals_state = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"","name":"x","created":"c"}}]}}"#
    );
    let apps_state = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"a","name":"b","heldSince":null,"ledgerFirstSeen":"s","ledgerLastSeen":null}}]}}"#
    );
    let platform_state = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[{{"type":"r","kind":"healthy","lastTransition":"m"}}],"candidate":{{"kind":"unknown","value":null}}}}"#
    );
    let reach_state = format!(
        r#"{{"version":1,"target":"{TARGET}","lastObservation":null,"pendingInitial":null,"offlineEmitted":true,"occurrences":0}}"#
    );
    let health_state = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnownEnabled":null,"lastKnownFailing":false,"occurrences":0}}"#
    );
    let completion_state = format!(r#"{{"version":1,"target":"{TARGET}","highest":""}}"#);
    let integrity_state = format!(
        r#"{{"version":1,"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":"m"}}"#
    );
    let gap_state = format!(
        r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":0,"capturedCause":null}}"#
    );
    let states = [
        approvals_state,
        apps_state,
        platform_state,
        reach_state,
        health_state,
        completion_state,
        integrity_state,
        gap_state,
    ];
    let texts = [
        &base.approvals,
        &base.apps,
        &base.platform,
        &base.reach,
        &base.health,
        &base.completion,
        &base.integrity,
        &base.gap,
    ];
    let mut cases = Vec::new();
    for (slot, text) in texts.iter().enumerate() {
        cases.push((
            format!("{}: a malformed text", ROOT_KEYS[slot + 2]),
            slot,
            "not json".to_string(),
            EngineCheckpointError::InvalidEncoding,
        ));
        let duplicate = with_duplicate_key(text, "target", TARGET);
        let parsed: serde_json::Value = serde_json::from_str(&duplicate).unwrap_or_else(|error| {
            panic!(
                "{}: the duplicate fixture must stay valid JSON: {error}",
                ROOT_KEYS[slot + 2]
            )
        });
        assert_eq!(
            parsed["target"].as_str(),
            Some(TARGET),
            "precondition: the parsed value answers for the target"
        );
        assert_eq!(
            duplicate.matches(r#""target""#).count(),
            2,
            "precondition: both target occurrences are present raw"
        );
        cases.push((
            format!("{}: a raw duplicate inner key", ROOT_KEYS[slot + 2]),
            slot,
            duplicate,
            EngineCheckpointError::InvalidEncoding,
        ));
        // An otherwise-valid child text with one unknown field itself
        // seeded: positive JSON, target and schema-base preconditions, the
        // original text appended to verbatim (never normalized), and the
        // typed refusal expected from the child's own unknown-field rule.
        let unknown_field = with_unknown_field(text, SEEDED_KUBECONFIG_KEY, SEEDED_PAYLOAD);
        let base: serde_json::Value =
            serde_json::from_str(text).expect("an own canonical child text");
        let parsed_unknown: serde_json::Value = serde_json::from_str(&unknown_field)
            .unwrap_or_else(|error| {
                panic!(
                    "{}: the unknown-field fixture must stay valid JSON: {error}",
                    ROOT_KEYS[slot + 2]
                )
            });
        assert_eq!(
            parsed_unknown["target"].as_str(),
            Some(TARGET),
            "precondition: the unknown-field fixture still answers for the target"
        );
        assert_eq!(
            parsed_unknown
                .as_object()
                .expect("a flat child object")
                .len(),
            base.as_object().expect("a flat child object").len() + 1,
            "precondition: exactly one unknown field added to the own schema"
        );
        assert!(
            parsed_unknown[SEEDED_KUBECONFIG_KEY].as_str() == Some(SEEDED_PAYLOAD),
            "precondition: the seeded key and payload ride the parsed fixture"
        );
        cases.push((
            format!("{}: an unknown field", ROOT_KEYS[slot + 2]),
            slot,
            unknown_field,
            EngineCheckpointError::InvalidEncoding,
        ));
        cases.push((
            format!("{}: a foreign target", ROOT_KEYS[slot + 2]),
            slot,
            with_child_target(text, FOREIGN),
            EngineCheckpointError::TargetMismatch,
        ));
        cases.push((
            format!("{}: an unsupported version", ROOT_KEYS[slot + 2]),
            slot,
            with_child_version(text, 2),
            EngineCheckpointError::UnsupportedVersion,
        ));
        cases.push((
            format!("{}: an impossible state", ROOT_KEYS[slot + 2]),
            slot,
            states[slot].clone(),
            EngineCheckpointError::InvalidState,
        ));
    }
    cases
}

/// Every child corruption maps to its own coded unit and never half-commits:
/// against a fresh engine (all other slots would adopt into the discarded
/// draft) and against a live engine that already restored its own state
/// (earlier drafts must not enable adoption either).
#[test]
fn every_child_corruption_maps_coded_and_never_half_commits() {
    let fresh_texts = fresh_children();
    let live = loaded_engine();
    let live_frame = canonical(&live);
    let live_texts = child_texts_of(&live_frame);

    // (a) A fresh engine: only the corrupted child refuses its own unit.
    let mut fresh_engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    for (why, slot, text, expected) in child_cases(&fresh_texts) {
        reject_unchanged(
            &mut fresh_engine,
            &root_swapping(&fresh_texts, slot, &text),
            expected,
            &format!("{why} (fresh engine)"),
        );
    }

    // (b) A live engine, restored from an earlier draft first: its own
    // frame with one corrupted slot refuses the same units.
    let mut live_engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    live_engine
        .restore_checkpoint(&live_frame)
        .expect("the earlier draft restores first");
    assert_eq!(debug_of(&live_engine), debug_of(&live));
    for (why, slot, text, expected) in child_cases(&live_texts) {
        reject_unchanged(
            &mut live_engine,
            &root_swapping(&live_texts, slot, &text),
            expected,
            &format!("{why} (live engine)"),
        );
    }

    // (c) Valid-but-different histories on the live engine: another
    // positive cadence in the gap child, and another valid approvals
    // history — each refused by the child's own strict rule.
    let gap_other_cadence = with_child_number(&live_texts.gap, "effectiveCadenceMs", CADENCE * 2);
    reject_unchanged(
        &mut live_engine,
        &root_swapping(&live_texts, GAP, &gap_other_cadence),
        EngineCheckpointError::InvalidState,
        "a different configured cadence on live gap history",
    );
    let approvals_fewer = without_last_row(&live_texts.approvals, 2);
    reject_unchanged(
        &mut live_engine,
        &root_swapping(&live_texts, APPROVALS, &approvals_fewer),
        EngineCheckpointError::InvalidState,
        "a different valid approvals history on a holding tracker",
    );
}

/// The rollback proof the identical-others controls cannot give: a FRESH
/// receiver, a candidate whose other children are VALID LOADED history
/// differing from the fresh state, and the bad child at its restore-order
/// position — the first children really adopt into the discarded draft
/// before the typed refusal, and the whole receiver stays Debug- and
/// byte-identical.
#[test]
fn a_bad_child_on_a_fresh_receiver_discards_the_earlier_adoptions() {
    let live = loaded_engine();
    let live_frame = canonical(&live);
    let live_debug = debug_of(&live);
    let live_texts = child_texts_of(&live_frame);
    let fresh_texts = fresh_children();
    let loaded_keys = slots(&live_texts);
    let fresh_keys = slots(&fresh_texts);

    // Positive control: the UNCORRUPTED loaded candidate genuinely adopts a
    // fresh engine — the other slots are real adoptable history.
    let mut adopter = TargetEngine::new(TARGET, OTHER_CADENCE).expect("a positive cadence");
    adopter
        .restore_checkpoint(&live_frame)
        .expect("the uncorrupted loaded candidate adopts fresh");
    assert_eq!(debug_of(&adopter), live_debug, "the source state, whole");

    for (why, slot, text, expected) in child_cases(&live_texts) {
        // Preconditions: every earlier loaded child differs from the fresh
        // receiver's own key, so the draft really adopts new history before
        // the late refusal discards it.
        for earlier in 0..slot {
            assert_ne!(
                loaded_keys[earlier],
                fresh_keys[earlier],
                "precondition {why}: earlier child {} differs from fresh",
                ROOT_KEYS[earlier + 2],
            );
        }
        let mut receiver = TargetEngine::new(TARGET, OTHER_CADENCE).expect("a positive cadence");
        reject_unchanged(
            &mut receiver,
            &root_swapping(&live_texts, slot, &text),
            expected,
            &format!("{why} (fresh receiver, earlier adoptions rolled back)"),
        );
    }
}

/// The unknown KEY itself is seeded — token-shaped and kubeconfig-shaped —
/// into otherwise-valid root frames and one otherwise-valid child text.
/// The fixtures are precondition-checked as valid JSON whose schema base
/// survives and whose actual input carries the seeded key and payload, the
/// ACTUAL returned coded unit is captured (never a formatted stand-in) and
/// asserted to be the typed unit whose Debug echoes neither the key nor
/// the payload, with the whole engine's Debug and canonical bytes
/// unchanged — on a fresh receiver and on a holder. Synthetic strings
/// only: this proves the coded units echo no unknown input, not any
/// generic credential rule.
#[test]
fn seeded_unknown_keys_are_refused_and_echo_nowhere() {
    let fresh_texts = fresh_children();
    // Root level: each seeded key on the fully valid frame.
    let mut token_root = root_fragments(&fresh_texts);
    token_root.push(fragment(SEEDED_TOKEN_KEY, &json_text(SEEDED_PAYLOAD)));
    let token_frame = root_from(&token_root);
    let mut kube_root = root_fragments(&fresh_texts);
    kube_root.push(fragment(SEEDED_KUBECONFIG_KEY, &json_text(SEEDED_PAYLOAD)));
    let kube_frame = root_from(&kube_root);
    for (why, frame) in [
        ("the seeded token-shaped root key", &token_frame),
        ("the seeded kubeconfig-shaped root key", &kube_frame),
    ] {
        let text = String::from_utf8(frame.clone()).expect("utf-8 fixture");
        let parsed: serde_json::Value = serde_json::from_str(&text)
            .expect("precondition: the seeded unknown root fixture is valid JSON");
        assert_eq!(
            parsed["version"],
            serde_json::json!(1),
            "precondition: the otherwise-valid root schema base"
        );
        assert_eq!(
            parsed["target"].as_str(),
            Some(TARGET),
            "precondition: the root target"
        );
        assert!(
            text.contains(SEEDED_TOKEN_KEY) || text.contains(SEEDED_KUBECONFIG_KEY),
            "precondition: the seeded key rides the actual input"
        );
        assert!(
            text.contains(SEEDED_PAYLOAD),
            "precondition: the synthetic payload rides the actual input"
        );
        let mut fresh = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
        reject_unchanged(
            &mut fresh,
            frame,
            EngineCheckpointError::InvalidEncoding,
            why,
        );
    }

    // Child level: the seeded key on an otherwise-valid child text, the
    // original text appended to verbatim and swapped into the root frame.
    let approvals_unknown = with_unknown_field(
        &fresh_texts.approvals,
        SEEDED_KUBECONFIG_KEY,
        SEEDED_PAYLOAD,
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(&approvals_unknown).is_ok(),
        "precondition: the seeded child fixture is valid JSON"
    );
    assert!(
        approvals_unknown.contains(SEEDED_KUBECONFIG_KEY)
            && approvals_unknown.contains(SEEDED_PAYLOAD),
        "precondition: the seeded child key and payload ride the actual input"
    );
    let mut fresh_child = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    reject_unchanged(
        &mut fresh_child,
        &root_swapping(&fresh_texts, APPROVALS, &approvals_unknown),
        EngineCheckpointError::InvalidEncoding,
        "the seeded kubeconfig-shaped child key",
    );

    // The same seeded refusals cannot reset a holder either.
    let mut holder = loaded_engine();
    let held_frame = canonical(&holder);
    let held_debug = debug_of(&holder);
    reject_unchanged(
        &mut holder,
        &kube_frame,
        EngineCheckpointError::InvalidEncoding,
        "(holder) the seeded kubeconfig-shaped root key",
    );
    reject_unchanged(
        &mut holder,
        &token_frame,
        EngineCheckpointError::InvalidEncoding,
        "(holder) the seeded token-shaped root key",
    );
    reject_unchanged(
        &mut holder,
        &root_swapping(&fresh_texts, APPROVALS, &approvals_unknown),
        EngineCheckpointError::InvalidEncoding,
        "(holder) the seeded kubeconfig-shaped child key",
    );
    assert_eq!(canonical(&holder), held_frame, "the held frame survived");
    assert_eq!(debug_of(&holder), held_debug, "the held state survived");
}

// ── The GLOBAL freshness gate ───────────────────────────────────────────

/// A gap-held captured cause makes the whole engine non-fresh BEFORE any
/// read: a candidate with the same cause and cadence plus new provided-view
/// domain history is valid per child — each fresh child would adopt it and
/// the gap child is identical — yet the whole-engine restore refuses it,
/// while the same candidate adopts into a globally fresh engine and the
/// held engine still accepts its own identically decoded frame.
#[test]
fn a_gap_held_cause_blocks_domain_history_the_child_rules_would_accept() {
    // Global non-freshness before any read: only the captured cause.
    let mut held = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    assert!(
        held.capture_cause(Some(locked())),
        "the cause fills the empty slot"
    );

    // The candidate: the SAME cause at the SAME cadence, then a provided
    // view that gives the fresh domains their own new history.
    let mut candidate = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    assert!(candidate.capture_cause(Some(locked())));
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    expect_kinds(
        "the provided view gives the domains history",
        &observe_view(&mut candidate, &report, 1_000, 1),
        &[InboxKind::Approval],
    );
    let frame = canonical(&candidate);
    assert_ne!(canonical(&held), frame, "precondition: the frames differ");

    // Per child every slot would pass; the whole engine must refuse.
    reject_unchanged(
        &mut held,
        &frame,
        EngineCheckpointError::InvalidState,
        "the gap-held history refuses the domain hot-load",
    );
    // Reformatting the candidate changes nothing: the decoded identity is
    // still a different full state for a live engine.
    reject_unchanged(
        &mut held,
        &reformatted_frame(&frame),
        EngineCheckpointError::InvalidState,
        "the reformatted candidate is the same different state",
    );

    // The refusal is the global rule, not any child: the same candidate
    // adopts into a globally fresh engine.
    let mut fresh = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    fresh
        .restore_checkpoint(&frame)
        .expect("the same candidate adopts into a fresh engine");
    assert_eq!(canonical(&fresh), frame);

    // And the held engine accepts its own identically decoded frame back.
    let own = canonical(&held);
    held.restore_checkpoint(&own)
        .expect("an identically decoded re-restore");
    assert_eq!(canonical(&held), own);
}

/// A globally fresh engine adopts the whole candidate; a live engine
/// accepts only its identically decoded full state back — reversed child
/// rows, respaced child fields and re-escaped opaque strings included —
/// and refuses the fresh baseline frame and another engine's valid history.
#[test]
fn fresh_adopts_whole_and_non_fresh_accepts_only_identically_decoded_state() {
    let live = loaded_engine();
    let frame = canonical(&live);
    let live_debug = debug_of(&live);

    // A genuinely new engine — a fresh constructor, never a clone — adopts
    // the whole state at once; the stored cadence survives a different
    // constructor cadence.
    let mut fresh = TargetEngine::new(TARGET, OTHER_CADENCE).expect("a positive cadence");
    assert_ne!(debug_of(&fresh), live_debug, "a genuinely new engine");
    fresh
        .restore_checkpoint(&frame)
        .expect("a fresh engine adopts the whole state");
    assert_eq!(debug_of(&fresh), live_debug, "immediate exact state");
    assert_eq!(canonical(&fresh), frame);
    fresh
        .restore_checkpoint(&frame)
        .expect("an idempotent re-restore");
    assert_eq!(debug_of(&fresh), live_debug);

    // The live state accepts its reformatted frame back: reversed multirow
    // child order, respaced fields and re-escaped strings decode to the
    // identical full state.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    engine
        .restore_checkpoint(&frame)
        .expect("the live state itself");
    let reformatted = reformatted_frame(&frame);
    engine
        .restore_checkpoint(&reformatted)
        .expect("decoded identity, not byte identity");
    assert_eq!(debug_of(&engine), live_debug);
    assert_eq!(canonical(&engine), frame);

    // On live history, anything else refuses: the fresh baseline frame is
    // a rollback, another engine's valid history is a hot-load.
    let baseline = TargetEngine::new(TARGET, CADENCE)
        .expect("a positive cadence")
        .checkpoint()
        .expect("a valid export");
    reject_unchanged(
        &mut engine,
        &baseline,
        EngineCheckpointError::InvalidState,
        "no rollback to the fresh baseline",
    );
    let mut other = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    assert!(other.capture_cause(Some(locked())));
    let mut other_report = combined_report();
    with_plans(&mut other_report, vec![a_plan()]);
    expect_kinds(
        "the other engine's first comparable view baselines honestly",
        &observe_view(&mut other, &other_report, 61_000, 5),
        &[InboxKind::Approval, InboxKind::BackupFailed],
    );
    let other_frame = canonical(&other);
    assert_ne!(other_frame, frame, "precondition: the histories differ");
    reject_unchanged(
        &mut engine,
        &other_frame,
        EngineCheckpointError::InvalidState,
        "another engine's valid history",
    );
}

// ── The owned-file restart ──────────────────────────────────────────────

/// One owned owner-only fixture file carries the representative combined
/// state across a restart: a genuinely NEW engine reads it and is inspected
/// IMMEDIATELY — full Debug state and all eight canonical child keys before
/// any observe — then a real actual check consumes the stored captured
/// cause into genuinely new canonical bytes (the gap keys carry the
/// consumed cause, the reach keys the check's own observation stamp, the
/// other six stay), the consumed state is rewritten atomically staying
/// owner-only, a second restart lands exactly there, and the replayed
/// reading as a provided view emits nothing.
#[test]
fn an_owned_owner_only_file_restarts_a_new_engine_to_its_immediate_full_state() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let live = loaded_engine();
    let saved_debug = debug_of(&live);
    let saved_bytes = canonical(&live);

    write_first(&path, &saved_bytes);
    assert_eq!(
        read_file(&path),
        saved_bytes,
        "the saved bytes are the frame"
    );
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // A genuinely NEW engine — a fresh constructor, never a clone — reads
    // the same file and is inspected immediately, before any observe.
    let mut restarted = TargetEngine::new(TARGET, OTHER_CADENCE).expect("a positive cadence");
    assert_ne!(debug_of(&restarted), saved_debug, "a genuinely new engine");
    restarted
        .restore_checkpoint(&read_file(&path))
        .expect("the file restarts the engine");
    assert_eq!(
        debug_of(&restarted),
        saved_debug,
        "immediate full Debug state"
    );
    assert_eq!(
        canonical(&restarted),
        saved_bytes,
        "all eight child keys and the header whole"
    );

    // The consumed boundary is a real one: the actual check of the replayed
    // reading consumes the stored captured cause — an honest no gap that
    // still clears it — and the genuinely new state is written back.
    let mut replay_actual = combined_report();
    with_reach(&mut replay_actual, unauthorized_reach());
    expect_empty(
        "the actual check consumes the held cause and emits nothing",
        &check(&mut restarted, &replay_actual, 122_000, 13),
    );
    let consumed = canonical(&restarted);
    assert_ne!(
        consumed, saved_bytes,
        "the actual check consumed the held cause into new bytes"
    );
    let saved_texts = child_texts_of(&saved_bytes);
    let consumed_texts = child_texts_of(&consumed);
    let saved_keys = slots(&saved_texts);
    let consumed_keys = slots(&consumed_texts);
    assert_ne!(
        consumed_keys[GAP], saved_keys[GAP],
        "the gap keys carry the consumed cause"
    );
    assert_ne!(
        consumed_keys[REACH], saved_keys[REACH],
        "the actual check stamps its own reach observation"
    );
    for (slot, saved) in saved_keys.iter().enumerate() {
        if slot == GAP || slot == REACH {
            continue;
        }
        assert_eq!(
            consumed_keys[slot],
            *saved,
            "child {} is unchanged by the consume",
            ROOT_KEYS[slot + 2],
        );
    }

    // The consumed state replaces the file atomically, staying owner-only.
    rewrite(&path, &consumed);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the atomic rewrite stays owner-only"
    );
    assert_eq!(
        read_file(&path),
        consumed,
        "the file now carries the consumed state"
    );
    let mut again = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    again
        .restore_checkpoint(&read_file(&path))
        .expect("the second restart");
    assert_eq!(
        debug_of(&again),
        debug_of(&restarted),
        "the second restart lands at the consumed state"
    );
    assert_eq!(canonical(&again), consumed);

    // The restarted engine retained everything: replaying the same reading
    // as a provided view emits nothing — no duplicate, no re-baseline.
    let mut replay = combined_report();
    with_reach(&mut replay, unauthorized_reach());
    expect_empty(
        "the replayed combined reading stays silent",
        &observe_view(&mut restarted, &replay, 121_000, 99),
    );
}

/// Each of the eight raw duplicate fixtures stays VALID JSON with both
/// `target` occurrences present raw and the parsed value answering for the
/// target — so the codecs' typed duplicate-key refusal above proves strict
/// duplicate detection, never mere wrong syntax.
#[test]
fn parent_duplicate_child_fixtures_are_valid_json_before_strict_decode() {
    let children = fresh_children();
    for (slot, text) in slots(&children).iter().enumerate() {
        let duplicate = with_duplicate_key(text, "target", TARGET);
        let parsed: serde_json::Value = serde_json::from_str(&duplicate).unwrap_or_else(|error| {
            panic!(
                "{} fixture must be valid JSON: {error}",
                ROOT_KEYS[slot + 2]
            )
        });
        assert_eq!(parsed["target"].as_str(), Some(TARGET));
        assert_eq!(duplicate.matches(r#""target""#).count(), 2);
    }
}
