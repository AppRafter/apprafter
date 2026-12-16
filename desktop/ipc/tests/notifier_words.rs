// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's words (WI-782), pinned from outside the crate: the accepted
//! typed facts of the diff leaves are rendered into title/body pairs and the
//! pure B100 approval notice, through the real [`words`] consumer and nothing
//! else. Every fact here comes out of the actual Rust producers — the
//! [`approvals`], [`applications`], [`platform`], [`backup_health`],
//! [`backup_completion`], [`backup_integrity`], [`reach`] trackers and the
//! [`gaps`] closer over pure core fixture reads — never a prebuilt
//! [`InboxItem`](apprafter_desktop_ipc::InboxItem), never a hand-written
//! title. Approved templates put the TARGET NAME in `<t>`: a title names the
//! target it is about, never the event time (found_at is the future inbox
//! entry's `at`, not a title slot); only the gap template's `<a>`/`<b>` span
//! bounds are rendered times, kept explicit and dateless for `0`/`u64::MAX`.
//! No inbox append, admission, storage, UI, OS delivery or native activation
//! exists anywhere: the full WI-698 seed guard stays until the real
//! source→item integration, and this leaf claims only the wording.
//!
//! Seeded credentials are declared synthetic test data shaped like real ones
//! (a three-part JWT, a kubeconfig `client_key_data` block, `password:` /
//! `bearer` key-values); every assertion runs against the words the functions
//! ACTUALLY returned, the raw fact is proven to carry the payload, and the
//! fact is re-compared afterwards so redaction is proven non-mutating.

use apprafter_core::fixtures::platform::NEWER;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::platform::{ConditionPolarity, ConditionView};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_desktop_ipc::{CheckGap, GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/words.rs"]
pub mod words;
// The eight diff leaves below each mount the shared private codec helper
// (`checkpoint_object.rs`) through their own accepted `#[path]` children, so
// this one crate loads that file once per parent; the resulting
// clippy::duplicate_mod is expected and is allowed narrowly here at the
// include sites, with the frozen producers untouched (GOTCHA-509).
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/backup_health.rs"]
pub mod backup_health;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/backup_integrity.rs"]
pub mod backup_integrity;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;
#[allow(clippy::duplicate_mod)]
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;
#[path = "../../src-tauri/src/notifier/redact.rs"]
pub mod redact;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use applications::AppTracker;
use approvals::{ApprovalBatch, ApprovalTracker};
use backup_completion::BackupCompletionTracker;
use backup_health::BackupHealthTracker;
use backup_integrity::BackupIntegrityTracker;
use gaps::{close_gap, CapturedCause};
use platform::PlatformTracker;
use reach::ReachTracker;
use words::{
    after_gap_words, approval_notice, approval_words, back_online_words, backup_failed_words,
    completion_words, condition_words, degraded_words, gap_words, integrity_failed_words,
    offline_words, recovered_words, update_words, warn_words, Words,
};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so trackers and readings agree without any invention here.
const TARGET: &str = "fixture-prod";

/// A synthetic three-part JWT: token-shaped, never a real secret.
const JWT_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJzZWNyZXQtcGF5bG9hZCJ9.c0000000000000000000secret";
/// A synthetic kubeconfig-shaped credential block: never a real key.
const KUBECONFIG_SEED: &str = "client_key_data: -----BEGIN RSA PRIVATE KEY-----\n\
    MIIBsecret-payload-material\n-----END RSA PRIVATE KEY-----";
/// A synthetic `password:` key-value: never a real secret.
const KV_SEED: &str = "password: hunter2-secret-payload";
/// A synthetic bearer credential: never a real token.
const BEARER_SEED: &str = "bearer abc123secret-payload-tail";

/// A pure core fixture read, declared synthetic fixture data.
fn fixture_report(case: StatusCase) -> StatusReport {
    fixture_status(case, fixed_now()).expect("a pure core fixture read")
}

/// The projection the trackers actually observe, stamped as given.
fn reading(report: &StatusReport, checked_at: u64) -> inputs::Reading<'_> {
    inputs::project_reading(report, checked_at)
}

/// A known-empty apps roll-up, or one carrying the given problem rows.
fn rollup(problems: Vec<ProblemApp>) -> AppRollup {
    AppRollup {
        checked: 1,
        problems,
        pinned: vec![],
        naming_failed: false,
        window_hours: PROBLEM_HORIZON_HOURS,
    }
}

/// One problem row with the given identity, registration and channels; at
/// least one channel is always present, as the core guarantees.
fn problem(
    namespace: &str,
    name: &str,
    registration: Option<AppRegistration>,
    held: Option<HeldReconcile>,
    newest: Option<LedgerProblem>,
) -> ProblemApp {
    let newest_present = newest.is_some();
    ProblemApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        registration,
        held,
        newest,
        ledger_count: u32::from(newest_present),
    }
}

/// A held reconcile with the given reason code and message words.
fn held(reason: &str, message: &str) -> Option<HeldReconcile> {
    Some(HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some("2026-10-01T09:00:00Z".to_string()),
    })
}

/// A ledger problem dated `2026-01-01T00:00:00Z` (`last_seen` parses, as the
/// horizon requires) whose message carries the given words.
fn ledger(message: &str) -> Option<LedgerProblem> {
    Some(LedgerProblem {
        reason: "LedgerProblem".to_string(),
        message: message.to_string(),
        first_seen: Some("2026-01-01T00:00:00Z".to_string()),
        last_seen: "2026-01-01T00:00:00Z".to_string(),
        count: 1,
    })
}

/// `2026-01-01T00:00:00Z` as epoch milliseconds, the ledger rows' stamp.
const LEDGER_MS: u64 = 1_767_225_600_000;

/// The joined registration the display tests use (ADR 0062's two labels).
fn registration() -> Option<AppRegistration> {
    Some(AppRegistration {
        application: Some("shop-app".to_string()),
        environment: Some("prod".to_string()),
    })
}

/// Overwrites the fixture's platform conditions with the given rows.
fn with_conditions(report: &mut StatusReport, conditions: Vec<ConditionView>) {
    let Section::Read { value: Some(view) } = &mut report.platform else {
        panic!("the healthy fixture read a platform stack");
    };
    view.conditions = conditions;
}

