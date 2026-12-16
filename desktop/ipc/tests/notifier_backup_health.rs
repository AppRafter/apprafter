// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup health diff leaf (WI-719, two of WI-716's four kinds), pinned from
//! outside the app crate: one caller-owned [`BackupHealthTracker`] per store and
//! target maps actual core fixture readings — [`fixture_status`]'s
//! [`StatusCase::Healthy`] report (the canonical disabled backups view) with one
//! declared [`BackupsView`]/[`BackupHealth`] override — through
//! [`project_reading`][inputs::project_reading] into the real finite state
//! machine, and the two frozen facts it may emit are asserted from that run.
//! Nothing here is a running notifier or a live producer: every view, verdict and
//! stamp is synthetic scripted input, and no prebuilt UI fact is ever fed in.
//!
//! Pinned rules: a missing view is UNKNOWN, not disabled — no fact, no knowledge
//! change, never a warning; the first known disabled view warns nothing, and only a
//! KNOWN enabled → disabled change emits one [`InboxKind::Warn`] per occurrence; the
//! first known [`BackupHealth::Failing`] emits one [`InboxKind::BackupFailed`] marked
//! `initial` exactly when no failure knowledge existed, repeats and unknown stretches
//! (`NotKnown`/`NotReported`/a malformed `None` health) never duplicate it, and raw
//! reason/since/verdict changes alone are not a new episode; [`BackupHealth::Working`]
//! or a disabled view confirms known-not-failing, so the next failure is a fresh
//! episode on the one shared per-target occurrence counter; a would-be counter
//! overflow is a structured [`HealthError::CounterExhausted`] that leaves both
//! knowledge flags and the counter unchanged, reached through the test-only
//! occurrence seed; `found_at` passes through exactly (`0`/`u64::MAX` included,
//! never `checked_at`, never the `since` string); a foreign reading is refused
//! before any state change; trackers share nothing; and a contrived failing verdict
//! under a disabled flag is ignored — the enabled flag is authoritative, and its raw
//! words never reach the state or a fact.

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{BackupHealth, BackupsView, StatusReport};
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/backup_health.rs"]
pub mod backup_health;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;

use backup_health::{BackupFailedFact, BackupHealthTracker, HealthBatch, HealthError, WarnFact};
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// A distinctive raw-context seed a contrived malformed view would carry; neither
/// the tracker's state nor any fact may ever repeat it.
const SEED: &str = "confidential-seed-719-contrived-reason-words";

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything known and
/// clean; its backups view is the canonical disabled one, `health: None`). The
/// report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic backups view with exactly the declared enabled flag and health.
fn view(enabled: bool, health: Option<BackupHealth>) -> BackupsView {
    BackupsView {
        enabled,
        health,
        retention: None,
    }
}

/// Scripted input: a known failing verdict with its raw context.
fn failing(reason: &str, since: Option<&str>, check_verdict: bool) -> Option<BackupHealth> {
    Some(BackupHealth::Failing {
        reason: reason.to_string(),
        since: since.map(str::to_string),
        check_verdict,
    })
}

/// Scripted input: a known working verdict.
fn working(last_success: Option<&str>) -> Option<BackupHealth> {
    Some(BackupHealth::Working {
        last_success: last_success.map(str::to_string),
    })
}

/// Scripted input: a verdict of no known class.
fn not_known(reason: &str) -> Option<BackupHealth> {
    Some(BackupHealth::NotKnown {
        reason: reason.to_string(),
    })
}

/// Scripted input: no verdict written at all.
fn not_reported() -> Option<BackupHealth> {
    Some(BackupHealth::NotReported {
        predates: None,
        stale_left: false,
    })
}

/// Scripted override: set the report's backups view to exactly the given shape.
fn with_backups(report: &mut StatusReport, enabled: bool, health: Option<BackupHealth>) {
    report.backups = Some(view(enabled, health));
}

