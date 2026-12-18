// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-777: the whole-engine Reach and Health maximum-counter rollback
//! boundaries, pinned from outside the app crate beside its accepted
//! siblings [`notifier_engine_checkpoint`] and [`notifier_engine_restart`].
//! The file mounts every real notifier module by path — `applications`,
//! `approvals`, `backup_completion`, `backup_health`, `backup_integrity`,
//! `gaps`, `inputs`, `platform`, `reach`, `time` and the `engine` — so the
//! engine's `super::` siblings are the very modules compiled here, and the
//! story drives the inherent [`TargetEngine::observe`],
//! [`TargetEngine::checkpoint`] and [`TargetEngine::restore_checkpoint`]
//! trio on the actual eight pure components.
//!
//! The trusted boundary protocol: every boundary frame starts as the exact
//! canonical export of a genuinely loaded engine — real public history
//! driven through actual checks over declared core fixture readings — and
//! then ONLY the appropriate component's counter literal is rewritten
//! inside its child JSON text (the counter is the child's last key, so the
//! rewrite is a suffix replacement proven to leave every other byte of the
//! text identical). The rewritten frame is a DECLARED TRUSTED BOUNDARY
//! INPUT: no `cfg(test)` seed, no private-field access, no generated
//! trillion-event history. The boundary bytes are written to one owned
//! owner-only (0600) file under the git-ignored `desktop/target`, restored
//! into a genuinely NEW engine (the fresh constructor call itself, never a
//! clone), and inspected IMMEDIATELY — the full Debug text and all eight
//! canonical child texts, against a second engine restored from the same
//! bytes — BEFORE any observe.
//!
//! The boundaries, exactly as the source's own invariants pin them:
//! * Reach: the checkpoint codec refuses any frame whose offline latch
//!   disagrees with the counter's parity, so the only valid full-counter
//!   frame is the offline-latched one — and the emission that refuses to
//!   wrap there is the RETURN confirmation, refused with the actual
//!   [`EngineError::CounterExhausted`], no batch, the whole engine Debug-,
//!   key- and byte-identical, and a repeat attempt refused identically
//!   (the failed attempt's facts stay pending). The OFFLINE mint itself
//!   reaches the ceiling as the LAST allowed event: a MAX-1 pending frame
//!   — the real online→offline→online→pending history with the counter
//!   declared at `u64::MAX - 1` — mints the offline fact carrying exactly
//!   `u64::MAX`; the minted state crosses the owned file into a genuinely
//!   NEW engine whose next return refuses atomically too.
//! * Health: no parity rule exists, so a `u64::MAX` frame arms both
//!   emission paths. The next failing view refuses
//!   [`EngineError::CounterExhausted`] after the earlier domains and a
//!   Reach fact candidate really minted into the discarded draft; the next
//!   known enabled→disabled flip refuses the same coded unit. Non-overflow
//!   control engines — the identical frames with only the health counter
//!   declared at `u64::MAX - 1` — prove every earlier candidate and the
//!   refused health fact itself would really emit on the very same
//!   reading, and the failed control's minted MAX state crosses the file
//!   into a NEW engine whose next warn flip refuses atomically.
//!
//! At the component order's own limits: on a refused observation the
//! engine's later components (completion, integrity, the gap cursor) have
//! not yet run — the rollback claims here never say otherwise. Every
//! observation helper asserts the projected source report exactly equal
//! afterwards; every refusal path keeps the whole Debug state, all eight
//! canonical child keys and the owned file's bytes exactly as they were;
//! and no saturating, wrapping or parity-new counter rule is invented
//! anywhere. Every input is declared scripted test data projected through
//! the real pipeline; no store, filesystem outside the owned fixture,
//! clock, thread, OS notification, mutant or native adapter is involved
//! anywhere.

use std::io::Write;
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

use engine::{EngineBatch, EngineError, EventDraft, ObservationMode, TargetEngine};
use inputs::{project_reading, ReachKind};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so the engine, the readings and every frame header agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, pinning the strict 3× gap
/// threshold at 180 000 ms of silence; every reading below is spaced
/// exactly one cadence apart, so no gap fact ever competes with the
/// boundaries.
const CADENCE: u64 = 60_000;

/// Plan A's identity pieces (namespace, name, raw creation mark).
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";
/// Plan C's identity pieces: the escalation reading's new approval subject,
/// the earlier-domain candidate the overflow engines must have minted into
/// their discarded drafts.
const C_NS: &str = "shop";
const C_NAME: &str = "shop-3";
const C_MARK: &str = "2026-11-02T09:00:00Z";