/// One attention condition row carrying the given words.
fn condition(type_: &str, status: &str, reason: &str, message: &str) -> ConditionView {
    ConditionView {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: reason.to_string(),
        message: message.to_string(),
        polarity: Some(ConditionPolarity::Positive),
        not_current: false,
        last_transition: Some("2026-10-01T09:00:00Z".to_string()),
    }
}

/// An enabled working backups view with the given last-success stamp.
fn working(last_success: &str) -> Option<BackupsView> {
    Some(BackupsView {
        enabled: true,
        health: Some(BackupHealth::Working {
            last_success: Some(last_success.to_string()),
        }),
        retention: None,
    })
}

/// An enabled failing backups view (the given reason, check verdict off).
fn failing(reason: &str) -> Option<BackupsView> {
    Some(BackupsView {
        enabled: true,
        health: Some(BackupHealth::Failing {
            reason: reason.to_string(),
            since: Some("2026-01-01T00:00:00Z".to_string()),
            check_verdict: false,
        }),
        retention: None,
    })
}

/// An enabled, check-failing backups view (the integrity predicate's shape).
fn check_bad(mark: &str, reason: &str) -> Option<BackupsView> {
    Some(BackupsView {
        enabled: true,
        health: Some(BackupHealth::Failing {
            reason: reason.to_string(),
            since: Some(mark.to_string()),
            check_verdict: true,
        }),
        retention: None,
    })
}

/// The known disabled view: the enabled flag is authoritative.
fn disabled() -> Option<BackupsView> {
    Some(BackupsView {
        enabled: false,
        health: None,
        retention: None,
    })
}

/// One actual [`PendingPlan`](apprafter_core::migration::PendingPlan) with a
/// complete B36 identity and the given classification.
fn plan(
    namespace: &str,
    name: &str,
    classification: Option<&str>,
) -> apprafter_core::migration::PendingPlan {
    apprafter_core::migration::PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: classification.map(str::to_string),
        created: Some("2026-10-01T09:00:00Z".to_string()),
    }
}

/// Overwrites the fixture's plans section with the given actual plans.
fn with_plans(report: &mut StatusReport, plans: Vec<apprafter_core::migration::PendingPlan>) {
    report.plans = Section::Read {
        value: apprafter_core::migration::PendingPlans { plans },
    };
}

/// The approval batches the real tracker emitted, one per read, for the
/// given target's own tracker (the reports must answer for it).
fn approval_batches_for(target: &str, reports: &[StatusReport]) -> Vec<ApprovalBatch> {
    let mut tracker = ApprovalTracker::new(target);
    let mut batches = Vec::new();
    for (step, report) in reports.iter().enumerate() {
        let at = (step as u64 + 1) * 60_000;
        batches.push(
            tracker
                .observe(&reading(report, at), at)
                .expect("the reading answers for the tracker's own target"),
        );
    }
    batches
}

/// The last read's batch for the fixture target: later reads carry the
/// non-initial facts.
fn last_approval_batch(reports: &[StatusReport]) -> ApprovalBatch {
    approval_batches_for(TARGET, reports)
        .pop()
        .expect("each comparable read answers with a batch")
}

/// A degraded fact with the given `found_at`, hand-built declared input.
fn degraded_fact_at(found_at: u64) -> applications::DegradedFact {
    applications::DegradedFact {
        target: TARGET.to_string(),
        namespace: "shop".to_string(),
        name: "shop-1".to_string(),
        source: applications::OccurrenceSource::Held,
        occurrence: "2026-10-01T09:00:00Z".to_string(),
        reason: "HeldReconcile".to_string(),
        message: "held message".to_string(),
        registration: None,
        naming_failed: false,
        found_at,
        kind: InboxKind::Degraded,
    }
}

/// An approval fact with the given `found_at`, hand-built declared input.
fn approval_fact_at(found_at: u64) -> approvals::ApprovalFound {
    approvals::ApprovalFound {
        target: TARGET.to_string(),
        namespace: "shop".to_string(),
        name: "shop-1".to_string(),
        created: "2026-10-01T09:00:00Z".to_string(),
        classification: Some("destructive".to_string()),
        found_at,
        initial: false,
        kind: InboxKind::Approval,
    }
}

/// An offline fact with the given `found_at`, hand-built declared input.
fn offline_fact_at(found_at: u64) -> reach::OfflineFact {
    reach::OfflineFact {
        target: TARGET.to_string(),
        source: inputs::ReachKind::Unauthorized,
        occurrences: 1,
        initial: false,
        found_at,
        kind: InboxKind::Offline,
    }
}

// ---------------------------------------------------------------------------
// Titles carry the TARGET NAME, never the event time (review r4).
// ---------------------------------------------------------------------------

/// `<t>` in the approved templates is the target name: the same fact with
/// `found_at` `0` and `u64::MAX` produces IDENTICAL target-bearing titles,
/// and no title ever spells a clock string (`1970`/epoch ms) where the
/// target belongs. The gap template's span bounds stay the one rendered
/// time (pinned in the gap tests below).
#[test]
fn titles_carry_the_target_and_never_the_event_time() {
    let cases = [0, u64::MAX];
    for found_at in cases {
        let words = approval_words(&approval_fact_at(found_at));
        assert_eq!(
            words.title, "Approval needed on fixture-prod",
            "{}",
            words.title
        );
        assert!(
            !words.title.contains("1970") && !words.title.contains("epoch"),
            "a clock string must not stand where the target belongs: {}",
            words.title
        );
        let words = degraded_words(&degraded_fact_at(found_at));
        assert_eq!(
            words.title, "shop/shop-1 reports a problem on fixture-prod",
            "{}",
            words.title
        );
        assert!(
            !words.title.contains("1970") && !words.title.contains("epoch"),
            "{}",
            words.title
        );
        let words = offline_words(&offline_fact_at(found_at));
        assert_eq!(
            words.title, "fixture-prod became unreachable",
            "{}",
            words.title
        );
        assert!(
            !words.title.contains("1970") && !words.title.contains("epoch"),
            "{}",
            words.title
        );
    }
}

// ---------------------------------------------------------------------------
// Approval words (InboxKind::Approval) — tracker-produced facts.
// ---------------------------------------------------------------------------