/// One actual fixture reading — its backups view whatever the caller scripted —
/// projected through the real sampling seam at `checked_at`, handed to the tracker
/// with the caller's exact `found_at`.
fn observe(
    tracker: &mut BackupHealthTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<HealthBatch, HealthError> {
    let reading = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// The batch's backup-failed fact, failing loudly on absence and on any warn
/// riding alongside it, and on any kind but the frozen `BackupFailed`.
fn expect_failed(why: &str, batch: HealthBatch) -> BackupFailedFact {
    assert!(
        batch.warn.is_none(),
        "{why}: a failed fact rides alone: {batch:?}"
    );
    let fact = batch
        .backup_failed
        .unwrap_or_else(|| panic!("{why}: expected a backup-failed fact"));
    assert_eq!(fact.kind, InboxKind::BackupFailed, "{why}: {fact:?}");
    assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
    fact
}

/// The batch's warn fact, failing loudly on absence and on any failed fact riding
/// alongside it, and on any kind but the frozen `Warn`.
fn expect_warn(why: &str, batch: HealthBatch) -> WarnFact {
    assert!(
        batch.backup_failed.is_none(),
        "{why}: a warn rides alone: {batch:?}"
    );
    let fact = batch
        .warn
        .unwrap_or_else(|| panic!("{why}: expected a warn fact"));
    assert_eq!(fact.kind, InboxKind::Warn, "{why}: {fact:?}");
    assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
    fact
}

/// The batch emitted neither fact, with the reason named in the panic.
fn expect_silent(why: &str, batch: HealthBatch) {
    assert!(
        batch.backup_failed.is_none() && batch.warn.is_none(),
        "{why} must stay silent: {batch:?}"
    );
}

/// The first known disabled view (the pure fixture's own canonical
/// `enabled: false, health: None`) emits no warning, and its repeats stay silent.
#[test]
fn a_first_disabled_view_emits_no_warning() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let report = fixture_report();
    let backups = report.backups.as_ref().expect("a fixture backups view");
    assert!(
        !backups.enabled && backups.health.is_none(),
        "fixture precondition: the canonical disabled view"
    );
    expect_silent(
        "the first known disabled view",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    expect_silent(
        "the same disabled view again",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
}

/// A KNOWN enabled → disabled change warns once per occurrence (counter 1), a
/// repeated disabled view warns nothing, and after a re-enable the next disable
/// warns again on the same counter (counter 2).
#[test]
fn a_known_enabled_to_disabled_change_warns_once_per_occurrence() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();

    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the enabled read with an unknown health",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the known true -> false change",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(warn.occurrences, 1, "{warn:?}");
    assert_eq!(warn.found_at, 2_100, "{warn:?}");
    expect_silent(
        "the same disabled view again",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the re-enabled read",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the second known true -> false change",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert_eq!(warn.occurrences, 2, "{warn:?}");
}

/// The very first known failing view emits exactly one fact, marked initial,
/// carrying the raw Core context verbatim and the caller's exact stamp; the same
/// failing view again emits nothing.
#[test]
fn the_first_known_failing_backup_emits_one_initial_fact() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-11-01T09:00:00Z"), false),
    );
    let fact = expect_failed(
        "the first known failing view",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    assert_eq!(fact.reason, "RunnerOOMKilled", "{fact:?}");
    assert_eq!(
        fact.since.as_deref(),
        Some("2026-11-01T09:00:00Z"),
        "{fact:?}"
    );
    assert!(!fact.check_verdict, "{fact:?}");
    assert_eq!(fact.found_at, 1_500, "{fact:?}");
    expect_silent(
        "the same failing view again",
        observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
    );
}

/// A working baseline confirms known-not-failing, so the first failing after it is
/// a non-initial episode.
#[test]
fn a_working_baseline_makes_the_first_failing_fact_not_initial() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-11-01T09:00:00Z"), false),
    );
    let fact = expect_failed(
        "the first failing after the baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert!(!fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");
}

