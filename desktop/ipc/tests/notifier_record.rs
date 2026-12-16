// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-788: the captured event record's own tests, over ACTUAL producers
//! only. The accepted [`items_pipeline`] (the WI-783 item projection's own
//! test file) is mounted whole as a PUBLIC child module — the G524 lesson —
//! and this file's root re-exports ONLY the mounted modules the production
//! leaves' `super::` sibling imports resolve against (`record.rs` is
//! mounted as a child of this file, so its `super::` paths land here; its
//! capture child reaches `words::degraded_fragment` through the record
//! leaf's `super::super`, which lands here too). No mounted source is
//! copied, edited or suppressed; the pipeline's own seventy-eight tests
//! ride along and stay distinguishable because every test this file adds
//! is named `record_*`.
//!
//! `words.rs` is ALSO mounted directly at this root: that second mount is
//! what turns its one `pub(super)` grant (`degraded_fragment`) into a
//! root-scoped grant the record's capture child can actually name, the
//! same scope the production notifier module tree would give it. The mount
//! is declared AFTER `items_pipeline` so any duplicate-load lint fires
//! only inside this file's allowed subtree (the GOTCHA-509 include-site
//! pattern; the frozen producers stay untouched).
//!
//! Every business fact here comes out of the actual [`TargetEngine`] over
//! declared Core fixture reads through the scripted reader seam — the same
//! producer path the accepted pipeline uses — never a hand-built record,
//! and every guard first proves the RAW input carries its seed and that
//! the actual producer still returned the relevant typed fact, then
//! inspects the WHOLE captured record (its entire `Debug`) and the WHOLE
//! rendered item (frozen serialization and Debug, every string field) for
//! the seed's absence. Zero events, failed fixtures or absence of output
//! is never a pass, and no synthetic payload is printed on a passing path.
//! Greek-free fixtures: CJK Unicode carries the cap proofs; no Cyrillic
//! appears anywhere in this file.
//!
//! The finite privacy bound is tested as declared: seeded three-part JWTs
//! and kubeconfig `client_key_data` blocks across the free condition/
//! problem/classification/reason fields must be absent from the captured
//! payload and every render; the two joined-field cases (a bare `token`
//! label with a bare value, a sensitive key label with its continuation in
//! the message) must not rest split even where the wire was already clean;
//! the update candidate's raw value stays ONLY in the raw typed identity
//! (the explicit B36 exception), while its display copy is redacted. No
//! all-secrets guarantee is claimed anywhere.

#[path = "notifier_items.rs"]
pub mod items_pipeline;

#[path = "../../src-tauri/src/notifier/identity.rs"]
pub mod identity;

#[path = "../../src-tauri/src/notifier/record.rs"]
pub mod record;

// The record capture's one `pub(super)` words grant, resolved at this
// root: the duplicate mount is declared LAST so duplicate-load warnings
// land inside this allow's subtree only.
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/words.rs"]
pub mod words;

// Root re-exports for the production leaves' sibling imports only: the
// mounted modules the record leaves and `identity.rs` name through
// `super::`/`super::super::`, plus the reader seam the harness drives.
pub use items_pipeline::{
    applications, approvals, backup_completion, backup_health, backup_integrity, engine, gaps,
    inputs, items, platform, reach, reader, redact, time,
};

use std::collections::HashSet;
use std::convert::Infallible;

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

use identity::{EventIdentity, OccurrenceChannel, Subject};
use items_pipeline::engine::{EventDraft, ObservationMode, TargetEngine};
use items_pipeline::gaps::{close_gap, CapturedCause, GapFact};
use items_pipeline::inputs::project_reading;
use items_pipeline::items::{render_item, RenderContext, RenderError};
use record::CapturedEvent;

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

/// The historical gap span the closer is fed: a real stamp and a span four
/// cadences long (strictly beyond the 3× threshold).
const GAP_FROM: u64 = 1_767_225_600_000;
const GAP_TO: u64 = GAP_FROM + 4 * CADENCE;