/// The approval entry's words over a tracker-produced fact: the mandated
/// title with the TARGET name, the `ns/name · classification` body — and a
/// seeded classification is redacted before it lands there, while the raw
/// fact still carries the payload and stays untouched.
#[test]
fn approval_words_redact_the_classification_and_pin_the_template() {
    let mut report = fixture_report(StatusCase::Healthy);
    with_plans(&mut report, vec![plan("shop", "shop-1", Some(KV_SEED))]);
    let mut empty = fixture_report(StatusCase::Healthy);
    with_plans(&mut empty, vec![]);
    let batch = last_approval_batch(&[empty, report.clone()]);
    let fact = &batch.found[0];

    let words = approval_words(fact);
    assert_eq!(
        words.title, "Approval needed on fixture-prod",
        "{}",
        words.title
    );
    let head = redact::message_head(KV_SEED);
    assert_eq!(
        words.body,
        format!("shop/shop-1 · {head}"),
        "{}",
        words.body
    );
    assert!(
        !words.body.contains("hunter2-secret-payload"),
        "the payload must not ride the words: {}",
        words.body
    );
    assert!(
        fact.classification
            .as_deref()
            .unwrap_or("")
            .contains("hunter2-secret-payload"),
        "the raw seeded fact carries the payload: {fact:?}"
    );
    let before = fact.clone();
    assert_eq!(
        approval_words(fact),
        words,
        "the fact is unchanged by rendering"
    );
    assert_eq!(*fact, before, "the source fact remains Eq");
}

/// B93's first-snapshot marker: an initial fact says the problem was already
/// the case when AppRafter started checking; a later fact does not.
#[test]
fn approval_initial_fact_carries_the_first_snapshot_marker() {
    let mut initial_report = fixture_report(StatusCase::Healthy);
    with_plans(&mut initial_report, vec![plan("shop", "shop-1", None)]);
    let initial = &approval_batches_for(TARGET, &[initial_report])[0].found[0];
    let words = approval_words(initial);
    assert!(
        words
            .body
            .ends_with(" — already the case when AppRafter started checking"),
        "{}",
        words.body
    );
    assert_eq!(
        words.body,
        "shop/shop-1 — already the case when AppRafter started checking"
    );

    let mut baseline = fixture_report(StatusCase::Healthy);
    with_plans(&mut baseline, vec![]);
    let mut later = fixture_report(StatusCase::Healthy);
    with_plans(&mut later, vec![plan("shop", "shop-1", None)]);
    let fact = &last_approval_batch(&[baseline, later]).found[0];
    let words = approval_words(fact);
    assert_eq!(words.body, "shop/shop-1", "{}", words.body);
}

/// A plan without a classification lists the CR identity alone; a later
/// fact (after a known-empty baseline) carries no first-snapshot marker.
#[test]
fn approval_without_classification_lists_identity_only() {
    let mut baseline = fixture_report(StatusCase::Healthy);
    with_plans(&mut baseline, vec![]);
    let mut report = fixture_report(StatusCase::Healthy);
    with_plans(&mut report, vec![plan("shop", "shop-1", None)]);
    let fact = &last_approval_batch(&[baseline, report]).found[0];
    assert_eq!(approval_words(fact).body, "shop/shop-1");
}

// ---------------------------------------------------------------------------
// The pure B100 approval notice — no OS send, no plan payload.
// ---------------------------------------------------------------------------

/// The notice is quiet (None) on a first comparable read's initial facts and
/// on zero eligible facts; the first later batch is the eligible one.
#[test]
fn approval_notice_is_quiet_on_initial_and_zero_batches() {
    let mut initial = fixture_report(StatusCase::Healthy);
    with_plans(&mut initial, vec![plan("shop", "shop-1", None)]);
    let initial = approval_batches_for(TARGET, &[initial])
        .pop()
        .expect("a batch");
    assert_eq!(
        approval_notice(&initial),
        None,
        "initial approvals are inbox-only"
    );

    let mut baseline = fixture_report(StatusCase::Healthy);
    with_plans(&mut baseline, vec![]);
    let baseline_batch = approval_batches_for(TARGET, &[baseline.clone()])
        .pop()
        .expect("a batch");
    assert_eq!(
        approval_notice(&baseline_batch),
        None,
        "a known-empty batch has nothing to notify"
    );

    let mut empty_again = fixture_report(StatusCase::Healthy);
    with_plans(&mut empty_again, vec![]);
    let empty_again = approval_batches_for(TARGET, &[baseline, empty_again])
        .pop()
        .expect("a batch");
    assert_eq!(
        approval_notice(&empty_again),
        None,
        "zero eligible candidates stay quiet"
    );
}

/// The notice counts eligible facts through the accepted
/// `notification_candidate` marker only: natural singular and plural, and
/// only the target and the count reach the notice, in any field.
#[test]
fn approval_notice_counts_singular_plural_and_carries_only_target_and_count() {
    let mut baseline = fixture_report(StatusCase::Healthy);
    with_plans(&mut baseline, vec![]);
    let mut one = fixture_report(StatusCase::Healthy);
    with_plans(
        &mut one,
        vec![plan("shop", "shop-1", Some("CLASSIFIED-LEAK"))],
    );
    let batch = last_approval_batch(&[baseline.clone(), one.clone()]);
    let notice = approval_notice(&batch).expect("one eligible fact notifies");
    assert_eq!(notice.title, "Approval needed");
    assert_eq!(notice.target, TARGET);
    assert_eq!(notice.eligible, 1);
    assert_eq!(
        notice.body,
        "fixture-prod: 1 change waits for your approval"
    );
    let debug = format!("{notice:?}");
    assert!(
        !debug.contains("CLASSIFIED-LEAK") && !debug.contains("shop-1") && !debug.contains("shop"),
        "no plan name, namespace or classification reaches the notice: {debug}"
    );
    assert!(
        batch.found[0].classification.as_deref() == Some("CLASSIFIED-LEAK"),
        "the raw fact keeps its payload: {batch:?}"
    );

    let mut two = fixture_report(StatusCase::Healthy);
    with_plans(
        &mut two,
        vec![plan("shop", "shop-1", None), plan("shop", "shop-2", None)],
    );
    let batch = last_approval_batch(&[baseline, two]);
    let notice = approval_notice(&batch).expect("two eligible facts notify");
    assert_eq!(notice.eligible, 2);
    assert_eq!(
        notice.body,
        "fixture-prod: 2 changes wait for your approval"
    );
}