/// The held row A's raw `lastTransitionTime` — also the failing backup's
/// `since` mark and the integrity occurrence mark.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The escalation row B's raw held `since` mark.
const MARK_B: &str = "2026-10-16T10:30:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// The `Synced` condition's raw `lastTransitionTime` on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw `lastTransitionTime`.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";
/// A genuinely newer `NodeDiskPressure` mark: the escalation reading's new
/// platform candidate.
const PRESSURE_LTT_2: &str = "2026-02-03T00:00:00Z";
/// Core's provided update candidate.
const UPGRADE: &str = "1.5.0";

/// The eight child slots, in canonical restore order.
const REACH: usize = 3;
const HEALTH: usize = 4;

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known, clean and reached). Declared synthetic fixture data.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic for a bad reach observation, declared
/// input.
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

/// Scripted reach: the store refused its secrets — never an offline source.
fn store_refused_reach() -> ClusterReach {
    ClusterReach::StoreRefused {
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

/// The escalation plan C: the reading's new approval subject.
fn c_plan() -> PendingPlan {
    plan(C_NS, C_NAME, C_MARK, "destructive")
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

/// One actual [`ProblemApp`]: the escalation reading's new held row B.
fn held_row_b() -> ProblemApp {
    ProblemApp {
        namespace: Some("shop".to_string()),
        name: Some("shop-2".to_string()),
        registration: None,
        held: Some(held(MARK_B, "ProgressDeadlineExceeded", "rollout stuck")),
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

/// The escalation stack: the bad stack whose `NodeDiskPressure` mark moved
/// on — the reading's new platform candidate over known marks.
fn worsened_pressure_stack() -> PlatformStackView {
    let mut stack = bad_stack();
    for row in stack.conditions.iter_mut() {
        if row.type_ == "NodeDiskPressure" {
            row.last_transition = Some(PRESSURE_LTT_2.to_string());
        }
    }
    stack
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

/// A known disabled backups view: the enabled flag is authoritative, Core's
/// contract keeps the verdict `None`.
fn disabled_backups() -> BackupsView {
    BackupsView {
        enabled: false,
        health: None,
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

/// The combined bad reading: plans A and B, the held row, the bad platform
/// stack, Core's candidate and the failing backup verdict. The reach stays
/// the fixture's own until the caller overrides it.
fn combined_report() -> StatusReport {
    let mut report = scripted_base();
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    with_problems(&mut report, vec![held_row_a()]);
    with_platform(&mut report, bad_stack());
    with_upgrade(&mut report, UPGRADE);
    with_backups(&mut report, failing(MARK_A, true));
    report
}

/// The escalation reading: the combined bad state that additionally gains
/// plan C, the held row B and a moved `NodeDiskPressure` mark — the three
/// earlier-domain candidates a boundary engine must have minted into its
/// discarded draft before the reach refusal.
fn escalated_report() -> StatusReport {
    let mut report = combined_report();
    with_plans(&mut report, vec![a_plan(), b_plan(), c_plan()]);
    with_problems(&mut report, vec![held_row_a(), held_row_b()]);
    with_platform(&mut report, worsened_pressure_stack());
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

/// A direct actual check, for the overflow refusals: the same projection,
/// the caller's [`ObservationMode::ActualCheck`], the coded [`EngineError`]
/// returned instead of a batch — and the source report still asserted
/// exactly equal after the refusal.
fn try_check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<EngineBatch, EngineError> {
    let source = report.clone();
    let outcome = engine.observe(
        &project_reading(report, checked_at),
        found_at,
        ObservationMode::ActualCheck {
            effective_cadence_ms: CADENCE,
        },
    );
    assert_eq!(
        &source, report,
        "the projected source report is untouched by the refusal"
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

/// The offline fact at `at`, failing loudly on any other draft.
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

/// The eight children's own canonical texts of an OWN canonical frame,
/// extracted for the boundary construction and per-slot compares only —
/// never an incoming frame.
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

/// The whole frame's exact declared shape: rebuild it from its own decoded
/// children and compare — the canonical export IS the declared ten-key
/// root, so a boundary frame built through the same construction stays
/// canonical for the swapped state.
fn assert_declared_shape(frame: &[u8], why: &str) {
    let rebuilt = declared_root(TARGET, child_texts_of(frame));
    assert_eq!(
        frame,
        rebuilt.as_slice(),
        "{why}: the declared ten-key root"
    );
}

// ── The trusted boundary construction ───────────────────────────────────

/// Rewrites ONLY the counter literal inside one child's canonical text: the
/// counter is the child's final key, so the exact `"occurrences":FROM}`
/// suffix is unique and the text before it is proven byte-identical after
/// the swap. The resulting text is the child's own canonical shape with a
/// DECLARED TRUSTED BOUNDARY counter — the machine's rules stay the
/// machine's; only the bookkeeping mark is supplied.
fn swap_counter(text: &str, from: u64, to: u64, why: &str) -> String {
    let from_suffix = format!("\"occurrences\":{from}}}");
    let to_suffix = format!("\"occurrences\":{to}}}");
    assert_eq!(
        text.matches(&from_suffix).count(),
        1,
        "{why}: exactly one counter literal to swap"
    );
    let swapped = text.replace(&from_suffix, &to_suffix);
    assert_eq!(
        text.strip_suffix(&from_suffix),
        swapped.strip_suffix(&to_suffix),
        "{why}: every byte before the counter literal is identical"
    );
    swapped
}

/// The boundary frame: the real frame's eight children with only the
/// declared slots' counter literals rewritten. Every other child rides
/// verbatim; the caller asserts slot-by-slot which ones moved.
fn boundary_frame(real: &[u8], swaps: &[(usize, u64, u64)], why: &str) -> Vec<u8> {
    let mut children = child_texts_of(real);
    for &(slot, from, to) in swaps {
        children[slot] = swap_counter(&children[slot], from, to, why);
    }
    declared_root(TARGET, children)
}

/// The child texts of the real frame with the same swaps applied, for the
/// exact per-slot boundary asserts.
fn boundary_texts(real: &[String; 8], swaps: &[(usize, u64, u64)], why: &str) -> [String; 8] {
    let mut children = real.clone();
    for &(slot, from, to) in swaps {
        children[slot] = swap_counter(&children[slot], from, to, why);
    }
    children
}

/// Asserts `boundary` differs from `real` in exactly the declared slots
/// (whose texts are supplied), pinning every other child verbatim.
fn assert_swapped_slots_only(
    real: &[String; 8],
    boundary: &[String; 8],
    swapped: &[usize],
    why: &str,
) {
    for slot in 0..8 {
        if swapped.contains(&slot) {
            assert_ne!(
                boundary[slot], real[slot],
                "{why}: slot {slot} is the declared boundary child"
            );
        } else {
            assert_eq!(
                boundary[slot], real[slot],
                "{why}: slot {slot} rides verbatim"
            );
        }
    }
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
        .prefix("wi777-overflow-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The boundary frame's path inside `dir`.
fn boundary_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("overflow-boundary.json")
}

/// The control frame's path inside `dir`.
fn control_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("overflow-control.json")
}

/// The first write of a fixture file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed and the handle dropped.
fn write_first(path: &Path, bytes: &[u8]) {
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of a fixture file: `cli_core::fsutil::atomic_replace` with
/// the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi777-overflow", Some(0o600))
        .expect("the atomic rewrite");
}

/// Reopens and reads a fixture file's actual bytes from disk.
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

// ── The genuinely NEW engine, inspected before any observe ──────────────

/// Restores the file's actual bytes into a genuinely NEW engine — the
/// fresh constructor call itself, never a clone — and inspects it
/// IMMEDIATELY, before any observe: the whole canonical frame must equal
/// the file's exact bytes. Returns the engine and its full Debug text.
fn restored_engine(path: &Path, why: &str) -> (TargetEngine, String) {
    let bytes = read_file(path);
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    engine
        .restore_checkpoint(&bytes)
        .unwrap_or_else(|error| panic!("{why}: the file restores a NEW engine: {error:?}"));
    let debug = debug_of(&engine);
    assert_eq!(
        canonical(&engine),
        bytes,
        "{why}: all eight canonical child keys ride the file verbatim"
    );
    assert_declared_shape(&canonical(&engine), why);
    (engine, debug)
}

/// The whole rollback receipt: the refused engine stays Debug-identical to
/// its untouched reference, both canonical frames and the owned file's
/// bytes are exactly the boundary bytes — and, where Unix modes exist, the
/// file mode stays owner-only.
fn assert_untouched(
    engine: &TargetEngine,
    reference: &TargetEngine,
    file_bytes: &[u8],
    path: &Path,
    why: &str,
) {
    assert_eq!(
        debug_of(engine),
        debug_of(reference),
        "{why}: the full Debug state"
    );
    assert_eq!(
        canonical(engine),
        file_bytes,
        "{why}: all eight canonical keys"
    );
    assert_eq!(
        canonical(reference),
        file_bytes,
        "{why}: the reference's keys"
    );
    assert_eq!(read_file(path), file_bytes, "{why}: the owned file's bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(path), 0o600, "{why}: the file stays owner-only");
}

// ── The real public history every boundary frame grows from ─────────────

/// Drives the offline flap on `real` with actual checks: the baseline, the
/// combined bad pending, the confirming offline and the back online — the
/// real online→offline→online history, with the reach counter left at its
/// genuinely reached value (two emissions). The caller adds its own next
/// step, so each story ends its history exactly where its boundary frame
/// needs it.
fn drive_reach_flap(real: &mut TargetEngine, stamps: [u64; 4], first_found: u64) {
    let mut pending = combined_report();
    with_reach(&mut pending, unreachable_reach());
    expect_empty(
        "the baseline is clean",
        &check(real, &scripted_base(), stamps[0], first_found),
    );
    expect_kinds(
        "the combined reading emits the documented group order",
        &check(real, &pending, stamps[1], first_found + 1),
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
    let mut confirmed = pending.clone();
    with_reach(&mut confirmed, unauthorized_reach());
    expect_kinds(
        "the confirming bad emits offline",
        &check(real, &confirmed, stamps[2], first_found + 2),
        &[InboxKind::Offline],
    );
    let mut returned = pending.clone();
    with_reach(&mut returned, ClusterReach::Reached);
    expect_kinds(
        "the reached reading confirms the return",
        &check(real, &returned, stamps[3], first_found + 3),
        &[InboxKind::BackOnline],
    );
}

/// The next pending distinct bad on the combined reading: silent, unemitted
/// — the first bad of a fresh streak under a clear latch.
fn pend_combined_bad(real: &mut TargetEngine, checked_at: u64, found_at: u64) {
    let mut pending = combined_report();
    with_reach(&mut pending, unreachable_reach());
    expect_empty(
        "the next distinct bad stays pending, unemitted",
        &check(real, &pending, checked_at, found_at),
    );
}

/// One confirmed offline at the ceiling (health already holding its real
/// one-episode history) — the second flap step the health stories grow
/// from.
fn confirm_offline(real: &mut TargetEngine, checked_at: u64, found_at: u64) {
    let mut confirmed = combined_report();
    with_reach(&mut confirmed, unauthorized_reach());
    expect_kinds(
        "the confirming bad emits offline",
        &check(real, &confirmed, checked_at, found_at),
        &[InboxKind::Offline],
    );
}

// ── The Reach maximum boundary ──────────────────────────────────────────

/// The full reach counter rolls the whole engine back: the boundary frame
/// is the offline-latched MAX state (the parity rule's only valid shape at
/// `u64::MAX`, grown from the real online→offline→online→pending→offline
/// history with only the counter literal declared), restored from the
/// owned 0600 file into a genuinely NEW engine and inspected immediately.
/// The next actual check — the return confirmation that would mint the
/// back-online fact — answers the actual
/// [`EngineError::CounterExhausted`]: no batch, the whole engine Debug-,
/// key- and byte-identical, the owned file untouched, and a repeat attempt
/// refused identically. The non-overflow control — the identical frame at
/// the real counter — proves the very same reading really emits the three
/// earlier-domain candidates before the reach fact, and the identical
/// (`checked_at`, kind) replay afterwards is the explicit silent no-op.
#[test]
fn reach_max_latch_refuses_the_return_and_rolls_the_whole_engine_back() {
    let dir = owned_dir();
    let boundary_file = boundary_path(&dir);
    let control_file = control_path(&dir);

    // The real history: two offline facts and a pending distinct bad, the
    // counter genuinely at three.
    let mut real = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    drive_reach_flap(&mut real, [1_000, 61_000, 121_000, 181_000], 10);
    pend_combined_bad(&mut real, 241_000, 14);
    confirm_offline(&mut real, 301_000, 15);
    pend_combined_bad(&mut real, 361_000, 16);
    let real_frame = canonical(&real);
    assert_declared_shape(&real_frame, "the real history frame");
    let real_children = child_texts_of(&real_frame);

    // DECLARED TRUSTED BOUNDARY INPUT: only the reach counter literal
    // moves, 3 -> u64::MAX. The parity rule (latch == counter odd) stays
    // satisfied, so this is the machine's own valid full-counter state.
    let swaps = [(REACH, 3_u64, u64::MAX)];
    let boundary = boundary_frame(&real_frame, &swaps, "the reach MAX frame");
    let boundary_children = boundary_texts(&real_children, &swaps, "the reach MAX texts");
    assert_swapped_slots_only(
        &real_children,
        &boundary_children,
        &[REACH],
        "only the reach counter moved",
    );
    write_first(&boundary_file, &boundary);
    // The control is the real frame itself, unmodified.
    write_first(&control_file, &real_frame);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&boundary_file),
        0o600,
        "the boundary file is owner-only"
    );
    #[cfg(unix)]
    assert_eq!(
        file_mode(&control_file),
        0o600,
        "the control file is owner-only"
    );

    // Two genuinely NEW engines from the same boundary bytes, inspected
    // immediately: identical full Debug, identical canonical keys, the
    // boundary counter in place.
    let (mut armed, armed_debug) = restored_engine(&boundary_file, "the armed engine");
    let (reference, reference_debug) = restored_engine(&boundary_file, "the untouched reference");
    assert_eq!(
        armed_debug, reference_debug,
        "the same bytes decode identically"
    );
    assert_eq!(canonical(&armed), canonical(&reference));
    let reach_state: serde_json::Value =
        serde_json::from_str(&boundary_children[REACH]).expect("the reach child");
    assert_eq!(
        reach_state["occurrences"],
        serde_json::Value::from(u64::MAX)
    );
    assert_eq!(reach_state["offlineEmitted"], serde_json::Value::Bool(true));
    assert_eq!(
        reach_state["pendingInitial"],
        serde_json::Value::Bool(false)
    );
    assert_eq!(
        reach_state["lastObservation"],
        serde_json::json!([361_000_u64, "unreachable"])
    );

    // The control engine reproduces the real engine's exact decoded state.
    let (mut control, control_debug) = restored_engine(&control_file, "the control engine");
    assert_eq!(control_debug, debug_of(&real), "the real state, whole");
    assert_eq!(canonical(&control), real_frame);

    // The escalation reading: plan C, held row B, a moved pressure mark and
    // the return confirmation.
    let mut escalated = escalated_report();
    with_reach(&mut escalated, ClusterReach::Reached);

    // The armed engine refuses the return with the actual coded overflow.
    let boundary_bytes = read_file(&boundary_file);
    let error = try_check(&mut armed, &escalated, 421_000, 17)
        .expect_err("the return must refuse to wrap the full counter");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &armed,
        &reference,
        &boundary_bytes,
        &boundary_file,
        "the whole engine rolls back",
    );
    let error = try_check(&mut armed, &escalated, 421_000, 17)
        .expect_err("the facts stay pending; the attempt repeats identically");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &armed,
        &reference,
        &boundary_bytes,
        &boundary_file,
        "the rollback holds across the repeat",
    );

    // The control proves every earlier candidate really emits before the
    // reach fact on the very same reading.
    let control_batch = check(&mut control, &escalated, 421_000, 17);
    expect_kinds(
        "the earlier drafts and the return emit on the control",
        &control_batch,
        &[
            InboxKind::Approval,
            InboxKind::Degraded,
            InboxKind::Pressure,
            InboxKind::BackOnline,
        ],
    );
    let back = as_back_online(&control_batch, 3);
    assert_eq!(back.occurrences, 4, "{back:?}");
    assert_eq!(back.kind, InboxKind::BackOnline);
    // The identical (checked_at, kind) pair afterwards is the explicit
    // silent replay: neither a duplicate fact nor a counter move.
    expect_empty(
        "the replayed pair is the explicit no-op",
        &check(&mut control, &escalated, 421_000, 17),
    );
}

/// The MAX-1 pending frame mints the last allowed offline fact — carrying
/// exactly `u64::MAX` — and the minted state crosses the owned file into a
/// genuinely NEW engine whose next return refuses the wrap atomically. The
/// source frame is the real online→offline→online→pending history with
/// only the counter literal declared at `u64::MAX - 1`; the offline latch
/// is genuinely off and the parity rule genuinely satisfied.
#[test]
fn reach_max_minus_one_mints_the_last_offline_then_the_reloaded_return_refuses() {
    let dir = owned_dir();
    let boundary_file = boundary_path(&dir);

    // The real history up to the pending distinct bad: counter at two.
    let mut real = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    drive_reach_flap(&mut real, [1_000, 61_000, 121_000, 181_000], 20);
    pend_combined_bad(&mut real, 241_000, 24);
    let real_frame = canonical(&real);
    let real_children = child_texts_of(&real_frame);

    // DECLARED TRUSTED BOUNDARY INPUT: only the reach counter literal
    // moves, 2 -> u64::MAX - 1 (even, so the unlatched parity stays valid).
    let swaps = [(REACH, 2_u64, u64::MAX - 1)];
    let boundary = boundary_frame(&real_frame, &swaps, "the reach MAX-1 frame");
    let boundary_children = boundary_texts(&real_children, &swaps, "the reach MAX-1 texts");
    assert_swapped_slots_only(
        &real_children,
        &boundary_children,
        &[REACH],
        "only the reach counter moved",
    );
    write_first(&boundary_file, &boundary);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&boundary_file),
        0o600,
        "the boundary file is owner-only"
    );

    let (mut armed, armed_debug) = restored_engine(&boundary_file, "the armed engine");
    let (reference, reference_debug) = restored_engine(&boundary_file, "the untouched reference");
    assert_eq!(
        armed_debug, reference_debug,
        "the same bytes decode identically"
    );
    assert_eq!(canonical(&armed), canonical(&reference));
    let reach_state: serde_json::Value =
        serde_json::from_str(&boundary_children[REACH]).expect("the reach child");
    assert_eq!(
        reach_state["occurrences"],
        serde_json::Value::from(u64::MAX - 1)
    );
    assert_eq!(
        reach_state["offlineEmitted"],
        serde_json::Value::Bool(false)
    );
    assert_eq!(
        reach_state["pendingInitial"],
        serde_json::Value::Bool(false)
    );
    assert_eq!(
        reach_state["lastObservation"],
        serde_json::json!([241_000_u64, "unreachable"])
    );

    // The distinct confirming bad mints the LAST allowed offline fact at
    // exactly u64::MAX — the actual engine, an actual check, a real fact.
    let mut confirming = combined_report();
    with_reach(&mut confirming, unauthorized_reach());
    let minted = check(&mut armed, &confirming, 301_000, 25);
    expect_kinds("the last allowed offline", &minted, &[InboxKind::Offline]);
    let fact = as_offline(&minted, 0);
    assert_eq!(fact.occurrences, u64::MAX, "{fact:?}");
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
    assert_eq!(fact.kind, InboxKind::Offline);
    assert!(!fact.initial, "{fact:?}");
    // The identical pair replays silently: no duplicate fact, no wrap.
    expect_empty(
        "the replayed confirming pair is silent",
        &check(&mut armed, &confirming, 301_000, 25),
    );

    // The minted state crosses the owned file into a genuinely NEW engine,
    // inspected immediately against the minting engine's exact state.
    let minted_frame = canonical(&armed);
    assert_declared_shape(&minted_frame, "the minted frame");
    rewrite(&boundary_file, &minted_frame);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&boundary_file),
        0o600,
        "the rewrite stays owner-only"
    );
    let (mut reloaded, reloaded_debug) = restored_engine(&boundary_file, "the reloaded engine");
    assert_eq!(reloaded_debug, debug_of(&armed), "the minted state, whole");
    let minted_children = child_texts_of(&minted_frame);
    let minted_reach: serde_json::Value =
        serde_json::from_str(&minted_children[REACH]).expect("the minted reach child");
    assert_eq!(
        minted_reach["occurrences"],
        serde_json::Value::from(u64::MAX)
    );
    assert_eq!(
        minted_reach["offlineEmitted"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(
        minted_reach["lastObservation"],
        serde_json::json!([301_000_u64, "unauthorized"])
    );

    // The reloaded engine refuses the next return atomically too.
    let mut returning = combined_report();
    with_reach(&mut returning, ClusterReach::Reached);
    let bytes = read_file(&boundary_file);
    let error = try_check(&mut reloaded, &returning, 361_000, 26)
        .expect_err("the reloaded full counter refuses to wrap");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &reloaded,
        &armed,
        &bytes,
        &boundary_file,
        "the reloaded rollback is atomic",
    );
}

// ── The Health maximum boundaries ───────────────────────────────────────

/// The full health counter rolls the whole engine back after a Reach fact
/// candidate really minted into the discarded draft: the boundary frame is
/// the real history's export with the reach counter declared at
/// `u64::MAX - 1` (a pending distinct bad, genuinely unlatched) and the
/// health counter declared at `u64::MAX` (enabled, known not failing —
/// exactly the state the real history holds, at the ceiling). The next
/// actual check carries a distinct bad reach — which mints the offline fact
/// at the ceiling into the draft — and the failing backup view, which
/// refuses with the actual [`EngineError::CounterExhausted`] before the
/// later components ever run. The non-overflow control — the identical
/// frame with only the health counter declared at `u64::MAX - 1` — proves
/// the very same reading really emits the platform candidates, the reach
/// fact at the ceiling and the health fact itself. The control's minted
/// MAX state then crosses the file into a NEW engine whose next known
/// enabled→disabled flip refuses atomically too.
#[test]
fn health_max_refuses_the_failed_view_after_a_reach_fact_candidate() {
    let dir = owned_dir();
    let boundary_file = boundary_path(&dir);
    let control_file = control_path(&dir);

    // The real history: the offline flap, then the base reading whose
    // working verdict re-confirms known-not-failing (silent, no health
    // fact) while its distinct bad reach leaves a pending streak — the
    // health state the boundary declares (enabled, known not failing) at
    // its genuine counter of one, with the reach pending distinct bad at
    // its genuine counter of two.
    let mut real = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    drive_reach_flap(&mut real, [1_000, 61_000, 121_000, 181_000], 30);
    let mut reconfirmed = scripted_base();
    with_reach(&mut reconfirmed, unreachable_reach());
    expect_empty(
        "the working verdict re-confirms and the bad reach stays pending",
        &check(&mut real, &reconfirmed, 241_000, 34),
    );
    let real_frame = canonical(&real);
    let real_children = child_texts_of(&real_frame);

    // DECLARED TRUSTED BOUNDARY INPUTS: only the two counter literals
    // move — reach 2 -> u64::MAX - 1 (unlatched pending, parity valid) and
    // health 1 -> u64::MAX. Every other child rides verbatim.
    let swaps = [(REACH, 2_u64, u64::MAX - 1), (HEALTH, 1_u64, u64::MAX)];
    let boundary = boundary_frame(&real_frame, &swaps, "the health MAX frame");
    let boundary_children = boundary_texts(&real_children, &swaps, "the health MAX texts");
    assert_swapped_slots_only(
        &real_children,
        &boundary_children,
        &[REACH, HEALTH],
        "only the two counters moved",
    );
    write_first(&boundary_file, &boundary);
    // The control differs only in the health counter: MAX - 1.
    let control_swaps = [(REACH, 2_u64, u64::MAX - 1), (HEALTH, 1_u64, u64::MAX - 1)];
    let control = boundary_frame(&real_frame, &control_swaps, "the health control frame");
    write_first(&control_file, &control);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&boundary_file),
        0o600,
        "the boundary file is owner-only"
    );
    #[cfg(unix)]
    assert_eq!(
        file_mode(&control_file),
        0o600,
        "the control file is owner-only"
    );

    let (mut armed, armed_debug) = restored_engine(&boundary_file, "the armed engine");
    let (reference, reference_debug) = restored_engine(&boundary_file, "the untouched reference");
    assert_eq!(
        armed_debug, reference_debug,
        "the same bytes decode identically"
    );
    let reach_state: serde_json::Value =
        serde_json::from_str(&boundary_children[REACH]).expect("the reach child");
    assert_eq!(
        reach_state["occurrences"],
        serde_json::Value::from(u64::MAX - 1)
    );
    assert_eq!(
        reach_state["offlineEmitted"],
        serde_json::Value::Bool(false)
    );
    let health_state: serde_json::Value =
        serde_json::from_str(&boundary_children[HEALTH]).expect("the health child");
    assert_eq!(
        health_state["occurrences"],
        serde_json::Value::from(u64::MAX)
    );
    assert_eq!(
        health_state["lastKnownEnabled"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(
        health_state["lastKnownFailing"],
        serde_json::Value::Bool(false)
    );

    // The failing view with a distinct bad reach: the reach fact candidate
    // mints into the draft, the health fact refuses at the ceiling.
    let mut failing_view = combined_report();
    with_reach(&mut failing_view, unauthorized_reach());
    let bytes = read_file(&boundary_file);
    let error = try_check(&mut armed, &failing_view, 301_000, 35)
        .expect_err("the failing view must refuse to wrap the health counter");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &armed,
        &reference,
        &bytes,
        &boundary_file,
        "the whole engine rolls back, reach candidate included",
    );

    // The control proves the very same reading really emits the platform
    // candidates, the reach fact at the ceiling and the health fact itself.
    let (mut control, control_debug) = restored_engine(&control_file, "the control engine");
    let control_children = child_texts_of(&canonical(&control));
    assert_ne!(
        control_debug, armed_debug,
        "the control holds its own counter"
    );
    let control_reach: serde_json::Value =
        serde_json::from_str(&control_children[REACH]).expect("the control reach child");
    assert_eq!(
        control_reach["occurrences"],
        serde_json::Value::from(u64::MAX - 1)
    );
    let control_health: serde_json::Value =
        serde_json::from_str(&control_children[HEALTH]).expect("the control health child");
    assert_eq!(
        control_health["occurrences"],
        serde_json::Value::from(u64::MAX - 1)
    );
    let control_batch = check(&mut control, &failing_view, 301_000, 35);
    expect_kinds(
        "the candidates, the reach fact and the failed fact emit on the control",
        &control_batch,
        &[
            InboxKind::Approval,
            InboxKind::Approval,
            InboxKind::Pressure,
            InboxKind::Platform,
            InboxKind::Update,
            InboxKind::Offline,
            InboxKind::BackupFailed,
        ],
    );
    let offline = as_offline(&control_batch, 5);
    assert_eq!(offline.occurrences, u64::MAX, "{offline:?}");
    let failed = as_backup_failed(&control_batch, 6);
    assert_eq!(failed.occurrences, u64::MAX, "{failed:?}");
    assert!(!failed.initial, "{failed:?}");

    // The control's minted MAX state (health now genuinely known failing at
    // the ceiling) crosses the file into a NEW engine, inspected
    // immediately, whose next known enabled→disabled flip refuses the wrap
    // atomically — the warn path behind genuinely minted history.
    let chained_frame = canonical(&control);
    assert_declared_shape(&chained_frame, "the chained frame");
    rewrite(&control_file, &chained_frame);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&control_file),
        0o600,
        "the rewrite stays owner-only"
    );
    let (mut chained, chained_debug) = restored_engine(&control_file, "the chained engine");
    assert_eq!(
        chained_debug,
        debug_of(&control),
        "the minted control state, whole"
    );
    let mut disabled_view = combined_report();
    with_backups(&mut disabled_view, disabled_backups());
    with_reach(&mut disabled_view, store_refused_reach());
    let bytes = read_file(&control_file);
    let error = try_check(&mut chained, &disabled_view, 361_000, 36)
        .expect_err("the chained warn flip must refuse to wrap too");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &chained,
        &control,
        &bytes,
        &control_file,
        "the chained rollback is atomic",
    );
}

/// The full health counter refuses the known enabled→disabled flip with the
/// actual [`EngineError::CounterExhausted`]: the boundary frame is the real
/// history's export with only the health counter declared at `u64::MAX`
/// (enabled, genuinely known failing — the episode the history minted),
/// restored from the owned 0600 file into a genuinely NEW engine and
/// inspected immediately. The non-overflow control — the identical frame at
/// `u64::MAX - 1` — proves the very same reading really emits the earlier
/// approval candidate and the warn fact itself at the ceiling.
#[test]
fn health_max_refuses_the_warn_flip_with_a_would_emit_control() {
    let dir = owned_dir();
    let boundary_file = boundary_path(&dir);
    let control_file = control_path(&dir);

    // The real history: the first offline fact, then the non-confirming
    // store refusal — the health episode genuinely known failing at its
    // genuine counter of one, the reach latched with no pending.
    let mut real = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let mut pending = combined_report();
    with_reach(&mut pending, unreachable_reach());
    expect_empty(
        "the baseline is clean",
        &check(&mut real, &scripted_base(), 1_000, 40),
    );
    expect_kinds(
        "the combined reading emits the documented group order",
        &check(&mut real, &pending, 61_000, 41),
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
    confirm_offline(&mut real, 121_000, 42);
    let mut refused = combined_report();
    with_reach(&mut refused, store_refused_reach());
    expect_empty(
        "the store refusal only interrupts, unemitted",
        &check(&mut real, &refused, 181_000, 43),
    );
    let real_frame = canonical(&real);
    let real_children = child_texts_of(&real_frame);

    // DECLARED TRUSTED BOUNDARY INPUT: only the health counter literal
    // moves, 1 -> u64::MAX. The reach child rides verbatim.
    let swaps = [(HEALTH, 1_u64, u64::MAX)];
    let boundary = boundary_frame(&real_frame, &swaps, "the warn MAX frame");
    let boundary_children = boundary_texts(&real_children, &swaps, "the warn MAX texts");
    assert_swapped_slots_only(
        &real_children,
        &boundary_children,
        &[HEALTH],
        "only the health counter moved",
    );
    write_first(&boundary_file, &boundary);
    let control_swaps = [(HEALTH, 1_u64, u64::MAX - 1)];
    let control = boundary_frame(&real_frame, &control_swaps, "the warn control frame");
    write_first(&control_file, &control);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&boundary_file),
        0o600,
        "the boundary file is owner-only"
    );
    #[cfg(unix)]
    assert_eq!(
        file_mode(&control_file),
        0o600,
        "the control file is owner-only"
    );

    let (mut armed, armed_debug) = restored_engine(&boundary_file, "the armed engine");
    let (reference, reference_debug) = restored_engine(&boundary_file, "the untouched reference");
    assert_eq!(
        armed_debug, reference_debug,
        "the same bytes decode identically"
    );
    let health_state: serde_json::Value =
        serde_json::from_str(&boundary_children[HEALTH]).expect("the health child");
    assert_eq!(
        health_state["occurrences"],
        serde_json::Value::from(u64::MAX)
    );
    assert_eq!(
        health_state["lastKnownEnabled"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(
        health_state["lastKnownFailing"],
        serde_json::Value::Bool(true)
    );

    // The known enabled→disabled flip with a new approval subject: the
    // approval candidate mints into the draft, the warn refuses at the
    // ceiling.
    let mut disabled_view = combined_report();
    with_plans(&mut disabled_view, vec![a_plan(), b_plan(), c_plan()]);
    with_backups(&mut disabled_view, disabled_backups());
    with_reach(&mut disabled_view, store_refused_reach());
    let bytes = read_file(&boundary_file);
    let error = try_check(&mut armed, &disabled_view, 241_000, 44)
        .expect_err("the warn flip must refuse to wrap the health counter");
    assert!(
        matches!(error, EngineError::CounterExhausted),
        "the coded unit: {error:?}"
    );
    assert_untouched(
        &armed,
        &reference,
        &bytes,
        &boundary_file,
        "the whole engine rolls back, approval candidate included",
    );

    // The control proves the very same reading really emits the earlier
    // approval candidate and the warn fact itself at the ceiling.
    let (mut control, control_debug) = restored_engine(&control_file, "the control engine");
    assert_ne!(
        control_debug, armed_debug,
        "the control holds its own counter"
    );
    let control_batch = check(&mut control, &disabled_view, 241_000, 44);
    expect_kinds(
        "the approval candidate and the warn emit on the control",
        &control_batch,
        &[InboxKind::Approval, InboxKind::Warn],
    );
    let warn = as_warn(&control_batch, 1);
    assert_eq!(warn.occurrences, u64::MAX, "{warn:?}");
    assert_eq!(warn.kind, InboxKind::Warn);
}