/// The caller-owned render context's declared fixture values: an opaque id
/// unlike any fact's found_at, and an append stamp deliberately arbitrary.
const CALLER_ID: &str = "inbox-wi788";
const CALLER_AT: u64 = 77_700_000_000;

/// A synthetic three-part JWT: token-shaped, declared test data.
const JWT_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJ3aTc4ODgiOnsic2VjcmV0IjoxfX0.wi788-secret-payload-tail";
/// The JWT seed's distinctive tail, safe to assert absence of.
const JWT_MARKER: &str = "wi788-secret-payload-tail";
/// A synthetic kubeconfig-shaped credential block: declared test data.
const KUBE_SEED: &str = "users:\n- name: k8s\n  user:\n    client_key_data: \
    wi788kubeconfig-secret-payload-MIIBdGVzdA==";
/// The kubeconfig seed's distinctive marker.
const KUBE_MARKER: &str = "wi788kubeconfig-secret-payload";
/// The joined-field case A's benign-looking label: a bare sensitive KEY
/// with no value of its own in the reason field.
const TOKEN_LABEL: &str = "token";
/// Case A's bare value: matches no redactor grammar alone, so sanitizing
/// the message field alone would leave it verbatim at rest.
const BARE_SECRET: &str = "SYNTHETIC-wi788-bare-secret-value";
/// The bare value's distinctive marker.
const BARE_SECRET_MARKER: &str = "wi788-bare-secret-value";
/// Case B's sensitive key label: the reason field is exactly a sensitive
/// KEY, its value's continuation is the message field.
const KV_LABEL: &str = "client_key_data";
/// Case B's continuation value: matches no redactor grammar alone.
const CONTINUATION_SECRET: &str = "wi788-continuation-secret-tail";
/// A long tail placed beyond the 160-scalar head bound.
const OVERLONG_MARKER: &str = "wi788-overlong-tail-secret";
/// A CJK tail placed beyond the 160-scalar head bound.
const CJK_MARKER: &str = "wi788-cjk-marker-secret";
/// A marker inside an over-bound (whole-marker) input.
const HUGE_MARKER: &str = "wi788-huge-input-marker-secret";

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

// ── Declared input builders (no recompute, no fabricated records) ───────

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean for [`TARGET`]). Declared synthetic fixture data.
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
/// stack and backups enabled and working at [`STAMP_1`], plans and apps
/// known-empty.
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