/// Every unknown class — a missing view, a malformed `None` health,
/// `NotKnown`, `NotReported` — retains the known failing state, and the return to a
/// failing view (even with changed raw context) stays inside the same episode: no
/// duplicate fact.
#[test]
fn unknown_views_retain_known_failing_and_return_without_a_duplicate() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the first failing",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert!(fact.initial, "{fact:?}");

    report.backups = None;
    expect_silent(
        "the missing view",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, true, None);
    expect_silent(
        "the malformed None health",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the unknown verdict",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    with_backups(&mut report, true, not_reported());
    expect_silent(
        "the unwritten verdict",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );

    with_backups(
        &mut report,
        true,
        failing("ImagePullBackOff", Some("2026-11-02T01:00:00Z"), true),
    );
    expect_silent(
        "the known failing return with changed context",
        observe(&mut tracker, &report, 6_000, 6_100).expect("a classified read"),
    );
}

/// Unknown stretches before the first known failing never invent knowledge: the
/// first failing view still opens the initial episode.
#[test]
fn unknown_views_before_the_first_failing_keep_it_initial() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();

    report.backups = None;
    expect_silent(
        "the missing view",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, true, None);
    expect_silent(
        "the malformed None health",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the unknown verdict",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(&mut report, true, not_reported());
    expect_silent(
        "the unwritten verdict",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );

    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the first failing after unknowns",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");
}

/// A Working or disabled view confirms known-not-failing, so the next failing view
/// opens a fresh episode, and the one occurrence counter keeps advancing through
/// warnings in between. Every emitted kind along the way is one of the two frozen
/// kinds and nothing else.
#[test]
fn working_or_disabled_confirms_not_failing_and_the_next_failure_is_a_new_episode() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    let mut kinds: Vec<InboxKind> = Vec::new();

    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the first failing",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    kinds.push(fact.kind);
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");

    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working confirm",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the new episode after working",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    kinds.push(fact.kind);
    assert!(!fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 2, "{fact:?}");

    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the disable after the second episode",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    kinds.push(warn.kind);
    assert_eq!(
        warn.occurrences, 3,
        "the counter continues through warns: {warn:?}"
    );

    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the new episode after disabled",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    kinds.push(fact.kind);
    assert!(!fact.initial, "{fact:?}");
    assert_eq!(
        fact.occurrences, 4,
        "the counter continued through the warn: {fact:?}"
    );

    assert!(
        kinds
            .iter()
            .all(|kind| matches!(kind, InboxKind::BackupFailed | InboxKind::Warn)),
        "only the two frozen kinds are emitted: {kinds:?}"
    );
}

/// Raw reason/since/verdict changes alone, inside a known failing episode, are not
/// a new observed entry: no duplicate fact, however the context flips.
#[test]
fn raw_context_changes_alone_never_duplicate_the_failure() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-11-01T09:00:00Z"), false),
    );
    let fact = expect_failed(
        "the first failing",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    with_backups(
        &mut report,
        true,
        failing("ImagePullBackOff", Some("2026-11-02T01:00:00Z"), true),
    );
    expect_silent(
        "the changed context inside the episode",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-11-01T09:00:00Z"), false),
    );
    expect_silent(
        "the original context again",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
}

/// A known enabled view with an unknown health still arms the warning, and the
/// known disable emits the warn — never a false health claim on either side.
#[test]
fn an_enabled_unknown_health_then_disabled_warns_without_a_false_health_claim() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "enabled, health unknown",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the known disable",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(warn.occurrences, 1, "{warn:?}");
    assert!(
        warn.found_at == 2_100,
        "the warn carries the caller's stamp only: {warn:?}"
    );
}