/// Two real trackers over two different targets each emit their own batch:
/// one notice per target, its count from that batch alone — a second
/// target's eligible approval never merges into the first notice.
#[test]
fn approval_notice_keeps_batches_per_target() {
    let mut baseline_a = fixture_report(StatusCase::Healthy);
    with_plans(&mut baseline_a, vec![]);
    let mut one_a = fixture_report(StatusCase::Healthy);
    with_plans(&mut one_a, vec![plan("shop", "shop-1", None)]);
    let batch_a = last_approval_batch(&[baseline_a, one_a]);

    let mut report_b = fixture_report(StatusCase::Healthy);
    report_b.target.name = "fixture-2".to_string();
    let mut baseline_b = report_b.clone();
    with_plans(&mut baseline_b, vec![]);
    with_plans(
        &mut report_b,
        vec![plan("shop", "shop-9", Some("CLASSIFIED-LEAK"))],
    );
    let batch_b = approval_batches_for("fixture-2", &[baseline_b, report_b])
        .pop()
        .expect("the second tracker answers for its own target");

    let notice_a = approval_notice(&batch_a).expect("target one notifies");
    let notice_b = approval_notice(&batch_b).expect("target two notifies");
    assert_eq!(notice_a.target, TARGET);
    assert_eq!(notice_b.target, "fixture-2");
    assert_eq!(
        notice_a.eligible, 1,
        "no cross-target merge into target one"
    );
    assert_eq!(
        notice_b.eligible, 1,
        "no cross-target merge into target two"
    );
    assert_eq!(
        notice_a.body,
        "fixture-prod: 1 change waits for your approval"
    );
    assert_eq!(notice_b.body, "fixture-2: 1 change waits for your approval");
    let debug = format!("{notice_b:?}");
    assert!(
        !debug.contains("CLASSIFIED-LEAK") && !debug.contains("shop-9"),
        "the second notice carries no plan payload either: {debug}"
    );
}

// ---------------------------------------------------------------------------
// Degraded words (InboxKind::Degraded) — tracker-produced facts.
// ---------------------------------------------------------------------------

