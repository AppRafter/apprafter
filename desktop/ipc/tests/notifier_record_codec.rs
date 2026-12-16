// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-789: the private event-record byte codec's own tests, over ACTUAL
//! producers only. The accepted WI-788 record harness
//! (`notifier_record.rs`) is mounted whole as a PUBLIC child module — the
//! G524 lesson — so its fifteen record tests and the seventy-eight item
//! tests of its own `items_pipeline` mount ride along and stay
//! distinguishable because every test this file adds is named `codec_*`.
//! No mounted source is copied, edited or suppressed.
//!
//! Every business fact here comes out of the actual [`TargetEngine`] over
//! declared Core fixture reads through the scripted reader seam — the same
//! producer path the accepted harness uses — never a hand-built record.
//! The roundtrip is the real product path: `checkpoint` → ONE owned 0600
//! fixture file (`create_new`, then atomic replace, then read) →
//! `from_checkpoint` → IMMEDIATE whole-record identity/Debug/render checks
//! with the caller's own contexts BEFORE any normalizing call. No engine is
//! cloned into a restart, and no user store exists here — the fixture file
//! is declared synthetic test data under the system temp directory, removed
//! at the end.
//!
//! Privacy is tested over the WHOLE byte/record/wire stack: seeded JWT and
//! kubeconfig blocks across the free condition/problem/classification/backup
//! /integrity fields, both joined-field cases (a bare `token` label with a
//! bare value; the STRONG case whose reason itself carries a sensitive key
//! with a partial value and whose message carries the continuation — the
//! stored pair must escalate the REASON, not only the message), and the
//! bounded over-cap head. The encoded BYTES, the whole restored record and
//! the whole rendered item must carry none of the seeds. The update
//! candidate's and the backup stamp's RAW key strings in the bytes are the
//! DECLARED typed-identity exception: asserted present in the bytes and in
//! the restored identity subject, and absent from every wire word. Protocol
//! counterfactuals are positive-valid JSON per family (valid root/payload
//! with exactly one aspect mutated: each root key missing/null/wrong-typed,
//! duplicates, unknown keys, malformed UTF-8, trailing bytes, an unknown
//! version, a full positional array; per payload family duplicates, unknown
//! fields, missing required keys, enum tags in the object form, unknown or
//! non-string labels, required-nullable keys that are missing (null is a
//! value, absence never is — proven per nullable family), nested
//! registration map/duplicate/missing/array
//! cases, and the wrong states a capture could never produce). Every
//! refusal is the exact coded unit — no byte echo, no seeded unknown value
//! in any error text — and a failed decode leaves the record and its
//! encoding untouched. The fixture file is created owner-only from
//! creation (0600 on Unix, proven before any read) and the prior channel
//! tag restores both channels exactly, raw occurrence mark included.
//! Greek-free fixtures; no Cyrillic appears anywhere.

#[path = "notifier_record.rs"]
pub mod record_harness;

use std::convert::Infallible;
use std::fs;
use std::path::PathBuf;
use std::process;

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, ProblemApp, PROBLEM_HORIZON_HOURS,
};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_desktop_ipc::{InboxId, InboxItem, InboxKind};

use cli_core::atomic_replace;
use cli_core::owner_only;

use record_harness::identity::{OccurrenceChannel, Subject};
use record_harness::items_pipeline::engine::{EventDraft, ObservationMode, TargetEngine};
use record_harness::items_pipeline::inputs::project_reading;
use record_harness::items_pipeline::items::RenderContext;
use record_harness::items_pipeline::platform::PlatformFact;
use record_harness::items_pipeline::reader;
use record_harness::record::{CapturedEvent, RecordCodecError};

/// The pipeline's own declared target: [`fixture_status`] answers for it,
/// so every engine, reading and scripted reader here agrees with it.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, the strict 3× gap threshold.
const CADENCE: u64 = 60_000;

const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";
/// The failing backup's raw `since` mark and the integrity occurrence mark.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The runner's raw last-success stamp: the valid completion baseline.
const STAMP_1: &str = "2026-10-16T08:00:00Z";
/// A strictly later last-success instant.
const STAMP_2: &str = "2026-10-16T09:00:00Z";
/// The `Synced` condition's raw mark on the bad stack.
const BAD_LTT: &str = "2026-02-02T00:00:00Z";
/// The `NodeDiskPressure` condition's raw mark.
const PRESSURE_LTT: &str = "2026-02-02T05:00:00Z";

/// The caller-owned render context's declared fixture values.
const CALLER_ID: &str = "inbox-wi789";
const CALLER_AT: u64 = 77_700_000_000;

/// A synthetic three-part JWT: token-shaped, declared test data.
const JWT_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJ3aTc4OSI6eyJzZWNyZXQiOjF9LmNvbnQ.wi789-secret-payload-tail";
/// The JWT seed's distinctive tail, safe to assert absence of.
const JWT_MARKER: &str = "wi789-secret-payload-tail";
/// A synthetic kubeconfig-shaped credential block: declared test data.
const KUBE_SEED: &str = "users:\n- name: k8s\n  user:\n    client_key_data: \
    wi789kubeconfig-secret-payload-MIIBdGVzdA==";
/// The kubeconfig seed's distinctive marker.
const KUBE_MARKER: &str = "wi789kubeconfig-secret-payload";
/// The joined-field case A's benign-looking bare KEY label.
const TOKEN_LABEL: &str = "token";
/// Case A's bare value: matches no redactor grammar alone.
const BARE_SECRET: &str = "SYNTHETIC-wi789-bare-secret-value";
/// The bare value's distinctive marker.
const BARE_SECRET_MARKER: &str = "wi789-bare-secret-value";
/// The STRONG case's reason: a sensitive key label WITH a partial value —
/// the reason alone fires the accepted redactor, so the stored pair must
/// escalate the reason itself, not only the message.
const STRONG_REASON: &str = "client_key_data: wi789-strong-partial-value";
/// The STRONG reason's distinctive partial-value marker.
const STRONG_PARTIAL_MARKER: &str = "wi789-strong-partial-value";
/// The STRONG case's continuation value in the message field.
const STRONG_CONTINUATION: &str = "wi789-strong-continuation-secret-tail";
/// The continuation's distinctive marker.
const STRONG_CONTINUATION_MARKER: &str = "wi789-strong-continuation-secret";
/// A long tail placed beyond the 160-scalar head bound.
const OVERLONG_MARKER: &str = "wi789-overlong-tail-secret";

/// The codec protocol's declared fixture target for crafted bytes.
const CODEC_TARGET: &str = "codec-target";

// ── Declared input builders (no recompute, no fabricated records) ───────