/// A missing view is never a disabled view: it neither warns nor resets the
/// known-enabled baseline, so the disable after an unknown stretch still warns.
#[test]
fn a_missing_view_never_becomes_a_disabled_warning() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    report.backups = None;
    expect_silent(
        "the missing view on a fresh tracker",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    expect_silent(
        "the missing view again",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );

    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the enabled read",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    report.backups = None;
    expect_silent(
        "the missing view between the knowns",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the known disable after the unknown stretch",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert_eq!(warn.occurrences, 1, "{warn:?}");
}

/// At the counter boundary a fresh failing read is refused with the structured
/// error, twice; the retries prove nothing was committed — the pure fixture's
/// canonical disabled view is still the FIRST disabled view (silent, so no
/// overflowing warn), and a no-fact read at the boundary stays a valid state
/// update, while the counter never wraps or saturates.
#[test]
fn a_counter_overflow_rolls_the_failure_episode_back_atomically() {
    let mut tracker = BackupHealthTracker::seed_occurrences(TARGET, u64::MAX);
    let mut report = fixture_report();
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    for attempt in 1..=2 {
        let before = format!("{tracker:?}");
        let err = observe(&mut tracker, &report, 1_000, 1_000 + attempt)
            .expect_err("the overflowing failing read is refused");
        assert_eq!(
            err,
            HealthError::CounterExhausted,
            "attempt {attempt}: {err:?}"
        );
        assert_eq!(format!("{tracker:?}"), before, "all state rolls back");
    }
    let plain = fixture_report();
    expect_silent(
        "the first disabled after the refused reads",
        observe(&mut tracker, &plain, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, true, working(None));
    expect_silent(
        "the no-fact read at the boundary",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let err = observe(&mut tracker, &report, 4_000, 4_100)
        .expect_err("the counter stays exhausted, no wrap or saturation");
    assert_eq!(err, HealthError::CounterExhausted, "{err:?}");
}

/// At the counter boundary the warning path rolls back atomically too: the
/// boundary-crossing enable read is a valid silent state update, each refused warn
/// leaves the known-enabled flag armed (a retry errors instead of going silent),
/// and the counter never wraps or saturates.
#[test]
fn a_counter_overflow_rolls_the_disabled_warning_back_atomically() {
    let mut tracker = BackupHealthTracker::seed_occurrences(TARGET, u64::MAX);
    let mut report = fixture_report();
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the enabled read at the boundary",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    for attempt in 1..=2 {
        let before = format!("{tracker:?}");
        let err = observe(&mut tracker, &report, 2_000, 2_000 + attempt)
            .expect_err("the overflowing warn is refused");
        assert_eq!(
            err,
            HealthError::CounterExhausted,
            "attempt {attempt}: {err:?}"
        );
        assert_eq!(format!("{tracker:?}"), before, "all state rolls back");
    }
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the re-enabled read still commits at the boundary",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(&mut report, false, None);
    let err = observe(&mut tracker, &report, 4_000, 4_100)
        .expect_err("the counter stays exhausted, no wrap or saturation");
    assert_eq!(err, HealthError::CounterExhausted, "{err:?}");
}

/// `found_at` passes through exactly — `0` and `u64::MAX` included — never the
/// sampling stamp and never derived from the raw `since` context.
#[test]
fn found_at_passes_through_exactly_never_the_sample_or_since() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the baseline",
        observe(&mut tracker, &report, 500, 500).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-11-01T09:00:00Z"), false),
    );
    let fact = expect_failed(
        "the zero-stamped episode",
        observe(&mut tracker, &report, 77_777, 0).expect("a classified read"),
    );
    assert_eq!(fact.found_at, 0, "{fact:?}");
    assert_ne!(fact.found_at, 77_777, "never the sampling stamp: {fact:?}");
    assert_eq!(
        fact.since.as_deref(),
        Some("2026-11-01T09:00:00Z"),
        "the raw context rides verbatim, separate from the stamp: {fact:?}"
    );
    with_backups(&mut report, false, None);
    let warn = expect_warn(
        "the disable at the far boundary",
        observe(&mut tracker, &report, 88_888, u64::MAX).expect("a classified read"),
    );
    assert_eq!(warn.occurrences, 2, "{warn:?}");
    assert_eq!(warn.found_at, u64::MAX, "{warn:?}");
    assert_ne!(warn.found_at, 88_888, "never the sampling stamp: {warn:?}");
}