/// The held problem row A, with the given raw cause words.
fn held_row(reason: &str, message: &str) -> ProblemApp {
    ProblemApp {
        namespace: Some(A_NS.to_string()),
        name: Some(A_NAME.to_string()),
        registration: None,
        held: Some(held(reason, message)),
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

/// A token from declared protected-pause history, not proof of a real hook.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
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
/// actual check — the same producer path the accepted pipeline drives.
fn check(
    engine: &mut TargetEngine,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Vec<EventDraft> {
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
    engine
        .observe(
            &project_reading(&sampled.report, sampled.checked_at),
            found_at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
        .drafts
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

// ── Capture, render and cleanliness helpers ─────────────────────────────

/// The explicit caller-owned context, exactly as a later inbox caller would
/// hold it.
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

/// The plain render of the raw draft through the accepted factory — the
/// direct wire answer the captured render must stay honest against.
fn direct(draft: &EventDraft) -> InboxItem {
    render_item(draft, &context(CALLER_ID, CALLER_AT, false, None, None))
        .expect("a same-world context always renders")
}

/// The plain render of a captured record.
fn captured_render(captured: &CapturedEvent) -> InboxItem {
    captured
        .render(&context(CALLER_ID, CALLER_AT, false, None, None))
        .expect("a same-world context always renders")
}

/// Asserts the WHOLE captured record — its entire `Debug`, the only
/// whole-value spelling it has — carries none of the seeds, and its
/// identity getter still answers with the raw draft's own identity.
fn assert_captured_clean(captured: &CapturedEvent, draft: &EventDraft, seeds: &[&str]) {
    let debug = format!("{captured:?}");
    for seed in seeds {
        assert!(
            !debug.contains(seed),
            "captured record carries seed material"
        );
    }
    assert_eq!(
        captured.identity(),
        &EventIdentity::of(draft),
        "the captured identity is the raw draft's own"
    );
}

/// The whole-item inspection: BOTH whole-value forms — the frozen
/// serialization and the Debug spelling — plus every string-bearing field
/// individually, must nowhere carry any seed. Static messages only.
fn assert_item_clean(item: &InboxItem, seeds: &[&str]) {
    let serialized = serde_json::to_string(item).expect("the frozen InboxItem serializes");
    let debug = format!("{item:?}");
    for seed in seeds {
        assert!(
            !serialized.contains(seed),
            "serialized item carries seed material"
        );
        assert!(!debug.contains(seed), "Debug item carries seed material");
        assert!(!item.id.0.contains(seed), "the id carries seed material");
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
    assert!(!item.title.is_empty(), "the title is a real output");
}

/// The seed proofs over one captured event and its item: the raw fact's
/// seed presence must be proven by the CALLER (it is per-test below), the
/// whole captured record and the whole rendered item must be clean.
fn assert_captured_and_item_clean(
    captured: &CapturedEvent,
    draft: &EventDraft,
    seeds: &[&str],
) -> InboxItem {
    assert_captured_clean(captured, draft, seeds);
    let item = captured_render(captured);
    assert_item_clean(&item, seeds);
    item
}

// ── The thirteen-kind identity, source and render equivalence ───────────

/// All thirteen producer drafts capture into the record with their ORIGINAL
/// identity, untouched source and — over several caller contexts — items
/// identical to the direct factory render; the payload demonstrably still
/// carries the typed facts (the normal degraded head rides the Debug).
#[test]
fn record_all_thirteen_capture_with_original_identity_and_render_identically() {
    let drafts = items_pipeline::pipeline();
    assert_eq!(drafts.len(), 13, "one draft per frozen kind");
    let kinds: Vec<InboxKind> = drafts.iter().map(EventDraft::kind).collect();
    let mut seen = HashSet::new();
    for kind in &kinds {
        assert!(seen.insert(*kind), "kinds are distinct");
    }
    assert_eq!(
        seen,
        ALL_THIRTEEN.iter().copied().collect(),
        "exactly the frozen thirteen kinds"
    );

    let gap_fact = match drafts.iter().find(|d| d.kind() == InboxKind::Gap) {
        Some(EventDraft::Gap(fact)) => fact.clone(),
        other => panic!("the pipeline carries one gap fact, got {other:?}"),
    };
    let registration = AppRegistration {
        application: Some("shop-app".to_string()),
        environment: Some("prod".to_string()),
    };

    for draft in &drafts {
        let before = format!("{draft:?}");
        let captured = CapturedEvent::capture(draft);
        assert_eq!(
            format!("{draft:?}"),
            before,
            "capture leaves the source draft untouched"
        );
        assert_captured_clean(&captured, draft, &[]);

        // Five caller contexts, each compared against the direct factory
        // render of the SAME raw draft: plain, read, both at extremes and
        // the historical-gap context (plus a render-only registration).
        let contexts = [
            context(CALLER_ID, CALLER_AT, false, None, None),
            context(CALLER_ID, CALLER_AT, true, None, None),
            context(CALLER_ID, 0, false, None, None),
            context(CALLER_ID, u64::MAX, true, None, None),
            context(
                "id with  spaces\nand \u{7} bell",
                CALLER_AT,
                false,
                None,
                None,
            ),
            context(
                CALLER_ID,
                CALLER_AT,
                false,
                Some(&gap_fact),
                Some(&registration),
            ),
        ];
        for ctx in &contexts {
            let expected = render_item(draft, ctx).expect("a same-world context renders");
            let actual = captured.render(ctx).expect("a same-world context renders");
            assert_eq!(actual, expected, "the captured render matches the factory");
            let again = captured.render(ctx).expect("rendering is repeatable");
            assert_eq!(again, expected, "the second render is the same item");
        }
        let clone = captured.clone();
        assert_eq!(
            captured_render(&clone),
            captured_render(&captured),
            "the clone renders identically"
        );
        let recaptured = CapturedEvent::capture(draft);
        assert_eq!(
            captured_render(&recaptured),
            captured_render(&captured),
            "a second capture renders identically"
        );
    }

    // Presence, not absence: the normal payload really carries its
    // produced facts — the degraded head, the completion stamp, the marks.
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let degraded_debug = format!("{:?}", CapturedEvent::capture(&degraded));
    assert!(
        degraded_debug.contains("rollout stuck"),
        "the degraded head rides the payload verbatim on a clean fixture"
    );
    assert!(
        degraded_debug.contains("ProgressDeadlineExceeded"),
        "the degraded reason rides the payload verbatim on a clean fixture"
    );
    let backup = one_of(&drafts, InboxKind::Backup);
    assert!(
        format!("{:?}", CapturedEvent::capture(&backup)).contains(STAMP_2),
        "the runner stamp rides the payload verbatim on a clean fixture"
    );
}

/// The captured render keeps the caller's context at its extremes exactly
/// as the factory does — the opaque id bytes, `at` `0`/`u64::MAX`, the read
/// flag — and a cross-target gap context refuses the captured render with
/// the same unit error the factory refuses with.
#[test]
fn record_captured_render_keeps_caller_context_and_foreign_gap_refusal() {
    let drafts = items_pipeline::pipeline();
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let captured = CapturedEvent::capture(&degraded);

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

    let id_bytes = format!("{CALLER_ID}\n\t\u{0}odd bytes");
    for (id, at, read) in [
        (id_bytes.clone(), 0, false),
        (id_bytes, u64::MAX, true),
        (CALLER_ID.to_string(), CALLER_AT, true),
    ] {
        let ctx = context(&id, at, read, None, None);
        let expected = render_item(&degraded, &ctx).expect("a same-world context renders");
        let actual = captured.render(&ctx).expect("a same-world context renders");
        assert_eq!(actual, expected, "the caller context rides verbatim");
        assert_eq!(actual.id.0, id, "the opaque id bytes ride verbatim");
        assert_eq!(actual.at, at, "the append stamp rides verbatim");
        assert_eq!(actual.read, read, "the read flag rides verbatim");
    }

    let cross_ctx = context(CALLER_ID, CALLER_AT, false, Some(&cross), None);
    let expected_err = render_item(&degraded, &cross_ctx).expect_err("the factory refuses");
    let actual_err = captured
        .render(&cross_ctx)
        .expect_err("the captured render refuses too");
    assert_eq!(
        actual_err, expected_err,
        "the same unit-coded refusal the factory answers"
    );
    assert_eq!(
        format!("{captured:?}"),
        format!("{:?}", CapturedEvent::capture(&degraded)),
        "the refused render leaves the record untouched"
    );

    // The gap row itself refuses a foreign gap context through the capture
    // as well, and its own render is always read with no after-gap.
    let gap_draft = one_of(&drafts, InboxKind::Gap);
    let gap_captured = CapturedEvent::capture(&gap_draft);
    let err = gap_captured
        .render(&cross_ctx)
        .expect_err("the gap row refuses a foreign gap context too");
    assert_eq!(err, RenderError::GapTargetMismatch);
    let own = gap_captured
        .render(&context(CALLER_ID, CALLER_AT, false, None, None))
        .expect("the gap row renders against its own world");
    assert!(own.read, "a gap row is always read (B39)");
    assert!(
        own.after_gap.is_none(),
        "a gap row never shows a found-after"
    );
    // Same-target historical gap on a non-gap row: afterGap copied exactly.
    let own_gap = match &gap_draft {
        EventDraft::Gap(fact) => fact.clone(),
        other => panic!("expected the gap fact, got {other:?}"),
    };
    let with_gap_ctx = context(CALLER_ID, CALLER_AT, false, Some(&own_gap), None);
    let expected = render_item(&degraded, &with_gap_ctx).expect("a same-world context renders");
    let actual = captured
        .render(&with_gap_ctx)
        .expect("a same-world context renders");
    assert_eq!(actual, expected, "the historical gap rides verbatim");
    assert_eq!(
        actual.after_gap,
        Some(*own_gap.gap()),
        "the gap is copied exactly"
    );
}

// ── Seeded single-field guards over actual producers ────────────────────

/// A degraded cause whose message carries a synthetic JWT still produces
/// the real typed fact, and the seed is absent from the whole captured
/// record and the whole rendered item — while the identity, the title and
/// the bounded head stay real, nonempty outputs.
#[test]
fn record_seeded_degraded_jwt_is_absent_from_capture_and_item() {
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
    assert_eq!(fact.target, TARGET, "the typed target");

    let captured = CapturedEvent::capture(&degraded);
    let item = assert_captured_and_item_clean(&captured, &degraded, &[JWT_MARKER, JWT_SEED]);
    assert_eq!(
        item,
        direct(&degraded),
        "the wire answer is unchanged: the join already redacted the seed"
    );
    assert!(
        item.body.contains("[redacted]"),
        "the body carries the accepted redactor's marker"
    );
}

/// A degraded cause carrying a whole kubeconfig-shaped credential block is
/// suppressed from the capture and the item the same way.
#[test]
fn record_seeded_degraded_kubeconfig_is_absent_from_capture_and_item() {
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
    assert_captured_and_item_clean(&captured, &degraded, &[KUBE_MARKER, KUBE_SEED]);
}

/// A platform condition whose reason carries the JWT (the `Platform` kind
/// renders the reason) is suppressed from capture and item.
#[test]
fn record_seeded_platform_reason_jwt_is_absent_from_capture_and_item() {
    let drafts = seeded(|report| with_stack(report, synced_stack(JWT_SEED)));
    let platform = one_of(&drafts, InboxKind::Platform);
    let EventDraft::Platform(items_pipeline::platform::PlatformFact::Condition(fact)) = &platform
    else {
        panic!("expected the platform condition fact");
    };
    assert!(
        fact.reason.contains(JWT_MARKER),
        "the raw source fact carries the seeded JWT in the reason"
    );
    assert_eq!(fact.condition_type, "Synced", "the typed condition key");
    let captured = CapturedEvent::capture(&platform);
    assert_captured_and_item_clean(&captured, &platform, &[JWT_MARKER, JWT_SEED]);
}

/// A pressure condition whose message carries the kubeconfig block (the
/// `Pressure` kind renders the message) is suppressed from capture and item.
#[test]
fn record_seeded_pressure_message_kubeconfig_is_absent_from_capture_and_item() {
    let drafts = seeded(|report| with_stack(report, pressure_stack(KUBE_SEED)));
    let pressure = one_of(&drafts, InboxKind::Pressure);
    let EventDraft::Platform(items_pipeline::platform::PlatformFact::Condition(fact)) = &pressure
    else {
        panic!("expected the pressure condition fact");
    };
    assert!(
        fact.message.contains(KUBE_MARKER),
        "the raw source fact carries the seeded block in the message"
    );
    let captured = CapturedEvent::capture(&pressure);
    assert_captured_and_item_clean(&captured, &pressure, &[KUBE_MARKER, KUBE_SEED]);
}

/// An approval classification carrying the kubeconfig block is suppressed
/// from capture and item while the plan's typed identity rides verbatim.
#[test]
fn record_seeded_classification_kubeconfig_is_absent_from_capture_and_item() {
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
    assert_eq!(
        (fact.namespace.as_str(), fact.name.as_str()),
        (A_NS, B_NAME)
    );
    let captured = CapturedEvent::capture(&approval);
    let item = assert_captured_and_item_clean(&captured, &approval, &[KUBE_MARKER, KUBE_SEED]);
    assert!(
        item.body.contains(A_NS),
        "the identity rides the body verbatim"
    );
}

/// Failing-backup and integrity reasons carrying the JWT are suppressed
/// from both captures and both items in one produced read.
#[test]
fn record_seeded_backup_and_integrity_reasons_are_absent_from_captures_and_items() {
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
    assert_captured_and_item_clean(&captured, &backup_failed, &[JWT_MARKER, JWT_SEED]);
    let captured = CapturedEvent::capture(&integrity);
    assert_captured_and_item_clean(&captured, &integrity, &[JWT_MARKER, JWT_SEED]);
}

/// The update candidate is a typed identity part: its DISPLAY copy is
/// redacted from the stored payload and the rendered title, while the
/// identity getter keeps the raw value — the explicit B36 exception,
/// asserted as identity equality, never as a generic credential guarantee.
#[test]
fn record_seeded_candidate_display_copy_is_redacted_while_identity_stays_raw() {
    let drafts = seeded(|report| with_upgrade(report, JWT_SEED));
    let update = one_of(&drafts, InboxKind::Update);
    let EventDraft::Platform(items_pipeline::platform::PlatformFact::Update(fact)) = &update else {
        panic!("expected the update fact");
    };
    assert!(
        fact.candidate.contains(JWT_MARKER),
        "the raw source fact carries the seeded candidate"
    );
    let captured = CapturedEvent::capture(&update);
    assert_eq!(
        captured.identity(),
        &EventIdentity::of(&update),
        "the raw candidate stays in the typed identity, exactly as produced"
    );
    // The explicit B36 exception, asserted structurally: the identity's
    // subject carries the RAW candidate verbatim while the payload's
    // display copy below is redacted — the two are deliberately separate.
    assert!(
        matches!(
            captured.identity().subject(),
            Subject::Update { candidate } if candidate == JWT_SEED
        ),
        "the subject keeps the raw candidate, the declared typed-key exception"
    );
    let item = captured_render(&captured);
    assert_item_clean(&item, &[JWT_MARKER]);
    assert!(
        item.title.contains("[redacted]"),
        "the display copy is the accepted redactor's marker"
    );
    assert_eq!(item.target, TARGET, "the typed target rides verbatim");
}

// ── The two joined-field cases: no split-field secret at rest ───────────

/// Case A: a bare `token` label in the reason and a bare value in the
/// message. The wire was ALREADY clean (the words join redacts), but the
/// point is at rest: the whole captured record — Debug included — carries
/// no bare secret either, while the identity, the label-free marker and a
/// real body stay.
#[test]
fn record_joined_token_label_and_bare_value_never_rest_split() {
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
    // The wire was already clean through the words join:
    let wire = direct(&degraded);
    assert_item_clean(&wire, &[BARE_SECRET_MARKER]);

    // The capture must be clean AT REST too, not only on the wire:
    let captured = CapturedEvent::capture(&degraded);
    let debug = format!("{captured:?}");
    assert!(
        !debug.contains(BARE_SECRET_MARKER),
        "the bare value must not rest in the captured payload"
    );
    // The identity was derived from the RAW draft BEFORE sanitizing: its
    // subject is the producer's own typed occurrence, exactly as emitted —
    // the raw namespace/name/channel/mark, never the sanitized pair.
    assert!(
        matches!(
            captured.identity().subject(),
            Subject::AppOccurrence {
                namespace,
                name,
                channel: OccurrenceChannel::Held,
                occurrence,
            } if namespace == A_NS && name == A_NAME && occurrence == MARK_A
        ),
        "the captured subject is the raw typed held occurrence"
    );
    assert_eq!(
        captured.identity(),
        &EventIdentity::of(&degraded),
        "the identity is untouched by the joined-field guard"
    );
    let item = captured_render(&captured);
    assert_item_clean(&item, &[BARE_SECRET_MARKER]);
    assert!(
        !item.body.is_empty(),
        "the stored pair still renders a real body"
    );
    assert!(
        debug.contains("[redacted]"),
        "the implicated message rests as the single marker"
    );
}

/// Case B: a sensitive key label as the reason and its value's
/// continuation as the message. The continuation must not rest verbatim —
/// the stored pair is only ever a shape whose words join is a redactor
/// fixed point — while the label and a real body stay.
#[test]
fn record_sensitive_label_with_continuation_message_never_rests_the_value() {
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row(KV_LABEL, CONTINUATION_SECRET)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert_eq!(fact.reason, KV_LABEL, "the raw label rides the fact");
    assert!(
        fact.message.contains(CONTINUATION_SECRET),
        "the raw continuation rides the fact"
    );
    let captured = CapturedEvent::capture(&degraded);
    let debug = format!("{captured:?}");
    assert!(
        !debug.contains(CONTINUATION_SECRET),
        "the continuation must not rest in the captured payload"
    );
    let item = captured_render(&captured);
    assert_item_clean(&item, &[CONTINUATION_SECRET]);
    assert!(debug.contains(KV_LABEL), "the label itself rests verbatim");
    assert!(
        debug.contains("[redacted]"),
        "the implicated message rests as the single marker"
    );
    assert!(
        !item.body.is_empty(),
        "the stored pair still renders a real body"
    );
    assert_eq!(
        item.title,
        direct(&degraded).title,
        "the title is unchanged by the joined-field guard"
    );
}

// ── Head bounds: in-cap, beyond cap, Unicode, over-bound input ──────────

/// An in-cap benign pair renders identically to the direct factory render;
/// a beyond-cap benign message loses its tail at rest and at render, and
/// both answers stay identical because the head is taken over the FULL
/// joined input the same way.
#[test]
fn record_free_heads_stay_capped_and_lose_their_tails() {
    // In-cap: identical render, head rides verbatim.
    let drafts = seeded(|report| {
        with_problems(
            report,
            vec![held_row("ProgressDeadlineExceeded", "short words")],
        );
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let captured = CapturedEvent::capture(&degraded);
    assert_eq!(
        captured_render(&captured),
        direct(&degraded),
        "in-cap equality"
    );

    // Beyond cap: the tail is gone at rest and at render; the head is the
    // full-input head, identical to the factory's own answer. The filler is
    // whitespace-separated words, so the benign run never trips the
    // redactor's base64-run grammar on its own.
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
    let debug = format!("{captured:?}");
    assert!(!debug.contains(OVERLONG_MARKER), "no raw tail rests");
    let item = captured_render(&captured);
    assert_item_clean(&item, &[OVERLONG_MARKER]);
    assert_eq!(item, direct(&degraded), "the full-input head is the same");
    assert_eq!(
        item.body.chars().count(),
        "reason: ".chars().count() + 160,
        "the joined head is exactly 160 scalars"
    );
}

/// A CJK message caps at 160 Unicode SCALARS (not bytes): the tail beyond
/// the scalar bound never rests and never renders.
#[test]
fn record_unicode_heads_cap_at_160_scalars() {
    let cjk = "圧力警告".repeat(40);
    assert_eq!(cjk.chars().count(), 160, "the declared CJK head");
    let tail = format!("{cjk}{CJK_MARKER}");
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row("ProgressDeadlineExceeded", &tail)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.message.contains(CJK_MARKER),
        "the raw fact carries the whole CJK message"
    );
    let captured = CapturedEvent::capture(&degraded);
    let debug = format!("{captured:?}");
    assert!(!debug.contains(CJK_MARKER), "no CJK tail rests");
    assert!(
        debug.contains("圧力警告"),
        "the CJK head itself is a real, carried output"
    );
    let item = captured_render(&captured);
    assert_item_clean(&item, &[CJK_MARKER]);
    assert_eq!(
        item.body.chars().count(),
        "reason: ".chars().count() + 160,
        "the scalar bound, not a byte bound"
    );
}

/// An over-bound message (past the accepted redactor's whole-input limit)
/// fails closed to the single marker: the raw fact still carries it, the
/// capture and every render spell only the marker.
#[test]
fn record_over_bound_input_fails_closed_to_the_marker() {
    let huge = format!("{}{}", "H".repeat(70_000), HUGE_MARKER);
    assert!(huge.len() > 64 * 1024, "the declared over-bound input");
    let drafts = seeded(|report| {
        with_problems(report, vec![held_row("ProgressDeadlineExceeded", &huge)]);
    });
    let degraded = one_of(&drafts, InboxKind::Degraded);
    let EventDraft::Degraded(fact) = &degraded else {
        panic!("expected the degraded fact");
    };
    assert!(
        fact.message.contains(HUGE_MARKER),
        "the raw fact carries the over-bound message"
    );
    let captured = CapturedEvent::capture(&degraded);
    let debug = format!("{captured:?}");
    assert!(!debug.contains(HUGE_MARKER), "no over-bound content rests");
    assert!(
        debug.contains("[redacted]"),
        "the whole-input fail-closed marker rests instead"
    );
    let item = captured_render(&captured);
    assert_item_clean(&item, &[HUGE_MARKER]);
    assert_eq!(
        item.body, "reason: ProgressDeadlineExceeded: [redacted]",
        "the reason head rides, the over-bound message rests as the marker"
    );
    assert!(
        item.body.chars().count() < "reason: ".len() + 160,
        "the stored message head is the whole-input marker"
    );
}

// ── The source-level introspection proof ────────────────────────────────

/// The three record leaves' SOURCE proves the declared boundaries: the one
/// words grant is exactly the visibility strip; the capture reuses the
/// accepted words join and the accepted redactor (no copied policy); no
/// leaf carries serde derives, std I/O imports, a mutable accessor, a
/// payload getter, a by-value draft member or ready words.
#[test]
fn record_source_keeps_the_declared_boundaries() {
    let record_src = include_str!("../../src-tauri/src/notifier/record.rs");
    let capture_src = include_str!("../../src-tauri/src/notifier/record_capture.rs");
    let render_src = include_str!("../../src-tauri/src/notifier/record_render.rs");
    let words_src = include_str!("../../src-tauri/src/notifier/words.rs");

    assert!(
        words_src.contains("pub(super) fn degraded_fragment"),
        "the one authorized words visibility grant"
    );
    assert!(
        capture_src.contains("use super::super::words::degraded_fragment"),
        "the capture reuses the accepted words join, not a copy"
    );
    for (name, src) in [
        ("record.rs", record_src),
        ("record_capture.rs", capture_src),
        ("record_render.rs", render_src),
    ] {
        assert!(!src.contains("derive(Serialize"), "{name}: no serde derive");
        assert!(
            !src.contains("derive(Deserialize"),
            "{name}: no serde derive"
        );
        assert!(!src.contains("use serde"), "{name}: no serde import");
        assert!(!src.contains("serde_json"), "{name}: no serde_json");
        assert!(
            !src.contains("use std::"),
            "{name}: no std I/O or clock import"
        );
        assert!(!src.contains("&mut self"), "{name}: no mutable accessor");
        assert!(
            !src.contains("words::Words"),
            "{name}: no ready words stored"
        );
        assert!(
            !src.contains("is_b64_byte") && !src.contains("SENSITIVE_KEYS"),
            "{name}: no copied redactor grammar"
        );
    }
    assert!(
        record_src.contains("pub fn capture(draft: &EventDraft) -> Self"),
        "capture borrows the raw draft"
    );
    assert!(
        record_src.contains("pub fn identity(&self) -> &EventIdentity"),
        "the identity getter"
    );
    assert!(
        !record_src.contains("pub fn payload"),
        "no raw payload getter exists"
    );
    assert!(
        !record_src.contains(" draft: EventDraft"),
        "no by-value draft member is stored"
    );
    let derives = record_src.matches("#[derive(").count();
    let plain = record_src.matches("#[derive(Debug, Clone)]").count();
    assert!(derives > 0, "the derives exist");
    assert_eq!(derives, plain, "the only derives are Debug and Clone");
    assert!(
        render_src.contains("render_item(&draft_of(payload), ctx)"),
        "the render goes through the accepted factory"
    );
}