/// A pure core fixture read. Declared synthetic fixture data.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// Scripted input: overwrite the platform section with a known stack.
fn with_stack(report: &mut StatusReport, stack: PlatformStackView) {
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

/// Scripted input: overwrite the backups view.
fn with_backups(report: &mut StatusReport, view: BackupsView) {
    report.backups = Some(view);
}

/// The scenario's scripted base: the fixture read with the healthy platform
/// stack and backups enabled and working at [`STAMP_1`].
fn plain_base() -> StatusReport {
    let mut report = fixture_report();
    with_stack(&mut report, healthy_stack());
    with_backups(&mut report, working(STAMP_1));
    report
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

/// One actual [`HeldReconcile`] with the given raw cause words.
fn held(reason: &str, message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some(MARK_A.to_string()),
    }
}

/// The held problem row A, with the given raw cause words and registration.
fn held_row_reg(reason: &str, message: &str, registration: Option<AppRegistration>) -> ProblemApp {
    ProblemApp {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        registration,
        held: Some(held(reason, message)),
        newest: None,
        ledger_count: 0,
    }
}

/// The held problem row A without a registration.
fn held_row(reason: &str, message: &str) -> ProblemApp {
    held_row_reg(reason, message, None)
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

/// Only the `Synced` condition fires: it turns bad under Core's own
/// `Negative` polarity with the given raw reason.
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

// ── The scripted sampling seam and the actual producer step ─────────────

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
/// `read_sampled`, then `project_reading`, then the actual engine as one
/// actual check.
fn check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Vec<EventDraft> {
    // The WHOLE source is caller-owned: the actual producer path must
    // answer on every call without ever mutating it.
    let source_before = report.clone();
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
    let drafts = engine
        .observe(
            &project_reading(&sampled.report, sampled.checked_at),
            found_at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
        .drafts;
    assert_eq!(
        *report, source_before,
        "the actual producer path left the whole source report untouched"
    );
    drafts
}

/// One seeded scenario: a silent baseline read over the clean base, then
/// the same base with `change` applied, through one actual engine. Answers
/// the changed read's drafts.
fn seeded(change: impl FnOnce(&mut StatusReport)) -> Vec<EventDraft> {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = plain_base();
    let silent = check(&mut engine, &base, 1_000, 1_000);
    assert!(
        silent.is_empty(),
        "the first reached read baselines silently"
    );
    let mut changed = base.clone();
    change(&mut changed);
    check(&mut engine, &changed, 61_000, 2_000)
}

/// The one draft of the given kind, cloned out of the producer's drafts.
fn one_of(drafts: &[EventDraft], kind: InboxKind) -> EventDraft {
    let matches: Vec<&EventDraft> = drafts.iter().filter(|d| d.kind() == kind).collect();
    assert_eq!(matches.len(), 1, "exactly one draft of the kind");
    matches[0].clone()
}

// ── Roundtrip, render and cleanliness helpers ────────────────────────────

/// The ONE owned fixture directory, inside this worker's own gitignored
/// target tree: created NEW and owner-only through the accepted helper.
/// A collision fails without trusting, following or deleting an old path.
fn fixture_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../target/wi789-codec-fixture-{}", process::id()));
    owner_only::create_dir(&dir).expect("a new owned fixture directory, never a reused path");
    assert_owned_dir(&dir);
    dir
}

/// The owned directory's owner-only proof: on Unix the actual mode must be
/// exactly 0700. The portable helper is used on every platform; a metadata
/// existence check alone does not certify a non-Unix ownership policy.
#[cfg(unix)]
fn assert_owned_dir(dir: &PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(dir)
        .expect("the owned fixture directory exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "the owned fixture directory is 0700");
}

#[cfg(not(unix))]
fn assert_owned_dir(dir: &PathBuf) {
    fs::metadata(dir).expect("the owned fixture directory exists");
}

/// The ONE owned fixture file for this run, inside the owned directory: a
/// fresh per-run name created NEW through the accepted
/// [`owner_only::create_new`] — 0600 at open, so ownership holds BEFORE the
/// first byte — and later replaced through the accepted
/// [`atomic_replace`] (owner-only temp, fsync, rename). A name collision
/// is an honest failure, never an unlink of an unproven file.
fn fixture_path() -> PathBuf {
    fixture_dir().join(format!("codec-{}.bin", process::id()))
}

/// The fixture file's owner-only proof (on Unix the exact mode; see
/// [`assert_owned_dir`] for the portability shape).
#[cfg(unix)]
fn assert_owned_mode(path: &PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)
        .expect("the fixture exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the fixture is owned 0600");
}

#[cfg(not(unix))]
fn assert_owned_mode(path: &PathBuf) {
    fs::metadata(path).expect("the fixture exists");
}

/// First write: create_new through the accepted owner-only helper, the
/// mode proven BEFORE anything is written, then the bytes through that
/// same handle and the mode proven again after.
fn create_owned(path: &PathBuf, bytes: &[u8]) {
    use std::io::Write;
    let mut file = owner_only::create_new(path).expect("the owned fixture file is created new");
    assert_owned_mode(path);
    file.write_all(bytes).expect("the bytes are written");
    file.sync_all().expect("the bytes are durable");
    assert_owned_mode(path);
}

/// Later writes: the accepted atomic replace over the SAME owned file,
/// then the replaced file's mode is proven.
fn replace_owned(path: &PathBuf, bytes: &[u8]) {
    atomic_replace(path, bytes, "wi789-codec", None).expect("the owned replace is atomic");
    assert_owned_mode(path);
}

/// The real product path: checkpoint → the ONE owned 0600 fixture file
/// (create_new first, atomic replace after) → read → from_checkpoint.
fn roundtrip_through_file(captured: &CapturedEvent, path: &PathBuf, first: bool) -> CapturedEvent {
    let bytes = captured.checkpoint().expect("the record encodes");
    assert!(!bytes.is_empty(), "the bytes are a real output");
    if first {
        create_owned(path, &bytes);
    } else {
        replace_owned(path, &bytes);
    }
    assert_owned_mode(path);
    let read = fs::read(path).expect("the fixture is read back");
    CapturedEvent::from_checkpoint(&read).expect("the bytes restore")
}

/// The plain caller-owned render context.
fn plain_context() -> RenderContext<'static> {
    RenderContext {
        id: InboxId(CALLER_ID.to_string()),
        at: CALLER_AT,
        read: false,
        after_gap: None,
        registration: None,
    }
}

/// Whole-item inspection: BOTH whole-value forms — the frozen serialization
/// and the Debug spelling — plus every string field individually, must
/// nowhere carry any marker; the title stays a real output.
fn assert_item_clean(item: &InboxItem, markers: &[&str]) {
    let serialized = serde_json::to_string(item).expect("the frozen InboxItem serializes");
    let debug = format!("{item:?}");
    for marker in markers {
        assert!(
            !serialized.contains(marker),
            "serialized item carries seed material"
        );
        assert!(!debug.contains(marker), "Debug item carries seed material");
        assert!(!item.id.0.contains(marker), "the id carries seed material");
        assert!(
            !item.target.contains(marker),
            "the target carries seed material"
        );
        assert!(
            !item.title.contains(marker),
            "the title carries seed material"
        );
        assert!(
            !item.body.contains(marker),
            "the body carries seed material"
        );
    }
    assert!(!item.title.is_empty(), "the title is a real output");
}

/// The full byte/record/wire guard for one captured event: the encoded
/// bytes carry no marker (raw or JSON-escaped), the restored record is
/// whole-equal to the captured one (identity first, then the entire Debug),
/// carries no marker itself, and its wire equals the captured wire and is
/// clean. Answers the restored render.
fn assert_clean_roundtrip(captured: &CapturedEvent, markers: &[&str]) -> InboxItem {
    let bytes = captured.checkpoint().expect("the record encodes");
    assert!(!bytes.is_empty(), "the bytes are a real output");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    let escaped: Vec<String> = markers
        .iter()
        .map(|marker| serde_json::to_string(marker).expect("the marker escapes"))
        .collect();
    for marker in markers {
        assert!(
            !text.contains(marker),
            "encoded bytes carry raw seed material"
        );
    }
    for escaped_marker in &escaped {
        assert!(
            !text.contains(escaped_marker.as_str()),
            "encoded bytes carry escaped seed material"
        );
    }
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the restored identity is the ORIGINAL typed identity"
    );
    let debug = format!("{decoded:?}");
    assert_eq!(debug, format!("{captured:?}"), "the whole restored record");
    for marker in markers {
        assert!(
            !debug.contains(marker),
            "the restored record carries seed material"
        );
    }
    let item = decoded
        .render(&plain_context())
        .expect("a same-world context renders");
    let expected = captured
        .render(&plain_context())
        .expect("a same-world context renders");
    assert_eq!(item, expected, "the restored wire equals the captured wire");
    assert_item_clean(&item, markers);
    item
}

/// The frozen wire kind behind a root kind label, for the crafted-bytes
/// positive decodes.
fn kind_of(label: &str) -> InboxKind {
    match label {
        "approval" => InboxKind::Approval,
        "degraded" => InboxKind::Degraded,
        "recovered" => InboxKind::Recovered,
        "platform" => InboxKind::Platform,
        "pressure" => InboxKind::Pressure,
        "update" => InboxKind::Update,
        "backup" => InboxKind::Backup,
        "backup_failed" => InboxKind::BackupFailed,
        "integrity_failed" => InboxKind::IntegrityFailed,
        "warn" => InboxKind::Warn,
        "offline" => InboxKind::Offline,
        "back_online" => InboxKind::BackOnline,
        "gap" => InboxKind::Gap,
        other => panic!("unhandled kind label {other}"),
    }
}

/// One JSON object from ordered key/value pairs, values as raw JSON text.
fn payload_text(pairs: &[(&str, &str)]) -> String {
    let inner: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("\"{key}\":{value}"))
        .collect();
    format!("{{{}}}", inner.join(","))
}

/// One key/value pair as raw JSON text.
fn kv(key: &str, value: &str) -> String {
    format!("\"{key}\":{value}")
}

/// The crafted V1 root from ordered key/value parts.
fn root_from(parts: &[String]) -> String {
    format!("{{{}}}", parts.join(","))
}

/// The valid V1 root for a payload family: the five keys, nothing else.
fn root_with_payload(kind: &str, payload: &str) -> String {
    let escaped = serde_json::to_string(payload).expect("the payload text escapes");
    root_from(&[
        kv("version", "1"),
        kv(
            "target",
            &serde_json::to_string(CODEC_TARGET).expect("escapes"),
        ),
        kv("kind", &format!("\"{kind}\"")),
        kv("foundAt", "42"),
        kv("payload", &escaped),
    ])
}

/// The degraded family's valid payload pairs.
fn degraded_pairs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("namespace", "\"shop\""),
        ("name", "\"shop-1\""),
        ("source", "\"held\""),
        ("occurrence", "\"2026-10-16T10:00:00Z\""),
        ("reason", "\"ProgressDeadlineExceeded\""),
        ("message", "\"rollout stuck\""),
        ("registration", "null"),
        ("namingFailed", "false"),
    ]
}

/// The seeded unknown member's KEY: a declared synthetic JWT string used
/// AS a JSON object key, escaped through serde_json (never hand-built).
fn unknown_key_json() -> String {
    serde_json::to_string(JWT_SEED).expect("the unknown key escapes")
}