/// The degraded entry's words over a tracker-produced fact: the display joins
/// the fact's own registration (`application (environment)`), the title is
/// the mandated template with the TARGET name, and the body carries the
/// sanitized reason plus the redacted message head — the JWT seed never
/// lands, the raw fact keeps its payload, and rendering mutates nothing.
#[test]
fn degraded_words_join_display_and_redact_the_cause() {
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut degraded = baseline.clone();
    degraded.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            registration(),
            held("HeldReconcile", &format!("sync blocked {}", JWT_SEED)),
            None,
        )]),
    };
    let batch = tracker
        .observe(&reading(&degraded, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let fact = &batch.degraded[0];
    assert_eq!(fact.kind, InboxKind::Degraded);

    let words = degraded_words(fact);
    assert_eq!(
        words.title, "shop-app (prod) reports a problem on fixture-prod",
        "{}",
        words.title
    );
    let combined = format!("HeldReconcile: sync blocked {JWT_SEED}");
    assert_eq!(
        words.body,
        format!("reason: {}", redact::message_head(&combined)),
        "{}",
        words.body
    );
    assert!(
        !words.body.contains("secret") && !words.body.contains("eyJ"),
        "the seeded payload must not ride the words: {}",
        words.body
    );
    assert!(
        fact.message.contains(JWT_SEED),
        "the raw seeded fact carries the payload: {fact:?}"
    );
    let before = fact.clone();
    let _ = degraded_words(fact);
    assert_eq!(*fact, before, "the source fact remains Eq");
}

/// The display falls back to the CR's own namespace/name when no real
/// matching join is supplied — a missing registration and a registration
/// without an application label both stay honest, never an invented name.
#[test]
fn degraded_display_falls_back_to_cr_identity() {
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut degraded = baseline.clone();
    degraded.apps = Section::Read {
        value: rollup(vec![
            problem(
                "shop",
                "shop-1",
                None,
                held("HeldReconcile", "held without a join"),
                None,
            ),
            problem(
                "shop",
                "shop-2",
                Some(AppRegistration {
                    application: None,
                    environment: Some("prod".to_string()),
                }),
                held("HeldReconcile", "held without an application label"),
                None,
            ),
        ]),
    };
    let batch = tracker
        .observe(&reading(&degraded, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    assert_eq!(batch.degraded.len(), 2, "{batch:?}");
    let words = degraded_words(&batch.degraded[0]);
    assert_eq!(words.title, "shop/shop-1 reports a problem on fixture-prod");
    let words = degraded_words(&batch.degraded[1]);
    assert_eq!(words.title, "shop/shop-2 reports a problem on fixture-prod");
}

/// A kubeconfig-shaped seed in the cause message is redacted into the body,
/// with the fact's own reason words carried beside it.
#[test]
fn degraded_words_redact_kubeconfig_shaped_seeds() {
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut degraded = baseline.clone();
    degraded.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("HeldReconcile", KUBECONFIG_SEED),
            None,
        )]),
    };
    let batch = tracker
        .observe(&reading(&degraded, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let fact = &batch.degraded[0];
    let words = degraded_words(fact);
    assert!(
        words.body.starts_with("reason: HeldReconcile: "),
        "the fact's own reason words stay in the body: {}",
        words.body
    );
    assert!(
        words.body.contains("[redacted]"),
        "the kubeconfig block must be redacted: {}",
        words.body
    );
    assert!(
        !words.body.contains("secret-payload-material") && !words.body.contains("PRIVATE KEY"),
        "the seeded material must not ride the words: {}",
        words.body
    );
    assert!(
        fact.message.contains("secret-payload-material"),
        "the raw seeded fact carries the payload"
    );
}

/// The degraded body carries the actual reason AND the redacted message:
/// distinct reason/message words both appear; an empty message leaves the
/// reason; an empty reason leaves the message head; both empty say nothing.
#[test]
fn degraded_body_carries_reason_and_message_distinctly() {
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut distinct = baseline.clone();
    distinct.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("QuotaExceeded", &format!("reconcile blocked {KV_SEED}")),
            None,
        )]),
    };
    let batch = tracker
        .observe(&reading(&distinct, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let words = degraded_words(&batch.degraded[0]);
    let head = redact::message_head(&format!("QuotaExceeded: reconcile blocked {KV_SEED}"));
    assert_eq!(words.body, format!("reason: {head}"), "{}", words.body);
    assert!(
        words.body.contains("QuotaExceeded"),
        "the reason words must be carried: {}",
        words.body
    );
    assert!(
        !words.body.contains("hunter2-secret-payload"),
        "the seeded payload must not ride the words: {}",
        words.body
    );

    let mut no_message = baseline.clone();
    no_message.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("QuotaExceeded", ""),
            None,
        )]),
    };
    let mut tracker = AppTracker::new(TARGET);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let batch = tracker
        .observe(&reading(&no_message, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let words = degraded_words(&batch.degraded[0]);
    assert_eq!(words.body, "reason: QuotaExceeded", "{}", words.body);

    let mut no_reason = baseline.clone();
    no_reason.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("", &format!("reconcile blocked {KV_SEED}")),
            None,
        )]),
    };
    let mut tracker = AppTracker::new(TARGET);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let batch = tracker
        .observe(&reading(&no_reason, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let words = degraded_words(&batch.degraded[0]);
    let head = redact::message_head(&format!("reconcile blocked {KV_SEED}"));
    assert_eq!(words.body, format!("reason: {head}"), "{}", words.body);

    let mut both_empty = baseline.clone();
    both_empty.apps = Section::Read {
        value: rollup(vec![problem("shop", "shop-1", None, held("", ""), None)]),
    };
    let mut tracker = AppTracker::new(TARGET);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let batch = tracker
        .observe(&reading(&both_empty, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    assert_eq!(
        degraded_words(&batch.degraded[0]).body,
        "",
        "a fully empty cause says nothing"
    );
}

/// The message head stays within its 160-scalar bound AFTER redaction of the
/// full input: a secret beyond the cap is doubly absent, and a long benign
/// fragment is cut, never clamped into fabrication.
#[test]
fn degraded_message_head_is_capped_after_full_input_redaction() {
    let long = format!("{} {}", "benign context ".repeat(20), KV_SEED);
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut degraded = baseline.clone();
    degraded.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("HeldReconcile", &long),
            None,
        )]),
    };
    let batch = tracker
        .observe(&reading(&degraded, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let words = degraded_words(&batch.degraded[0]);
    let head = words
        .body
        .strip_prefix("reason: HeldReconcile: ")
        .expect("the labeled body with the reason words");
    assert!(
        head.chars().count() <= 160,
        "the head must stay within 160 Unicode scalars: {}",
        head.chars().count()
    );
    assert!(
        !words.body.contains("hunter2-secret-payload"),
        "the seeded payload must not ride the words: {}",
        words.body
    );

    let mut short = fixture_report(StatusCase::Healthy);
    short.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("HeldReconcile", &format!("sync failed {KV_SEED}")),
            None,
        )]),
    };
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let batch = tracker
        .observe(&reading(&short, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let words = degraded_words(&batch.degraded[0]);
    assert!(
        words.body.contains("password: [redacted]"),
        "the in-cap secret is redacted by the full-input scan: {}",
        words.body
    );
    assert!(
        !words.body.contains("hunter2-secret-payload"),
        "{}",
        words.body
    );
}

/// Empty and unusual fragments: a whitespace-only message collapses away
/// behind the reason words, and a long Unicode fragment stays within the
/// scalar bound without panicking on char boundaries.
#[test]
fn degraded_words_handle_empty_whitespace_and_unicode_fragments() {
    let long_unicode = "emoji 🌀 mix".repeat(60);
    let cases = [
        "",
        "  \n\t ",
        "背景確認 🌀 クラスタ同期",
        long_unicode.as_str(),
    ];
    for message in cases {
        let mut tracker = AppTracker::new(TARGET);
        let mut baseline = fixture_report(StatusCase::Healthy);
        baseline.apps = Section::Read {
            value: rollup(vec![]),
        };
        tracker
            .observe(&reading(&baseline, 1_000), 1_000)
            .expect("the reading answers for this tracker");
        let mut degraded = baseline.clone();
        degraded.apps = Section::Read {
            value: rollup(vec![problem(
                "αγορά",
                "圈-1-🌀",
                None,
                held("HeldReconcile", message),
                None,
            )]),
        };
        let batch = tracker
            .observe(&reading(&degraded, 2_000), 2_000)
            .expect("the reading answers for this tracker");
        let fact = &batch.degraded[0];
        let words = degraded_words(fact);
        assert!(
            words.title.contains("αγορά/圈-1-🌀"),
            "identity rides verbatim: {}",
            words.title
        );
        let head = words
            .body
            .strip_prefix("reason: HeldReconcile")
            .unwrap_or("");
        assert!(
            head.chars().count() <= 160,
            "the head must stay within 160 Unicode scalars"
        );
    }
}

// ---------------------------------------------------------------------------
// Recovered words (InboxKind::Recovered) — tracker-produced facts.
// ---------------------------------------------------------------------------

/// A recovered fact from the real tracker: baseline empty, a ledger problem,
/// then the row gone. The explicit render-only registration context decides
/// the display; `None` falls back to the CR identity — both pinned.
#[test]
fn recovered_words_use_the_explicit_render_only_registration() {
    let (fact, _) = recovered_via_tracker(60 * 60 * 2 * 1000);
    let joined = recovered_words(&fact, registration().as_ref());
    assert_eq!(
        joined.title, "shop-app (prod) recovered on fixture-prod",
        "{}",
        joined.title
    );
    assert_eq!(joined.body, "the source no longer lists this problem");
    let fallback = recovered_words(&fact, None);
    assert_eq!(
        fallback.title, "shop/shop-1 recovered on fixture-prod",
        "{}",
        fallback.title
    );
}

/// `HorizonElapsed` says exactly `<display>: no problem reported for 24 h`.
#[test]
fn recovered_horizon_elapsed_says_no_problem_reported_for_24h() {
    // 25 h past the ledger's last sighting: strictly past Core's 24 h
    // horizon at this reading's own checked_at.
    let (fact, _) = recovered_via_tracker(25 * 60 * 60 * 1000);
    assert_eq!(
        fact.reason,
        applications::RecoveryReason::HorizonElapsed,
        "{fact:?}"
    );
    let words = recovered_words(&fact, None);
    assert_eq!(words.title, "shop/shop-1 recovered on fixture-prod");
    assert_eq!(words.body, "shop/shop-1: no problem reported for 24 h");
}

/// `HorizonElapsed` retains the 24 h truth even when a remaining problem
/// exists: the scoped title never claims the whole app recovered, and the
/// body keeps both the horizon words and the remaining-problem mention.
#[test]
fn recovered_horizon_elapsed_keeps_24h_truth_with_remaining_problem() {
    let fact = applications::RecoveredFact {
        target: TARGET.to_string(),
        namespace: "shop".to_string(),
        name: "shop-1".to_string(),
        source: applications::OccurrenceSource::Ledger,
        occurrence: "2026-01-01T00:00:00Z".to_string(),
        reason: applications::RecoveryReason::HorizonElapsed,
        remaining_problem: true,
        found_at: 1_000,
        kind: InboxKind::Recovered,
    };
    let words = recovered_words(&fact, None);
    assert_eq!(
        words.title, "shop/shop-1: a problem occurrence was retired on fixture-prod",
        "{}",
        words.title
    );
    assert!(
        !words.title.contains("recovered"),
        "the title must not claim the app recovered: {}",
        words.title
    );
    assert_eq!(
        words.body,
        "shop/shop-1: no problem reported for 24 h — another reported problem remains"
    );
}

/// `remaining_problem` never claims the whole application healthy or
/// recovered: the entry scopes itself to the retired occurrence and says
/// another reported problem remains.
#[test]
fn recovered_remaining_problem_never_claims_whole_app_health() {
    let mut tracker = AppTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut held_and_ledger = baseline.clone();
    held_and_ledger.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            held("HeldReconcile", "held message"),
            ledger("ledger message"),
        )]),
    };
    tracker
        .observe(&reading(&held_and_ledger, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let mut hold_gone = baseline.clone();
    hold_gone.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            None,
            ledger("ledger message"),
        )]),
    };
    let batch = tracker
        .observe(&reading(&hold_gone, 3_000), 3_000)
        .expect("the reading answers for this tracker");
    let fact = &batch.recovered[0];
    assert!(fact.remaining_problem, "{fact:?}");
    let words = recovered_words(fact, None);
    assert!(
        !words.title.contains("recovered"),
        "the title must not claim the app recovered: {}",
        words.title
    );
    assert_eq!(
        words.title, "shop/shop-1: a problem occurrence was retired on fixture-prod",
        "{}",
        words.title
    );
    assert_eq!(
        words.body,
        "the operator's hold was cleared — another reported problem remains"
    );
}