/// A reading answered for another target is refused with the structured mismatch,
/// before any state changes: the tracker's own first failing read afterwards is
/// still the untouched initial episode.
#[test]
fn a_foreign_reading_is_refused_before_any_state_changes() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let mut foreign = fixture_report();
    foreign.target.name = "other-target".to_string();
    let reading = project_reading(&foreign, 1_000);
    let err = tracker
        .observe(&reading, 1_100)
        .expect_err("a foreign reading is refused");
    assert_eq!(
        err,
        HealthError::TargetMismatch {
            expected: TARGET.to_string(),
            actual: "other-target".to_string(),
        },
        "{err:?}"
    );
    let fact = expect_failed(
        "the tracker's own first failing after the refusal",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");
}

/// Two trackers for one target share nothing: each owns its own knowledge and its
/// own occurrence counter, starting from its own first accepted observation.
#[test]
fn two_trackers_on_one_target_stay_isolated() {
    let mut tracker_a = BackupHealthTracker::new(TARGET);
    let mut tracker_b = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();

    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "tracker a's first failing",
        observe(&mut tracker_a, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert_eq!(fact.occurrences, 1, "{fact:?}");

    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "tracker b's own enabled read",
        observe(&mut tracker_b, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "tracker b's own first failing",
        observe(&mut tracker_b, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.occurrences, 1, "{fact:?}");
}

/// A failing verdict under a disabled flag is contrived malformed input (Core's
/// canonical disabled view carries `health: None`): it is ignored, the enabled
/// flag is authoritative, its raw words never reach the state or any fact, and the
/// next real failing view is its own non-initial episode with its own context.
#[test]
fn contrived_disabled_health_is_ignored_and_never_reaches_state_or_facts() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        false,
        failing(SEED, Some("2026-11-01T09:00:00Z"), true),
    );
    expect_silent(
        "the contrived disabled failing",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    let debug = format!("{tracker:?}");
    assert!(
        !debug.contains(SEED),
        "a raw context is never tracker state: {debug}"
    );

    with_backups(&mut report, true, failing("RunnerOOMKilled", None, false));
    let fact = expect_failed(
        "the real failing after the contrived view",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert!(
        !fact.initial,
        "the known-disabled view established not-failing: {fact:?}"
    );
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    assert_eq!(fact.reason, "RunnerOOMKilled", "{fact:?}");
    assert!(
        !format!("{fact:?}").contains(SEED),
        "no seed in facts: {fact:?}"
    );
}

/// A real failing observation keeps raw context only in its owned draft, never
/// in state. Neither observing nor editing that draft changes the source report.
#[test]
fn actual_failing_context_is_not_state_and_the_source_report_is_unchanged() {
    let mut tracker = BackupHealthTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, failing(SEED, Some(SEED), true));
    let source = serde_json::to_value(&report).expect("a serializable fixture");
    let mut fact = expect_failed(
        "the real failing observation",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert_eq!(fact.reason, SEED);
    assert_eq!(fact.since.as_deref(), Some(SEED));
    assert!(fact.check_verdict);
    assert!(!format!("{tracker:?}").contains(SEED));
    fact.reason.clear();
    fact.since = None;
    assert!(fact.reason.is_empty() && fact.since.is_none());
    assert_eq!(serde_json::to_value(&report).unwrap(), source);
    expect_silent(
        "the same source still remains in its original failing episode",
        observe(&mut tracker, &report, 1_000, 1_200).expect("a classified read"),
    );
    assert_eq!(serde_json::to_value(&report).unwrap(), source);
}