/// The seeded unknown member's VALUE: a declared synthetic kubeconfig
/// block, escaped through serde_json so its newlines ride properly.
fn unknown_value_json() -> String {
    serde_json::to_string(KUBE_SEED).expect("the unknown value escapes")
}

/// The complete unknown member as raw JSON text for splicing into a
/// positive-valid object.
fn unknown_member() -> String {
    format!("{}:{}", unknown_key_json(), unknown_value_json())
}

/// Validates only the fixture, never the bytes passed to the codec: one
/// extra seeded member on an otherwise unchanged named object. A syntax
/// error must fail here, not masquerade as an unknown-field refusal.
fn assert_unknown_member_fixture(text: &str, base: &str) {
    let mut parsed: serde_json::Value =
        serde_json::from_str(text).expect("the unknown-member fixture must be valid JSON");
    let original: serde_json::Value =
        serde_json::from_str(base).expect("the fixture's base must be valid JSON");
    let fields = parsed
        .as_object_mut()
        .expect("the unknown-member fixture is a named object");
    assert_eq!(
        fields.remove(JWT_SEED),
        Some(serde_json::Value::String(KUBE_SEED.to_string())),
        "the actual input carries the seeded key and value"
    );
    assert_eq!(parsed, original, "all normal base fields remain unchanged");
}

// ── The thirteen-kind roundtrip through the ONE owned 0600 file ─────────

/// All thirteen producer drafts: checkpoint → ONE owned 0600 fixture file
/// (create_new, then atomic replace) → read → NEW from_checkpoint →
/// IMMEDIATE whole-record identity/Debug equality and render equality over
/// six caller contexts — before any normalizing call — and the fixture
/// stays owned 0600 throughout.
#[test]
fn codec_all_thirteen_roundtrip_exact_through_one_owned_0600_file() {
    let drafts = record_harness::items_pipeline::pipeline();
    assert_eq!(drafts.len(), 13, "one draft per frozen kind");
    let kinds: Vec<InboxKind> = drafts.iter().map(EventDraft::kind).collect();
    let mut seen = std::collections::HashSet::new();
    for kind in &kinds {
        assert!(seen.insert(*kind), "kinds are distinct");
    }

    let gap_fact = match drafts.iter().find(|d| d.kind() == InboxKind::Gap) {
        Some(EventDraft::Gap(fact)) => fact.clone(),
        other => panic!("the pipeline carries one gap fact, got {other:?}"),
    };
    let registration = AppRegistration {
        application: Some("shop-app".to_string()),
        environment: Some("prod".to_string()),
    };

    let path = fixture_path();

    let mut first = true;
    for draft in &drafts {
        let label = format!("{:?}", draft.kind());
        let captured = CapturedEvent::capture(draft);
        let decoded = roundtrip_through_file(&captured, &path, first);
        first = false;
        // IMMEDIATE whole-record checks, before any normalizing call:
        assert_eq!(
            decoded.identity(),
            captured.identity(),
            "{label}: the ORIGINAL typed identity"
        );
        assert_eq!(
            format!("{decoded:?}"),
            format!("{captured:?}"),
            "{label}: the whole restored record"
        );
        let contexts = [
            RenderContext {
                id: InboxId(CALLER_ID.to_string()),
                at: CALLER_AT,
                read: false,
                after_gap: None,
                registration: None,
            },
            RenderContext {
                id: InboxId(CALLER_ID.to_string()),
                at: CALLER_AT,
                read: true,
                after_gap: None,
                registration: None,
            },
            RenderContext {
                id: InboxId(CALLER_ID.to_string()),
                at: 0,
                read: false,
                after_gap: None,
                registration: None,
            },
            RenderContext {
                id: InboxId(CALLER_ID.to_string()),
                at: u64::MAX,
                read: true,
                after_gap: None,
                registration: None,
            },
            RenderContext {
                id: InboxId("id with  spaces\nand \u{7} bell".to_string()),
                at: CALLER_AT,
                read: false,
                after_gap: None,
                registration: None,
            },
            RenderContext {
                id: InboxId(CALLER_ID.to_string()),
                at: CALLER_AT,
                read: false,
                after_gap: Some(&gap_fact),
                registration: Some(&registration),
            },
        ];
        for ctx in &contexts {
            let expected = captured.render(ctx).expect("a same-world context renders");
            let actual = decoded.render(ctx).expect("a same-world context renders");
            assert_eq!(actual, expected, "{label}: the rendered item");
            let again = decoded.render(ctx).expect("rendering is repeatable");
            assert_eq!(again, expected, "{label}: the second render");
        }
    }
    assert!(!first, "all thirteen went through the owned file");
    assert_owned_mode(&path);
    // Only paths created by this test are removed, without recursion.
    fs::remove_file(&path).expect("remove the owned fixture file");
    fs::remove_dir(path.parent().expect("the owned fixture directory"))
        .expect("remove the now-empty owned directory");
}

// ── Seeded single-field privacy over bytes, record and wire ─────────────

/// A degraded cause whose message carries a synthetic JWT: the raw fact
/// carries the seed, and the encoded bytes, the whole restored record and
/// the whole rendered item carry none of it.
#[test]
fn codec_seeded_degraded_jwt_is_absent_from_bytes_record_and_wire() {
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row("ProgressDeadlineExceeded", JWT_SEED)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.message.contains(JWT_MARKER),
        "the raw source fact carries the seeded JWT"
    );
    assert_eq!(fact.reason, "ProgressDeadlineExceeded", "the typed reason");
    let captured = CapturedEvent::capture(&degraded);
    let item = assert_clean_roundtrip(&captured, &[JWT_MARKER]);
    assert!(
        item.body.contains("[redacted]"),
        "the body carries the accepted redactor's marker"
    );
}

/// A degraded cause carrying a whole kubeconfig-shaped credential block is
/// suppressed from bytes, record and wire the same way.
#[test]
fn codec_seeded_degraded_kubeconfig_is_absent_from_bytes_record_and_wire() {
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![held_row("ProgressDeadlineExceeded", KUBE_SEED)],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.message.contains(KUBE_MARKER),
        "the raw source fact carries the seeded kubeconfig block"
    );
    let captured = CapturedEvent::capture(&degraded);
    assert_clean_roundtrip(&captured, &[KUBE_MARKER]);
}

/// A platform condition whose reason carries the JWT is suppressed from
/// bytes, record and wire.
#[test]
fn codec_seeded_condition_reason_jwt_is_absent_from_bytes_record_and_wire() {
    let drafts = seeded(|report| with_stack(report, synced_stack(JWT_SEED)));
    let platform = one_of(&drafts, InboxKind::Platform);
    let EventDraft::Platform(PlatformFact::Condition(fact)) = &platform else {
        panic!("expected the platform condition fact");
    };
    assert!(
        fact.reason.contains(JWT_MARKER),
        "the raw source fact carries the seeded JWT in the reason"
    );
    assert_eq!(fact.condition_type, "Synced", "the typed condition key");
    let captured = CapturedEvent::capture(&platform);
    assert_clean_roundtrip(&captured, &[JWT_MARKER]);
}

/// A pressure condition whose message carries the kubeconfig block is
/// suppressed from bytes, record and wire.
#[test]
fn codec_seeded_pressure_message_kubeconfig_is_absent_from_bytes_record_and_wire() {
    let drafts = seeded(|report| with_stack(report, pressure_stack(KUBE_SEED)));
    let pressure = one_of(&drafts, InboxKind::Pressure);
    let EventDraft::Platform(PlatformFact::Condition(fact)) = &pressure else {
        panic!("expected the pressure condition fact");
    };
    assert!(
        fact.message.contains(KUBE_MARKER),
        "the raw source fact carries the seeded block in the message"
    );
    let captured = CapturedEvent::capture(&pressure);
    assert_clean_roundtrip(&captured, &[KUBE_MARKER]);
}

/// An approval classification carrying the kubeconfig block is suppressed
/// from bytes, record and wire while the plan's typed identity rides.
#[test]
fn codec_seeded_classification_kubeconfig_is_absent_from_bytes_record_and_wire() {
    let drafts = seeded(|report| {
        with_plans(report, vec![plan(A_NS, B_NAME, B_MARK, KUBE_SEED)]);
    });
    let approval = one_of(&drafts, InboxKind::Approval);
    let EventDraft::Approval(fact) = &approval else {
        panic!("expected the approval fact");
    };
    assert!(
        fact.classification
            .as_deref()
            .unwrap_or_default()
            .contains(KUBE_MARKER),
        "the raw source fact carries the seeded classification"
    );
    let captured = CapturedEvent::capture(&approval);
    let item = assert_clean_roundtrip(&captured, &[KUBE_MARKER]);
    assert!(
        item.body.contains(A_NS),
        "the identity rides the body verbatim"
    );
}