/// `HeldCleared` keeps the mandated recovered title with its honest body.
/// The real tracker can only mint `HeldCleared` with a remaining ledger
/// problem (a still-listed row must carry a channel, and with the hold gone
/// that channel is the ledger — the scoped case above), so this declared
/// fact pins the reason's own body words for the ledger-free shape.
#[test]
fn recovered_held_cleared_words_pin_the_reason_body() {
    let fact = applications::RecoveredFact {
        target: TARGET.to_string(),
        namespace: "shop".to_string(),
        name: "shop-1".to_string(),
        source: applications::OccurrenceSource::Held,
        occurrence: "2026-10-01T09:00:00Z".to_string(),
        reason: applications::RecoveryReason::HeldCleared,
        remaining_problem: false,
        found_at: 1_000,
        kind: InboxKind::Recovered,
    };
    let words = recovered_words(&fact, None);
    assert_eq!(words.title, "shop/shop-1 recovered on fixture-prod");
    assert_eq!(words.body, "the operator's hold was cleared");
}

/// Runs the real app tracker to one honest recovery: baseline, then a ledger
/// problem, then the row gone at `checked_at` = ledger stamp + the given
/// offset (the reached read decides `HorizonElapsed` vs `NoLongerReported`).
fn recovered_via_tracker(offset_ms: u64) -> (applications::RecoveredFact, Vec<StatusReport>) {
    let mut tracker = AppTracker::new(TARGET);
    let baseline = fixture_report(StatusCase::Healthy);
    let mut with_row = baseline.clone();
    with_row.apps = Section::Read {
        value: rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            None,
            ledger("ledger message"),
        )]),
    };
    let mut after = baseline.clone();
    after.apps = Section::Read {
        value: rollup(vec![]),
    };
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    tracker
        .observe(&reading(&with_row, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let checked_at = LEDGER_MS + offset_ms;
    let batch = tracker
        .observe(&reading(&after, checked_at), checked_at)
        .expect("the reading answers for this tracker");
    (batch.recovered[0].clone(), vec![baseline, with_row, after])
}

// ---------------------------------------------------------------------------
// Platform condition and update words — tracker-produced facts.
// ---------------------------------------------------------------------------

/// The platform entry's words over a tracker-produced fact: the mandated
/// `<target>: <Type> is not healthy` title and the redacted reason body; a
/// seeded bearer credential never lands, and the raw fact keeps it.
#[test]
fn condition_words_platform_pins_title_and_redacts_reason() {
    let mut tracker = PlatformTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    with_conditions(&mut baseline, vec![]);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut bad = baseline.clone();
    with_conditions(
        &mut bad,
        vec![condition(
            "ReconcileStalled",
            "False",
            &format!("stalled {BEARER_SEED}"),
            "the reconcile is stalled",
        )],
    );
    let batch = tracker
        .observe(&reading(&bad, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let platform::PlatformFact::Condition(fact) = &batch.facts[0] else {
        panic!("expected a condition fact: {batch:?}")
    };
    assert_eq!(fact.kind, InboxKind::Platform);
    let words = condition_words(fact);
    assert_eq!(
        words.title, "fixture-prod: ReconcileStalled is not healthy",
        "{}",
        words.title
    );
    let head = redact::message_head(&format!("stalled {BEARER_SEED}"));
    assert_eq!(words.body, format!("reason: {head}"), "{}", words.body);
    assert!(
        !words.body.contains("abc123secret-payload-tail"),
        "the seeded bearer payload must not ride the words: {}",
        words.body
    );
    assert!(
        fact.reason.contains("abc123secret-payload-tail"),
        "the raw seeded fact carries the payload"
    );
}

/// The pressure entry's words: `Disk pressure on <target>` over the redacted
/// message head — the producer's own `Pressure` kind, no health test here.
#[test]
fn condition_words_pressure_pins_title_and_redacts_message() {
    let mut tracker = PlatformTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    with_conditions(&mut baseline, vec![]);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut pressure = baseline.clone();
    with_conditions(
        &mut pressure,
        vec![condition(
            "NodeDiskPressure",
            "True",
            "NodeHasDiskPressure",
            KUBECONFIG_SEED,
        )],
    );
    let batch = tracker
        .observe(&reading(&pressure, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let platform::PlatformFact::Condition(fact) = &batch.facts[0] else {
        panic!("expected a condition fact: {batch:?}")
    };
    assert_eq!(fact.kind, InboxKind::Pressure);
    let words = condition_words(fact);
    assert_eq!(
        words.title, "Disk pressure on fixture-prod",
        "{}",
        words.title
    );
    assert!(
        words.body.contains("[redacted]"),
        "the kubeconfig block must be redacted: {}",
        words.body
    );
    assert!(
        !words.body.contains("secret-payload-material"),
        "the seeded material must not ride the words: {}",
        words.body
    );
    assert!(
        fact.message.contains("secret-payload-material"),
        "the raw seeded fact carries the payload"
    );
}

/// The update entry's words: Core's already-computed candidate rides the
/// mandated title, clean candidate text passes unchanged, and there is no
/// semver parsing, comparing or invention — and no body.
#[test]
fn update_words_carry_the_core_candidate_without_semver() {
    let mut tracker = PlatformTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    with_conditions(&mut baseline, vec![]);
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut newer = baseline.clone();
    newer.summary.upgrade_available = Some(NEWER.to_string());
    let batch = tracker
        .observe(&reading(&newer, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let platform::PlatformFact::Update(fact) = &batch.facts[0] else {
        panic!("expected an update fact: {batch:?}")
    };
    assert_eq!(fact.kind, InboxKind::Update);
    let words = update_words(fact);
    assert_eq!(
        words.title,
        format!("Platform {NEWER} is available on fixture-prod"),
        "{}",
        words.title
    );
    assert_eq!(words.body, "", "the approved pattern names the title only");
}

// ---------------------------------------------------------------------------
// Backup words — tracker-produced facts.
// ---------------------------------------------------------------------------

/// The backup-completed entry's words over a tracker-produced fact: the raw
/// last-success stamp as the body, never re-spelled for a clean RFC 3339
/// stamp, with the mandated title naming the target.
#[test]
fn completion_words_pin_title_and_raw_stamp_body() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.backups = working("2026-01-01T00:00:00Z");
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut completed = baseline.clone();
    completed.backups = working("2026-01-02T00:00:00Z");
    let batch = tracker
        .observe(&reading(&completed, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let fact = &batch.completions[0];
    assert_eq!(fact.kind, InboxKind::Backup);
    let words = completion_words(fact);
    assert_eq!(words.title, "Backup completed on fixture-prod");
    assert_eq!(words.body, "2026-01-02T00:00:00Z", "{}", words.body);
}

/// The backups-failing entry's words over the real fixture-produced failing
/// view: the already-produced reason is the body's authorized neutral copy,
/// redacted; a seeded `password:` variant never lands either.
#[test]
fn backup_failed_words_sanitize_the_produced_reason() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let report = fixture_report(StatusCase::BackupsFailing);
    let batch = tracker
        .observe(&reading(&report, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let fact = batch
        .backup_failed
        .expect("the fixture's failing view emits");
    assert_eq!(fact.kind, InboxKind::BackupFailed);
    let words = backup_failed_words(&fact);
    assert_eq!(words.title, "Backups are failing on fixture-prod");
    let head = redact::message_head(&fact.reason);
    assert_eq!(words.body, format!("reason: {head}"), "{}", words.body);

    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.backups = failing(&format!("runner died {KV_SEED}"));
    let batch = tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let fact = batch.backup_failed.expect("a first failing view emits");
    let words = backup_failed_words(&fact);
    assert!(
        !words.body.contains("hunter2-secret-payload"),
        "the seeded payload must not ride the words: {}",
        words.body
    );
    assert!(
        words.body.contains("[redacted]"),
        "the seeded secret must be redacted: {}",
        words.body
    );
    assert!(
        fact.reason.contains("hunter2-secret-payload"),
        "the raw seeded fact carries the payload"
    );
}

/// The integrity entry's words: the mandated title, no body — the pattern
/// names none for this kind.
#[test]
fn integrity_words_pin_the_title_only() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut baseline = fixture_report(StatusCase::Healthy);
    baseline.backups = check_bad("2026-01-01T00:00:00Z", "check failed");
    tracker
        .observe(&reading(&baseline, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut worse = baseline.clone();
    worse.backups = check_bad("2026-01-02T00:00:00Z", "check failed");
    let batch = tracker
        .observe(&reading(&worse, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let fact = batch.integrity_failed.expect("a new raw mark emits");
    assert_eq!(fact.kind, InboxKind::IntegrityFailed);
    let words = integrity_failed_words(&fact);
    assert_eq!(words.title, "A backup check failed on fixture-prod");
    assert_eq!(words.body, "", "the approved pattern names the title only");
}

/// The warning entry's words over a tracker-produced fact: `<target> has no
/// scheduled backup`, and no body.
#[test]
fn warn_words_pin_the_title_only() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut enabled = fixture_report(StatusCase::Healthy);
    enabled.backups = working("2026-01-01T00:00:00Z");
    tracker
        .observe(&reading(&enabled, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let mut off = enabled.clone();
    off.backups = disabled();
    let batch = tracker
        .observe(&reading(&off, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let fact = batch
        .warn
        .expect("a known enabled-to-disabled change warns");
    assert_eq!(fact.kind, InboxKind::Warn);
    let words = warn_words(&fact);
    assert_eq!(words.title, "fixture-prod has no scheduled backup");
    assert_eq!(words.body, "");
}

// ---------------------------------------------------------------------------
// Reach words — tracker-produced facts.
// ---------------------------------------------------------------------------

/// The offline entry's words over a tracker-produced fact: `<target> became
/// unreachable` over reach-kind words only, and the return entry's
/// `<target> is reachable again`; an `Unauthorized` source names the
/// refusal, never an address, stderr or diagnostic.
#[test]
fn offline_and_back_online_words_pin_the_templates() {
    let unreachable = fixture_report(StatusCase::Unreachable);
    let reached = fixture_report(StatusCase::Healthy);
    let mut tracker = ReachTracker::new(TARGET);
    tracker
        .observe(&reading(&unreachable, 1_000), 1_000)
        .expect("the reading answers for this tracker");
    let batch = tracker
        .observe(&reading(&unreachable, 2_000), 2_000)
        .expect("the reading answers for this tracker");
    let offline = batch.offline.expect("two distinct bad reads confirm");
    assert_eq!(offline.kind, InboxKind::Offline);
    let words = offline_words(&offline);
    assert_eq!(words.title, "fixture-prod became unreachable");
    assert_eq!(
        words.body, "the cluster API could not be reached",
        "{}",
        words.body
    );

    let batch = tracker
        .observe(&reading(&reached, 3_000), 3_000)
        .expect("the reading answers for this tracker");
    let back = batch
        .back_online
        .expect("a reached read confirms the return");
    assert_eq!(back.kind, InboxKind::BackOnline);
    let words = back_online_words(&back);
    assert_eq!(words.title, "fixture-prod is reachable again");
    assert_eq!(words.body, "", "the approved pattern names the title only");

    let words = offline_words(&offline_fact_at(0));
    assert_eq!(words.title, "fixture-prod became unreachable");
    assert_eq!(
        words.body, "the cluster API refused access",
        "{}",
        words.body
    );
}

// ---------------------------------------------------------------------------
// Gap words — facts from the real closer; the ONE time-rendering template.
// ---------------------------------------------------------------------------

/// The gap entry's words for all four captured reasons: the mandated
/// `Not checked from <a> to <b> — <captured reason words>` title, the target
/// named only where the reason names it, and no current store mode input
/// anywhere (the words take the captured fact alone).
#[test]
fn gap_words_pin_the_span_and_all_four_captured_reasons() {
    let cadence = 60_000u64;
    let cases = [
        (
            gaps::CapturedCause::capture_lock_pause(Some(true))
                .expect("a protected pause mints the token"),
            "AppRafter was locked",
        ),
        (
            CapturedCause::capture_not_running(),
            "AppRafter was not running",
        ),
        (
            CapturedCause::capture_store_refused(),
            "the target store could not be used",
        ),
        (
            CapturedCause::capture_target_off(),
            "notifications were off for fixture-prod",
        ),
    ];
    for (cause, reason_words) in cases {
        let fact = close_gap(
            TARGET,
            Some(1_767_225_600_000),
            1_767_225_600_000 + 4 * cadence,
            cadence,
            Some(cause),
            9_999,
        )
        .expect("the qualified span closes")
        .expect("into a gap fact");
        assert_eq!(fact.kind(), InboxKind::Gap);
        assert!(fact.read(), "a gap row is never unread");
        let words = gap_words(&fact);
        assert_eq!(
            words.title,
            format!(
                "Not checked from 2026-01-01 00:00 UTC to 2026-01-01 00:04 UTC — {reason_words}"
            ),
            "{}",
            words.title
        );
        assert_eq!(words.body, "", "the approved pattern names the title only");
    }
}

/// Undateable span bounds stay explicit: `0` renders as the epoch instant,
/// `u64::MAX` as its number with an unknown date — no clamp, no fabricated
/// timestamp.
#[test]
fn gap_words_keep_undateable_bounds_explicit() {
    let fact = close_gap(
        TARGET,
        Some(0),
        u64::MAX,
        1,
        Some(CapturedCause::capture_not_running()),
        9_999,
    )
    .expect("the qualified span closes")
    .expect("into a gap fact");
    let words = gap_words(&fact);
    assert_eq!(
        words.title,
        "Not checked from 1970-01-01 00:00 UTC to epoch 18446744073709551615 ms (date unknown) \
         — AppRafter was not running",
        "{}",
        words.title
    );
}

/// The `found after` wording reuses the same captured reason words, never a
/// reinterpretation from any current mode.
#[test]
fn after_gap_words_reuse_the_captured_reason() {
    let gap = CheckGap {
        from: 1_000,
        to: 2_000,
        reason: GapReason::Locked,
    };
    assert_eq!(
        after_gap_words(TARGET, &gap),
        "found after AppRafter was locked"
    );
    let gap = CheckGap {
        from: 1_000,
        to: 2_000,
        reason: GapReason::TargetOff,
    };
    assert_eq!(
        after_gap_words(TARGET, &gap),
        "found after notifications were off for fixture-prod"
    );
}

// ---------------------------------------------------------------------------
// Structural pins: non-serializable words, render-time only helpers.
// ---------------------------------------------------------------------------

/// The words value is render-time output with exactly the two approved
/// fields. [`Words`] deliberately has no `Serialize` impl — nothing here may
/// put a title/body on the wire or persist it, and no serde call is
/// attempted anywhere in this file. The heads equal `redact::message_head`'s
/// own output, proving the accepted redactor is REUSED, never re-implemented,
/// and rendering leaves the source facts Eq.
#[test]
fn words_are_render_time_only_and_reuse_the_accepted_helpers() {
    let fact = degraded_fact_at(3_600_000);
    let before = fact.clone();
    let words = degraded_words(&fact);
    assert_eq!(
        words,
        Words {
            title: "shop/shop-1 reports a problem on fixture-prod".to_string(),
            body: "reason: HeldReconcile: held message".to_string(),
        }
    );
    assert_eq!(
        words.title,
        words.title.clone(),
        "Words is Clone/Eq for callers"
    );
    assert_eq!(fact, before, "the source fact remains Eq");
    let seeded = format!("held {KV_SEED}");
    let seeded_fact = applications::DegradedFact {
        message: seeded.clone(),
        ..degraded_fact_at(3_600_000)
    };
    let words = degraded_words(&seeded_fact);
    let combined = format!("HeldReconcile: {seeded}");
    assert_eq!(
        words.body,
        format!("reason: {}", redact::message_head(&combined)),
        "the body head is exactly the accepted redactor's output"
    );
}