/// Failing-backup and integrity reasons carrying the JWT are suppressed
/// from bytes, both restored records and both wires in one produced read.
#[test]
fn codec_seeded_backup_and_integrity_reasons_are_absent_from_bytes_records_and_wire() {
    let drafts = seeded(|report| with_backups(report, failing(JWT_SEED, MARK_A, true)));
    let backup_failed = one_of(&drafts, InboxKind::BackupFailed);
    let integrity = one_of(&drafts, InboxKind::IntegrityFailed);
    let EventDraft::BackupFailed(fact) = &backup_failed else {
        panic!("expected the backup-failed fact");
    };
    let EventDraft::IntegrityFailed(integrity_fact) = &integrity else {
        panic!("expected the integrity fact");
    };
    assert!(
        fact.reason.contains(JWT_MARKER),
        "the raw backup-failed fact carries the seeded reason"
    );
    assert!(
        integrity_fact.reason.contains(JWT_MARKER),
        "the raw integrity fact carries the seeded reason"
    );
    let captured = CapturedEvent::capture(&backup_failed);
    assert_clean_roundtrip(&captured, &[JWT_MARKER]);
    let captured = CapturedEvent::capture(&integrity);
    assert_clean_roundtrip(&captured, &[JWT_MARKER]);
}

// ── The two joined-field cases over bytes ────────────────────────────────

/// Case A: a bare `token` label in the reason and a bare value in the
/// message. The bare value must not ride the bytes, the restored record or
/// the wire even though the wire was already clean; the stored pair rests
/// escalated to the single marker.
#[test]
fn codec_joined_token_label_and_bare_value_never_ride_the_bytes() {
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row(TOKEN_LABEL, BARE_SECRET)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert_eq!(fact.reason, TOKEN_LABEL, "the raw label rides the fact");
    assert!(
        fact.message.contains(BARE_SECRET_MARKER),
        "the raw bare value rides the fact"
    );
    let captured = CapturedEvent::capture(&degraded);
    let item = assert_clean_roundtrip(&captured, &[BARE_SECRET_MARKER]);
    assert!(
        !item.body.is_empty(),
        "the stored pair still renders a real body"
    );
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    // The payload rides the root as JSON TEXT, so its quotes are escaped
    // once more inside the bytes:
    let embedded = format!("\\\"reason\\\":\\\"{}\\\"", fact.reason);
    assert!(
        text.contains(embedded.as_str()),
        "the bare label itself is context and may rest; only the value is a seed"
    );
}

/// The STRONG continuation case: the reason ITSELF carries a sensitive key
/// label with a partial value and the message carries the value's
/// continuation. The stored pair must escalate the REASON (the label is
/// gone from the stored shape, not only the message), so the partial
/// value, the continuation and the label itself ride neither the bytes,
/// the restored record nor the wire.
#[test]
fn codec_strong_reason_partial_value_and_continuation_never_ride_the_bytes() {
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row(STRONG_REASON, STRONG_CONTINUATION)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.reason.contains(STRONG_PARTIAL_MARKER) && fact.reason.contains("client_key_data"),
        "the raw reason carries the sensitive key with its partial value"
    );
    assert!(
        fact.message.contains(STRONG_CONTINUATION_MARKER),
        "the raw message carries the continuation"
    );
    let captured = CapturedEvent::capture(&degraded);
    let item = assert_clean_roundtrip(
        &captured,
        &[
            STRONG_PARTIAL_MARKER,
            STRONG_CONTINUATION_MARKER,
            "client_key_data",
        ],
    );
    assert!(
        !item.body.is_empty(),
        "the escalated pair still renders a real body"
    );
    assert!(
        item.body.contains("[redacted]"),
        "the body carries the accepted redactor's marker"
    );
    // The escalation proof over the RESTORED record: the reason's own
    // marker is gone — the REASON escalated, not only the message.
    let bytes = captured.checkpoint().expect("the record encodes");
    let restored = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    let debug = format!("{restored:?}");
    assert!(
        !debug.contains(STRONG_PARTIAL_MARKER) && !debug.contains("client_key_data"),
        "the restored pair escalated the reason itself"
    );
    assert!(
        debug.contains("[redacted]"),
        "the restored record rests as the single marker"
    );
    // And the restored render equals the factory render of the same
    // stored shape, so nothing benign was restored either.
    let expected = captured.render(&plain_context()).expect("renders");
    assert_eq!(
        restored.render(&plain_context()).expect("renders"),
        expected,
        "the restored wire equals the captured wire"
    );
}

// ── The two declared RAW typed-identity exceptions over bytes ───────────

/// The update candidate: the RAW version key rides the ENCODED BYTES and
/// the restored identity subject as the DECLARED B36 typed-identity
/// exception, while the restored payload's display copy and every wire
/// word stay redacted and clean.
#[test]
fn codec_update_candidate_raw_key_rides_bytes_as_the_marked_identity_exception() {
    let drafts = seeded(|report| with_upgrade(report, JWT_SEED));
    let update = one_of(&drafts, InboxKind::Update);
    let EventDraft::Platform(PlatformFact::Update(fact)) = &update else {
        panic!("expected the update fact");
    };
    assert!(
        fact.candidate.contains(JWT_MARKER),
        "the raw source fact carries the seeded candidate"
    );
    let captured = CapturedEvent::capture(&update);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    // THE DECLARED EXCEPTION, asserted explicitly: the raw typed key rides
    // the bytes — this is the identity, not a free payload field.
    assert!(
        text.contains(JWT_SEED),
        "the raw candidate key rides the bytes as the declared typed-identity exception"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the restored identity keeps the raw key exactly"
    );
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::Update { candidate } if candidate == JWT_SEED
        ),
        "the restored subject keeps the raw candidate, the declared typed-key exception"
    );
    assert_eq!(
        format!("{decoded:?}"),
        format!("{captured:?}"),
        "the whole restored record (the identity's raw key included)"
    );
    assert!(
        format!("{decoded:?}").contains(JWT_MARKER),
        "the raw key rides the identity's Debug — the same declared exception"
    );
    let item = decoded
        .render(&plain_context())
        .expect("a same-world context renders");
    assert_item_clean(&item, &[JWT_MARKER]);
    assert!(
        item.title.contains("[redacted]"),
        "the display copy rests redacted"
    );
    assert_eq!(item.target, TARGET, "the typed target rides verbatim");
}

/// The backup stamp: the RAW last-success key rides the ENCODED BYTES and
/// the restored identity subject as the DECLARED typed-identity exception,
/// spelled exactly as the runner wrote it.
#[test]
fn codec_backup_stamp_raw_key_rides_bytes_as_the_marked_identity_exception() {
    let drafts = seeded(|report| with_backups(report, working(STAMP_2)));
    let backup = one_of(&drafts, InboxKind::Backup);
    let EventDraft::Backup(fact) = &backup else {
        panic!("expected the backup fact");
    };
    assert_eq!(fact.last_success, STAMP_2, "the raw stamp rides the fact");
    let captured = CapturedEvent::capture(&backup);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    // THE DECLARED EXCEPTION, asserted explicitly:
    assert!(
        text.contains(STAMP_2),
        "the raw last-success key rides the bytes as the declared typed-identity exception"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the restored identity keeps the raw stamp exactly"
    );
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::Completion { last_success } if last_success == STAMP_2
        ),
        "the restored subject keeps the raw stamp, never re-spelled"
    );
    assert_eq!(
        format!("{decoded:?}"),
        format!("{captured:?}"),
        "the whole restored record"
    );
    let item = decoded
        .render(&plain_context())
        .expect("a same-world context renders");
    assert_item_clean(&item, &[]);
    assert!(!item.title.is_empty(), "the title is a real output");
}

// ── Root protocol counterfactuals ────────────────────────────────────────

/// Each root key missing, null, wrong-typed, duplicated or unknown; bytes
/// that are not JSON, not UTF-8, empty or trailing-garbage; an unknown
/// version; and a full valid positional array — each refused with its
/// exact coded unit, and no error text echoes the seeded unknown key.
#[test]
fn codec_root_counterfactuals_refuse_with_coded_units() {
    let payload = payload_text(&degraded_pairs());
    let escaped = serde_json::to_string(payload.as_str()).expect("the payload escapes");
    let valid = root_from(&[
        kv("version", "1"),
        kv(
            "target",
            &serde_json::to_string(CODEC_TARGET).expect("escapes"),
        ),
        kv("kind", "\"degraded\""),
        kv("foundAt", "42"),
        kv("payload", &escaped),
    ]);
    let decoded = CapturedEvent::from_checkpoint(valid.as_bytes()).expect("the valid root decodes");
    assert_eq!(decoded.identity().target(), CODEC_TARGET, "the root target");
    assert_eq!(
        decoded.identity().kind(),
        InboxKind::Degraded,
        "the root kind label selects the family"
    );
    assert_eq!(
        decoded.identity().subject(),
        &Subject::AppOccurrence {
            namespace: "shop".to_string(),
            name: "shop-1".to_string(),
            channel: OccurrenceChannel::Held,
            occurrence: "2026-10-16T10:00:00Z".to_string(),
        },
        "the payload DTO fields rebuild the typed subject"
    );

    let target_json = serde_json::to_string(CODEC_TARGET).expect("escapes");
    let mut cases: Vec<(String, RecordCodecError)> = Vec::new();
    // Each key missing:
    for drop_key in ["version", "target", "kind", "foundAt", "payload"] {
        let parts: Vec<String> = [
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]
        .into_iter()
        .filter(|part| !part.starts_with(&format!("\"{drop_key}\":")))
        .collect();
        cases.push((root_from(&parts), RecordCodecError::InvalidEncoding));
    }
    // Each key null:
    let with_null = |key: &str| {
        root_from(&[
            kv("version", if key == "version" { "null" } else { "1" }),
            kv(
                "target",
                if key == "target" {
                    "null"
                } else {
                    target_json.as_str()
                },
            ),
            kv(
                "kind",
                if key == "kind" {
                    "null"
                } else {
                    "\"degraded\""
                },
            ),
            kv("foundAt", if key == "foundAt" { "null" } else { "42" }),
            kv(
                "payload",
                if key == "payload" {
                    "null"
                } else {
                    escaped.as_str()
                },
            ),
        ])
    };
    for key in ["version", "target", "kind", "foundAt", "payload"] {
        cases.push((with_null(key), RecordCodecError::InvalidEncoding));
    }
    // Each key wrong-typed:
    cases.push((
        root_from(&[
            kv("version", "\"1\""),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", "42"),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "42"),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "\"42\""),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", "42"),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    // Duplicate keys (both values valid, the SECOND occurrence refused):
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    // Duplicates of the remaining required keys — all five, verbatim:
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    // Unknown key:
    cases.push((
        root_from(&[
            kv("version", "1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
            kv("codecUnknown", "1"),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    // Unknown versions:
    cases.push((
        root_from(&[
            kv("version", "2"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::UnsupportedVersion,
    ));
    cases.push((
        root_from(&[
            kv("version", "99999999999"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::UnsupportedVersion,
    ));
    // Not-a-version shapes stay encoding refusals:
    cases.push((
        root_from(&[
            kv("version", "-1"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));
    cases.push((
        root_from(&[
            kv("version", "1.5"),
            kv("target", &target_json),
            kv("kind", "\"degraded\""),
            kv("foundAt", "42"),
            kv("payload", &escaped),
        ]),
        RecordCodecError::InvalidEncoding,
    ));

    for (root, expected) in &cases {
        let _: serde_json::Value =
            serde_json::from_str(root).expect("each root counterfactual is valid JSON");
        let error =
            CapturedEvent::from_checkpoint(root.as_bytes()).expect_err("the mutated root refuses");
        assert_eq!(&error, expected, "root {root} refuses as coded");
        let spelled = format!("{error:?}");
        assert!(
            !spelled.contains("codecUnknown") && !spelled.contains(CODEC_TARGET),
            "the coded unit echoes nothing"
        );
    }

    // A full valid positional array instead of the named map:
    let array = format!("[1,{target_json},\"degraded\",42,{escaped}]");
    let error =
        CapturedEvent::from_checkpoint(array.as_bytes()).expect_err("the positional array refuses");
    assert_eq!(error, RecordCodecError::InvalidEncoding);

    // Malformed UTF-8 bytes: a stray non-UTF-8 byte inside the target.
    let mut raw = valid.clone().into_bytes();
    let needle = b"codec-target";
    let position = raw
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("the target bytes")
        + 5;
    raw.insert(position, 0xFF);
    let error = CapturedEvent::from_checkpoint(&raw).expect_err("malformed UTF-8 refuses");
    assert_eq!(error, RecordCodecError::InvalidEncoding);

    // The seeded unknown KEY and VALUE at ROOT level — declared synthetic
    // JWT/kubeconfig strings, JSON-escaped through serde_json — spliced
    // verbatim into an otherwise valid, base-unchanged root. Positive
    // preconditions first, then the actual coded unit, then the no-echo
    // proof:
    let mut seeded_root = valid.clone();
    seeded_root.insert_str(seeded_root.len() - 1, &format!(",{}", unknown_member()));
    assert_unknown_member_fixture(&seeded_root, &valid);
    assert!(
        seeded_root.contains(unknown_key_json().as_str())
            && seeded_root.contains(unknown_value_json().as_str()),
        "the seeded unknown member is present in the crafted root"
    );
    let error = CapturedEvent::from_checkpoint(seeded_root.as_bytes())
        .expect_err("the seeded root unknown key refuses");
    assert_eq!(error, RecordCodecError::InvalidEncoding);
    let spelled = format!("{error:?}");
    assert!(
        !spelled.contains(JWT_MARKER) && !spelled.contains(KUBE_MARKER),
        "the coded unit echoes neither seeded marker"
    );

    // Trailing garbage, empty input, whitespace only:
    let mut trailing = valid.clone().into_bytes();
    trailing.extend_from_slice(b" trailing");
    let error = CapturedEvent::from_checkpoint(&trailing).expect_err("trailing bytes refuse");
    assert_eq!(error, RecordCodecError::InvalidEncoding);
    let error = CapturedEvent::from_checkpoint(b"").expect_err("empty bytes refuse");
    assert_eq!(error, RecordCodecError::InvalidEncoding);
    let error = CapturedEvent::from_checkpoint(b" ").expect_err("whitespace refuses");
    assert_eq!(error, RecordCodecError::InvalidEncoding);
}

// ── Payload protocol counterfactuals, per family ────────────────────────

/// One payload family case: the root kind label, the valid pairs, and when
/// the family carries an internal enum tag, that tag's key and its object
/// form (the externally tagged hazard).
struct Family {
    kind: &'static str,
    pairs: Vec<(&'static str, &'static str)>,
    tag: Option<(&'static str, &'static str)>,
}

/// All thirteen families (the condition family twice: `Platform` and
/// `Pressure` share one DTO, the root kind carries which).
fn families() -> Vec<Family> {
    vec![
        Family {
            kind: "approval",
            pairs: vec![
                ("namespace", "\"shop\""),
                ("name", "\"shop-1\""),
                ("created", "\"2026-11-01T09:00:00Z\""),
                ("classification", "null"),
                ("initial", "false"),
            ],
            tag: None,
        },
        Family {
            kind: "degraded",
            pairs: degraded_pairs(),
            tag: Some(("source", "{\"held\":null}")),
        },
        Family {
            kind: "recovered",
            pairs: vec![
                ("namespace", "\"shop\""),
                ("name", "\"shop-1\""),
                ("source", "\"ledger\""),
                ("occurrence", "\"2026-10-16T10:00:00Z\""),
                ("reason", "\"horizon_elapsed\""),
                ("remainingProblem", "false"),
            ],
            tag: Some(("source", "{\"ledger\":null}")),
        },
        Family {
            kind: "platform",
            pairs: vec![
                ("conditionType", "\"Synced\""),
                ("lastTransition", "\"t\""),
                ("status", "\"True\""),
                ("polarity", "null"),
                ("reason", "\"r\""),
                ("message", "\"m\""),
                ("notCurrent", "false"),
            ],
            tag: Some(("polarity", "{\"positive\":null}")),
        },
        Family {
            kind: "pressure",
            pairs: vec![
                ("conditionType", "\"NodeDiskPressure\""),
                ("lastTransition", "\"t\""),
                ("status", "\"True\""),
                ("polarity", "\"reported_elsewhere\""),
                ("reason", "\"r\""),
                ("message", "\"m\""),
                ("notCurrent", "true"),
            ],
            tag: Some(("polarity", "{\"negative\":null}")),
        },
        Family {
            kind: "update",
            pairs: vec![("candidate", "\"1.4.3\"")],
            tag: None,
        },
        Family {
            kind: "offline",
            pairs: vec![
                ("source", "\"unreachable\""),
                ("occurrences", "2"),
                ("initial", "false"),
            ],
            tag: Some(("source", "{\"unreachable\":null}")),
        },
        Family {
            kind: "back_online",
            pairs: vec![
                ("source", "\"reached\""),
                ("occurrences", "3"),
                ("initial", "true"),
            ],
            tag: Some(("source", "{\"reached\":null}")),
        },
        Family {
            kind: "backup_failed",
            pairs: vec![
                ("occurrences", "1"),
                ("initial", "true"),
                ("reason", "\"r\""),
                ("since", "null"),
                ("checkVerdict", "true"),
            ],
            tag: None,
        },
        Family {
            kind: "warn",
            pairs: vec![("occurrences", "1")],
            tag: None,
        },
        Family {
            kind: "backup",
            pairs: vec![("lastSuccess", "\"2026-10-16T08:00:00Z\"")],
            tag: None,
        },
        Family {
            kind: "integrity_failed",
            pairs: vec![("lastTransition", "\"t\""), ("reason", "\"r\"")],
            tag: None,
        },
        Family {
            kind: "gap",
            pairs: vec![("from", "1000"), ("to", "2000"), ("reason", "\"locked\"")],
            tag: Some(("reason", "{\"locked\":null}")),
        },
    ]
}

/// Every family: the valid payload decodes (positive precondition); a
/// duplicated key, an unknown field, a missing required key and the enum
/// tag in its object form each refuse as InvalidEncoding — no wrong
/// syntax masquerading as strictness; tagless families prove the root
/// kind's own string boundary instead. Wrong states a capture could never
/// produce — a gap span that is not a span, a stored free head beyond the
/// bound — refuse as InvalidState.
#[test]
fn codec_payload_counterfactuals_refuse_per_family() {
    for family in families() {
        let valid = payload_text(&family.pairs);
        let root = root_with_payload(family.kind, &valid);
        let decoded = CapturedEvent::from_checkpoint(root.as_bytes()).unwrap_or_else(|error| {
            panic!(
                "the valid {} payload must decode, got {error:?}",
                family.kind
            )
        });
        assert_eq!(
            decoded.identity().target(),
            CODEC_TARGET,
            "{}: the root target rides",
            family.kind
        );
        assert_eq!(
            decoded.identity().kind(),
            kind_of(family.kind),
            "{}: the kind label maps exhaustively",
            family.kind
        );

        // Duplicate key — both values valid, the SECOND occurrence refused:
        let mut duplicated = family.pairs.clone();
        duplicated.insert(0, family.pairs[0]);
        let root = root_with_payload(family.kind, &payload_text(&duplicated));
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("a duplicated payload key refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);

        // Unknown field:
        let mut unknown = family.pairs.clone();
        unknown.push(("codecUnknown", "1"));
        let root = root_with_payload(family.kind, &payload_text(&unknown));
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("an unknown payload field refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);
        assert!(
            !format!("{error:?}").contains("codecUnknown"),
            "the coded unit echoes nothing"
        );

        // Missing required key (the first pair dropped):
        let missing = payload_text(&family.pairs[1..]);
        let root = root_with_payload(family.kind, &missing);
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("a missing required key refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);

        // A FULL positional array — every normal ordered value in place, so
        // all its elements are individually valid schema values — must
        // still refuse: the codec demands a named map, and the ORIGINAL
        // array text is passed to the decoder as-is:
        let values: Vec<&str> = family.pairs.iter().map(|(_, value)| *value).collect();
        let array = format!("[{}]", values.join(","));
        let array_value: serde_json::Value =
            serde_json::from_str(&array).expect("the full positional payload is valid JSON");
        assert_eq!(
            array_value.as_array().expect("a positional array").len(),
            family.pairs.len(),
            "all otherwise-valid payload values are present"
        );
        let root = root_with_payload(family.kind, &array);
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("the full positional array refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);

        // The seeded unknown KEY and VALUE (declared synthetic
        // JWT/kubeconfig strings, JSON-escaped through serde_json — the
        // kubeconfig's newlines cannot ride a hand-built key) appended to
        // an otherwise valid, base-unchanged payload. Positive
        // preconditions first: the payload text carries the seeds verbatim,
        // then the actual returned unit is InvalidEncoding and its Debug
        // echoes neither marker:
        let mut seeded = payload_text(&family.pairs);
        seeded.insert_str(seeded.len() - 1, &format!(",{}", unknown_member()));
        assert_unknown_member_fixture(&seeded, &valid);
        assert!(
            seeded.contains(unknown_key_json().as_str())
                && seeded.contains(unknown_value_json().as_str()),
            "the seeded unknown member is present in the input"
        );
        assert!(
            seeded
                .starts_with(&payload_text(&family.pairs)[..payload_text(&family.pairs).len() - 1]),
            "the normal base fields are unchanged"
        );
        let root = root_with_payload(family.kind, &seeded);
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("the seeded unknown key refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);
        let spelled = format!("{error:?}");
        assert!(
            !spelled.contains(JWT_MARKER) && !spelled.contains(KUBE_MARKER),
            "the coded unit echoes neither seeded marker"
        );

        // The enum tag in its object form — or, for the tagless families,
        // the root kind label's own object form:
        match family.tag {
            Some((tag_key, tag_object)) => {
                let tagged: Vec<(&str, &str)> = family
                    .pairs
                    .iter()
                    .map(|(key, value)| {
                        if *key == tag_key {
                            (*key, tag_object)
                        } else {
                            (*key, *value)
                        }
                    })
                    .collect();
                let root = root_with_payload(family.kind, &payload_text(&tagged));
                let error = CapturedEvent::from_checkpoint(root.as_bytes())
                    .expect_err("the enum tag object form refuses");
                assert_eq!(error, RecordCodecError::InvalidEncoding);
            }
            None => {
                let escaped = serde_json::to_string(&valid).expect("the payload escapes");
                let root = root_from(&[
                    kv("version", "1"),
                    kv(
                        "target",
                        &serde_json::to_string(CODEC_TARGET).expect("escapes"),
                    ),
                    kv("kind", "{\"update\":null}"),
                    kv("foundAt", "42"),
                    kv("payload", &escaped),
                ]);
                let error = CapturedEvent::from_checkpoint(root.as_bytes())
                    .expect_err("the root kind object form refuses");
                assert_eq!(error, RecordCodecError::InvalidEncoding);
            }
        }
    }

    // Unknown and non-string tag labels on one tag-bearing family:
    for label in ["\"teleported\"", "5"] {
        let pairs: Vec<(&str, &str)> = vec![
            ("source", label),
            ("occurrences", "2"),
            ("initial", "false"),
        ];
        let root = root_with_payload("offline", &payload_text(&pairs));
        let error =
            CapturedEvent::from_checkpoint(root.as_bytes()).expect_err("a wrong tag label refuses");
        assert_eq!(error, RecordCodecError::InvalidEncoding);
    }

    // Required-nullable: `null` is a value — every valid payload above
    // carries its nullable key — but a MISSING nullable key is still a
    // missing key, refused, never an implicit None:
    for (kind, drop_key) in [
        ("approval", "classification"),
        ("degraded", "registration"),
        ("platform", "polarity"),
        ("pressure", "polarity"),
        ("backup_failed", "since"),
    ] {
        let full = families()
            .into_iter()
            .find(|family| family.kind == kind)
            .expect("the declared family exists")
            .pairs;
        CapturedEvent::from_checkpoint(root_with_payload(kind, &payload_text(&full)).as_bytes())
            .expect("the complete nullable-family base must decode");
        let missing: Vec<(&str, &str)> = full
            .iter()
            .filter(|(key, _)| *key != drop_key)
            .copied()
            .collect();
        let root = root_with_payload(kind, &payload_text(&missing));
        let _: serde_json::Value =
            serde_json::from_str(&root).expect("the missing-field fixture is valid JSON");
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("a missing required-nullable key refuses");
        assert_eq!(
            error,
            RecordCodecError::InvalidEncoding,
            "{kind}: missing {drop_key} is not null"
        );
    }

    // SourceEq both ways over crafted bytes: the prior channel tag restores
    // the LEDGER and HELD channels exactly, and the raw occurrence mark
    // rides the restored record verbatim — the typed subject, never
    // re-spelled:
    let ledger_root = root_with_payload(
        "recovered",
        &payload_text(&[
            ("namespace", "\"shop\""),
            ("name", "\"shop-1\""),
            ("source", "\"ledger\""),
            ("occurrence", "\"2026-10-16T10:00:00Z\""),
            ("reason", "\"no_longer_reported\""),
            ("remainingProblem", "true"),
        ]),
    );
    let decoded = CapturedEvent::from_checkpoint(ledger_root.as_bytes())
        .expect("the valid ledger payload decodes");
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::AppOccurrence {
                channel: OccurrenceChannel::Ledger,
                ..
            }
        ),
        "the ledger channel restores exactly"
    );
    assert!(
        format!("{decoded:?}").contains("2026-10-16T10:00:00Z"),
        "the raw occurrence mark rides the restored record verbatim"
    );
    let held_root = root_with_payload(
        "recovered",
        &payload_text(&[
            ("namespace", "\"shop\""),
            ("name", "\"shop-1\""),
            ("source", "\"held\""),
            ("occurrence", "\"2026-10-16T10:00:00Z\""),
            ("reason", "\"horizon_elapsed\""),
            ("remainingProblem", "false"),
        ]),
    );
    let decoded = CapturedEvent::from_checkpoint(held_root.as_bytes())
        .expect("the valid held payload decodes");
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::AppOccurrence {
                channel: OccurrenceChannel::Held,
                ..
            }
        ),
        "the held channel restores exactly"
    );

    // Wrong states a capture could never produce:
    let equal_span = payload_text(&[("from", "2000"), ("to", "2000"), ("reason", "\"locked\"")]);
    let root = root_with_payload("gap", &equal_span);
    let error = CapturedEvent::from_checkpoint(root.as_bytes()).expect_err("an empty span refuses");
    assert_eq!(error, RecordCodecError::InvalidState);

    let backwards_span =
        payload_text(&[("from", "3000"), ("to", "2000"), ("reason", "\"locked\"")]);
    let root = root_with_payload("gap", &backwards_span);
    let error =
        CapturedEvent::from_checkpoint(root.as_bytes()).expect_err("a backwards span refuses");
    assert_eq!(error, RecordCodecError::InvalidState);

    let long = format!("\"{}\"", "w".repeat(200));
    let overlong: Vec<(&str, &str)> = vec![
        ("namespace", "\"shop\""),
        ("name", "\"shop-1\""),
        ("source", "\"held\""),
        ("occurrence", "\"2026-10-16T10:00:00Z\""),
        ("reason", "\"ProgressDeadlineExceeded\""),
        ("message", long.as_str()),
        ("registration", "null"),
        ("namingFailed", "false"),
    ];
    let root = root_with_payload("degraded", &payload_text(&overlong));
    let error = CapturedEvent::from_checkpoint(root.as_bytes())
        .expect_err("a stored head beyond the bound refuses");
    assert_eq!(error, RecordCodecError::InvalidState);

    let overlong_reason = payload_text(&[
        ("conditionType", "\"Synced\""),
        ("lastTransition", "\"t\""),
        ("status", "\"True\""),
        ("polarity", "null"),
        ("reason", &format!("\"{}\"", "w".repeat(201))),
        ("message", "\"m\""),
        ("notCurrent", "false"),
    ]);
    let root = root_with_payload("platform", &overlong_reason);
    let error = CapturedEvent::from_checkpoint(root.as_bytes())
        .expect_err("a condition head beyond the bound refuses");
    assert_eq!(error, RecordCodecError::InvalidState);
}

// ── Nested registration: strictness and None/Some(empty) preservation ───

/// The degraded registration roundtrips as required-nullable opaque JSON
/// TEXT through actual producers: `None`, `Some` full and `Some` EMPTY all
/// restore exactly (never collapsed), and the nested shape refuses a
/// missing key, an unknown field, a duplicate, an array and a wrong type.
#[test]
fn codec_nested_registration_counterfactuals_and_none_some_empty_preservation() {
    // None: the producer fact carries none, the bytes spell null:
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![held_row_reg("ProgressDeadlineExceeded", "stuck", None)],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let captured = CapturedEvent::capture(&degraded);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"registration\":null"#),
        "None spells null"
    );
    assert_clean_roundtrip(&captured, &[]);

    // Some full: the nested map rides as opaque text:
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![held_row_reg(
                "ProgressDeadlineExceeded",
                "stuck",
                Some(AppRegistration {
                    application: Some("shop-app".to_string()),
                    environment: Some("prod".to_string()),
                }),
            )],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let captured = CapturedEvent::capture(&degraded);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"registration\":\"{"#) && text.contains("shop-app"),
        "Some rides as a nested JSON TEXT map"
    );
    let restored = assert_clean_roundtrip(&captured, &[]);
    let debug = format!("{restored:?}");
    assert!(
        debug.contains("shop-app") && debug.contains("prod"),
        "the registration labels restore verbatim"
    );

    // Some EMPTY: a whole map, never collapsed into None:
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![held_row_reg(
                "ProgressDeadlineExceeded",
                "stuck",
                Some(AppRegistration {
                    application: None,
                    environment: None,
                }),
            )],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let captured = CapturedEvent::capture(&degraded);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"{\\\"application\\\":null,\\\"environment\\\":null}"#),
        "the empty registration stays a whole map"
    );
    assert_clean_roundtrip(&captured, &[]);

    // Nested counterfactuals, all with positive-valid outer payloads:
    let outer = |registration_text: &str| {
        let registration =
            serde_json::to_string(registration_text).expect("the registration text escapes");
        let pairs: Vec<(&str, &str)> = vec![
            ("namespace", "\"shop\""),
            ("name", "\"shop-1\""),
            ("source", "\"held\""),
            ("occurrence", "\"2026-10-16T10:00:00Z\""),
            ("reason", "\"ProgressDeadlineExceeded\""),
            ("message", "\"rollout stuck\""),
            ("registration", registration.as_str()),
            ("namingFailed", "false"),
        ];
        root_with_payload("degraded", &payload_text(&pairs))
    };
    for (nested, why) in [
        ("{\"environment\":null}", "a missing nested key"),
        ("{\"application\":null}", "a nested missing environment"),
        (
            "{\"application\":null,\"environment\":null,\"extra\":1}",
            "a nested unknown field",
        ),
        (
            "{\"application\":null,\"application\":null,\"environment\":null}",
            "a nested duplicate",
        ),
        ("[]", "a nested positional array"),
        ("[null,null]", "a nested positional array of nulls"),
        (
            "[\"shop-app\",\"prod\"]",
            "a nested positional array of values",
        ),
        (
            "{\"application\":5,\"environment\":null}",
            "a nested wrong type",
        ),
    ] {
        let _: serde_json::Value =
            serde_json::from_str(nested).expect("the nested counterfactual is valid JSON");
        let root = outer(nested);
        let _: serde_json::Value =
            serde_json::from_str(&root).expect("the outer nested fixture is valid JSON");
        let error = CapturedEvent::from_checkpoint(root.as_bytes())
            .expect_err("the nested registration refuses");
        assert_eq!(
            error,
            RecordCodecError::InvalidEncoding,
            "{why} refuses coded"
        );
    }
}

// ── Decode purity and the bounded head ───────────────────────────────────

/// A failed decode returns no record, an encoding is deterministic, and
/// the same valid bytes still restore identically after a refusal.
#[test]
fn codec_failed_decode_returns_no_record_and_valid_bytes_still_restore() {
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row("ProgressDeadlineExceeded", "stuck")]);
    });
    let captured = CapturedEvent::capture(&one_of(&drafts, InboxKind::Degraded));
    let bytes = captured.checkpoint().expect("the record encodes");
    assert_eq!(
        bytes,
        captured.checkpoint().expect("the record encodes again"),
        "the encoding is deterministic"
    );
    let debug_before = format!("{captured:?}");
    let malformed = format!(
        "{{\"version\":1,\"target\":\"{CODEC_TARGET}\",\"kind\":\"degraded\",\"foundAt\":42,\"payload\":\"{{\"}}"
    );
    let error = CapturedEvent::from_checkpoint(malformed.as_bytes())
        .expect_err("malformed payload text refuses");
    assert_eq!(error, RecordCodecError::InvalidEncoding);
    // Refusal purity: the failed decode minted nothing and changed nothing —
    // the ORIGINAL captured record (whole Debug and exact checkpoint bytes)
    // is untouched, and the same valid bytes still restore identically.
    assert_eq!(
        format!("{captured:?}"),
        debug_before,
        "the failed decode left the captured record's Debug untouched"
    );
    assert_eq!(
        captured.checkpoint().expect("the record encodes"),
        bytes,
        "the failed decode left the record and its encoding untouched"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes still restore");
    let again = CapturedEvent::from_checkpoint(&bytes).expect("and again");
    assert_eq!(decoded.identity(), captured.identity(), "the identity");
    assert_eq!(
        format!("{decoded:?}"),
        format!("{again:?}"),
        "the same record"
    );
    assert_eq!(
        decoded.render(&plain_context()).expect("renders"),
        captured.render(&plain_context()).expect("renders"),
        "the restored wire"
    );
}

/// A benign beyond-cap message: the stored head rides the bytes within the
/// accepted bound, the raw tail rests nowhere, and the restored render
/// keeps the exact 160-scalar joined head.
#[test]
fn codec_over_cap_head_roundtrips_at_the_bound() {
    let tail = format!("{}{}", "word ".repeat(40), OVERLONG_MARKER);
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row("ProgressDeadlineExceeded", &tail)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.message.contains(OVERLONG_MARKER),
        "the raw fact carries the whole beyond-cap message"
    );
    let captured = CapturedEvent::capture(&degraded);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        !text.contains(OVERLONG_MARKER),
        "no raw tail rides the bytes"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the ORIGINAL typed identity"
    );
    // The restored payload may conservatively re-normalize a stored head
    // (a trailing scalar at the exact 160 bound is trimmed by the accepted
    // head again at load), so whole-record equality is NOT demanded here —
    // the product contract is identity equality plus render equality:
    assert_eq!(
        decoded
            .render(&plain_context())
            .expect("a same-world context renders"),
        captured.render(&plain_context()).expect("renders"),
        "the restored wire equals the captured wire"
    );
    assert!(
        !format!("{decoded:?}").contains(OVERLONG_MARKER),
        "no raw tail rests in the restored record"
    );
    let item = decoded
        .render(&plain_context())
        .expect("a same-world context renders");
    assert_item_clean(&item, &[OVERLONG_MARKER]);
    assert_eq!(item, captured.render(&plain_context()).expect("renders"));
    assert_eq!(
        item.body.chars().count(),
        "reason: ".chars().count() + 160,
        "the joined head is exactly 160 scalars after the restore"
    );
}

/// The gap family: a real captured span restores whole — bounds, reason
/// tag, frozen kind, `read` fixed true — through the crate-private
/// constructor only, never a minted runtime event.
#[test]
fn codec_gap_restores_the_closed_span_whole() {
    let drafts = record_harness::items_pipeline::pipeline();
    let gap_draft = one_of(&drafts, InboxKind::Gap);
    let EventDraft::Gap(fact) = &gap_draft else {
        panic!("expected the gap fact");
    };
    assert!(fact.read(), "a gap row is always read (B39)");
    assert_eq!(fact.kind(), InboxKind::Gap, "the frozen kind");
    let captured = CapturedEvent::capture(&gap_draft);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains("\"kind\":\"gap\"") && text.contains(r#"\"reason\":\"locked\""#),
        "the root kind and the captured reason tag ride the bytes"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the span's bounds and reason restore as the typed subject"
    );
    assert_eq!(
        format!("{decoded:?}"),
        format!("{captured:?}"),
        "the whole restored record"
    );
    let item = decoded
        .render(&plain_context())
        .expect("a same-world context renders");
    assert!(item.read, "the restored gap row is still always read (B39)");
    assert!(
        item.after_gap.is_none(),
        "a gap row never shows a found-after"
    );
    let expected = captured.render(&plain_context()).expect("renders");
    assert_eq!(item, expected, "the restored gap wire");
}

// ── None vs Some(empty string) through the REAL producer ─────────────────

/// Exact preservation of `None` vs `Some("")` for the approval
/// classification and the failing-backup `since` mark: both shapes ride the
/// actual Core producer, the codec, and the restored record without ever
/// collapsing into one another — checked on the restored record itself.
#[test]
fn codec_none_and_empty_string_preservation_through_real_producer() {
    // Classification None (an actual Core plan without a classification):
    let drafts = seeded(|report| {
        with_plans(
            report,
            vec![PendingPlan {
                namespace: Some(A_NS.to_string()),
                name: Some(B_NAME.to_string()),
                classification: None,
                created: Some(B_MARK.to_string()),
            }],
        );
    });
    let approval = one_of(&drafts, InboxKind::Approval);
    let EventDraft::Approval(fact) = &approval else {
        panic!("expected the approval fact");
    };
    assert!(
        fact.classification.is_none(),
        "the raw source fact carries classification None"
    );
    let captured = CapturedEvent::capture(&approval);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"classification\":null"#),
        "None classification rides the bytes as null"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(decoded.identity(), captured.identity(), "the identity");
    assert!(
        format!("{decoded:?}").contains("classification: None"),
        "the restored record still carries classification None"
    );

    // Classification Some("") (an actual Core plan with an empty label):
    let drafts = seeded(|report| {
        with_plans(
            report,
            vec![PendingPlan {
                namespace: Some(A_NS.to_string()),
                name: Some(B_NAME.to_string()),
                classification: Some(String::new()),
                created: Some(B_MARK.to_string()),
            }],
        );
    });
    let approval = one_of(&drafts, InboxKind::Approval);
    let EventDraft::Approval(fact) = &approval else {
        panic!("expected the approval fact");
    };
    assert_eq!(
        fact.classification.as_deref(),
        Some(""),
        "the raw source fact carries classification Some(\"\")"
    );
    let captured = CapturedEvent::capture(&approval);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"classification\":\"\""#),
        "Some(\"\") rides the bytes as an empty JSON string, never null"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(decoded.identity(), captured.identity(), "the identity");
    assert!(
        format!("{decoded:?}").contains(r#"classification: Some("")"#),
        "the restored record still carries classification Some(\"\")"
    );
    assert_eq!(
        decoded.render(&plain_context()).expect("renders"),
        captured.render(&plain_context()).expect("renders"),
        "the restored wire equals the captured wire"
    );

    // Backup-failed `since` None (an actual failing view without a mark):
    let drafts = seeded(|report| {
        with_backups(
            report,
            BackupsView {
                enabled: true,
                health: Some(BackupHealth::Failing {
                    reason: "FixtureReason".to_string(),
                    since: None,
                    check_verdict: true,
                }),
                retention: None,
            },
        );
    });
    let backup_failed = one_of(&drafts, InboxKind::BackupFailed);
    let EventDraft::BackupFailed(fact) = &backup_failed else {
        panic!("expected the backup-failed fact");
    };
    assert!(
        fact.since.is_none(),
        "the raw source fact carries since None"
    );
    let captured = CapturedEvent::capture(&backup_failed);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"since\":null"#),
        "None since rides as null"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(decoded.identity(), captured.identity(), "the identity");
    assert!(
        format!("{decoded:?}").contains("since: None"),
        "the restored record still carries since None"
    );

    // Backup-failed `since` Some("") (an actual failing view with an empty
    // mark):
    let drafts = seeded(|report| {
        with_backups(
            report,
            BackupsView {
                enabled: true,
                health: Some(BackupHealth::Failing {
                    reason: "FixtureReason".to_string(),
                    since: Some(String::new()),
                    check_verdict: true,
                }),
                retention: None,
            },
        );
    });
    let backup_failed = one_of(&drafts, InboxKind::BackupFailed);
    let EventDraft::BackupFailed(fact) = &backup_failed else {
        panic!("expected the backup-failed fact");
    };
    assert_eq!(
        fact.since.as_deref(),
        Some(""),
        "the raw mark is Some(\"\")"
    );
    let captured = CapturedEvent::capture(&backup_failed);
    let bytes = captured.checkpoint().expect("the record encodes");
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(r#"\"since\":\"\""#),
        "Some(\"\") rides the bytes as an empty JSON string, never null"
    );
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(decoded.identity(), captured.identity(), "the identity");
    assert!(
        format!("{decoded:?}").contains(r#"since: Some("")"#),
        "the restored record still carries since Some(\"\")"
    );
    assert_eq!(
        decoded.render(&plain_context()).expect("renders"),
        captured.render(&plain_context()).expect("renders"),
        "the restored wire equals the captured wire"
    );
}

// ── Raw offset spelling through the REAL producer ────────────────────────

/// A raw mark spelled with a UTC OFFSET rides the actual producer, the
/// bytes and the restored record VERBATIM — no date normalization anywhere.
/// The condition's `lastTransitionTime` and the degraded occurrence mark
/// are both spelled with `+01:00` instead of `Z`.
#[test]
fn codec_raw_offset_spelling_roundtrip_is_verbatim() {
    const OFFSET_MARK: &str = "2026-02-02T00:00:00+01:00";
    const OFFSET_OCCURRENCE: &str = "2026-10-16T10:00:00+01:00";

    // The condition family: the raw mark rides the fact, the identity
    // subject and the bytes exactly as spelled — identity and bytes are
    // checked BEFORE any render.
    let offset_stack = stack(vec![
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
            Some(OFFSET_MARK),
            "FixtureReason",
            "quiet",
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
    ]);
    let drafts = seeded(|report| with_stack(report, offset_stack));
    let platform = one_of(&drafts, InboxKind::Platform);
    let EventDraft::Platform(PlatformFact::Condition(fact)) = &platform else {
        panic!("expected the platform condition fact");
    };
    assert_eq!(
        fact.last_transition, OFFSET_MARK,
        "the raw source fact carries the offset mark verbatim"
    );
    let captured = CapturedEvent::capture(&platform);
    let bytes = captured.checkpoint().expect("the record encodes");
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the offset spelling rides the restored typed identity exactly"
    );
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::Condition {
                condition_type: _,
                last_transition,
            } if last_transition == OFFSET_MARK
        ),
        "the restored subject keeps the offset spelling verbatim"
    );
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(OFFSET_MARK),
        "the offset spelling rides the bytes verbatim"
    );
    assert_eq!(
        decoded.render(&plain_context()).expect("renders"),
        captured.render(&plain_context()).expect("renders"),
        "the restored wire equals the captured wire"
    );

    // The degraded family: the occurrence mark (the held reconcile's raw
    // `since`) spelled with the same offset — the typed occurrence subject
    // restores it verbatim.
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![ProblemApp {
                namespace: Some(A_NS.to_string()),
                name: Some(A_NAME.to_string()),
                registration: None,
                held: Some(HeldReconcile {
                    reason: "ProgressDeadlineExceeded".to_string(),
                    message: "stuck".to_string(),
                    since: Some(OFFSET_OCCURRENCE.to_string()),
                }),
                newest: None,
                ledger_count: 0,
            }],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert_eq!(
        fact.occurrence, OFFSET_OCCURRENCE,
        "the raw occurrence mark carries the offset spelling verbatim"
    );
    let captured = CapturedEvent::capture(&degraded);
    let bytes = captured.checkpoint().expect("the record encodes");
    let decoded = CapturedEvent::from_checkpoint(&bytes).expect("the bytes restore");
    assert_eq!(
        decoded.identity(),
        captured.identity(),
        "the offset occurrence rides the restored identity exactly"
    );
    assert!(
        matches!(
            decoded.identity().subject(),
            Subject::AppOccurrence { occurrence, .. } if occurrence == OFFSET_OCCURRENCE
        ),
        "the restored subject keeps the offset occurrence verbatim"
    );
    let text = std::str::from_utf8(&bytes).expect("checkpoint bytes are JSON text");
    assert!(
        text.contains(OFFSET_OCCURRENCE),
        "the offset occurrence rides the bytes verbatim"
    );
}
