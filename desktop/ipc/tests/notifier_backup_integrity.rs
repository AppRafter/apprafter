// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup integrity diff leaf (WI-723, WI-716's remaining backup kind), pinned
//! from outside the app crate: one caller-owned [`BackupIntegrityTracker`] per store
//! and target maps actual core fixture readings — [`fixture_status`]'s
//! [`StatusCase::Healthy`] report (the canonical disabled backups view) with one
//! declared [`BackupsView`]/[`BackupHealth`] override — through
//! [`project_reading`][inputs::project_reading] into the real finite state machine,
//! and the one frozen fact it may emit is asserted from that run. Nothing here is a
//! running notifier or a live producer: every view, verdict, mark and stamp is
//! synthetic scripted input, and no prebuilt UI fact is ever fed in.
//!
//! Pinned rules: Core's own predicate decides — an enabled view is keyed only when
//! [`BackupHealth::Failing`] carries `check_verdict: true` and a non-empty raw
//! `since` mark; the words in `reason` are never parsed, and a `check_verdict: false`
//! is never classified as an integrity failure however accusing its reason sounds.
//! Known shapes — a disabled view (the enabled flag is authoritative, a contrived
//! verdict under it is ignored), a `Working` view, and a `check_verdict: false`
//! failing view — are each known not-check-failing and set the baseline; the first
//! keyed bad after no knowledge is the silent baseline (no initial integrity event,
//! no duplicate of the present [`InboxKind::BackupFailed`] kind), and every later
//! keyed bad with a different raw mark emits exactly one
//! [`InboxKind::IntegrityFailed`]. Unknown shapes — a missing view, an enabled
//! `None`/`NotKnown`/`NotReported` health, and an unkeyable bad without a usable
//! mark — mutate nothing: no event, no invented baseline, no cleared knowledge. The
//! last known bad mark survives known-false stretches, so the same raw mark is the
//! same occurrence even across a `Working` view, a disabled view or the whole
//! unknown matrix, and a genuinely different mark is a new occurrence; a reason
//! change alone is never identity. `found_at` passes through exactly (`0`/`u64::MAX`
//! included, never `checked_at`, never the mark string); a foreign reading is
//! refused before any state change; trackers share nothing; the source report stays
//! immutable; and a seeded reason lives only in the ephemeral owned fact — never in
//! tracker state, never an English sentence.

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/backup_integrity.rs"]
pub mod backup_integrity;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;

use backup_integrity::{
    BackupIntegrityTracker, IntegrityBatch, IntegrityFailedFact, TargetMismatch,
};
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// A distinctive raw-reason seed a scripted failing verdict carries; the tracker's
/// state may never repeat it — only the ephemeral fact may, verbatim.
const SEED: &str = "confidential-seed-723-contrived-reason-words";
/// Raw condition marks, exactly as the core would hand them over. Mark A is the
/// first keyed bad; B and C are genuinely different raw marks.
const MARK_A: &str = "2026-11-01T09:00:00Z";
const MARK_B: &str = "2026-11-02T10:30:00Z";
const MARK_C: &str = "2026-11-03T08:15:00Z";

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

/// Scripted input: a failing verdict with its raw context and Core's own check flag.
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
    tracker: &mut BackupIntegrityTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<IntegrityBatch, TargetMismatch> {
    let reading = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// The batch's integrity-failed fact, failing loudly on absence, on any kind but
/// the frozen [`InboxKind::IntegrityFailed`], and on any target but its own.
fn expect_fact(why: &str, batch: IntegrityBatch) -> IntegrityFailedFact {
    let fact = batch
        .integrity_failed
        .unwrap_or_else(|| panic!("{why}: expected an integrity-failed fact"));
    assert_eq!(fact.kind, InboxKind::IntegrityFailed, "{why}: {fact:?}");
    assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
    fact
}

/// The batch emitted no fact, with the reason named in the panic.
fn expect_silent(why: &str, batch: IntegrityBatch) {
    assert!(
        batch.integrity_failed.is_none(),
        "{why} must stay silent: {batch:?}"
    );
}

/// The first keyed bad on a fresh tracker is the silent baseline: no initial
/// integrity event is minted for it, and its repeats stay silent.
#[test]
fn the_first_keyed_bad_is_the_silent_baseline() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the first keyed bad",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    expect_silent(
        "the same keyed bad again",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
}

/// Unknown views before the first keyed bad never invent a known-false baseline:
/// the first keyed bad still lands as the silent baseline.
#[test]
fn unknown_views_before_the_first_keyed_bad_keep_it_the_silent_baseline() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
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

    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the first keyed bad after the unknowns",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    expect_silent(
        "the same keyed bad again",
        observe(&mut tracker, &report, 6_000, 6_100).expect("a classified read"),
    );
}

/// A first known `Working` view sets the baseline, so the first keyed bad after it
/// is a real occurrence: the actual frozen kind, the raw mark, the raw reason and
/// the caller's exact `found_at` — and never the backup-failed kind of WI-719.
#[test]
fn a_working_baseline_makes_the_first_keyed_bad_a_real_occurrence() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the first keyed bad after the baseline",
        observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert_eq!(fact.reason, "ChecksumMismatch", "{fact:?}");
    assert_eq!(fact.found_at, 2_500, "{fact:?}");
    assert_ne!(fact.found_at, 2_000, "never the sampling stamp: {fact:?}");
}

/// A first known disabled view (the canonical fixture shape) sets the baseline: the
/// first keyed bad after it is a real occurrence, not an initial event.
#[test]
fn a_disabled_baseline_makes_the_first_keyed_bad_a_real_occurrence() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    expect_silent(
        "the canonical disabled baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the first keyed bad after the disabled baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert_eq!(fact.reason, "ChecksumMismatch", "{fact:?}");
}

/// A first known failing view with `check_verdict: false` sets the baseline too:
/// Core's flag says the operator's message is about the backups, not the check, so
/// the first real keyed bad after it is a fresh occurrence with its own context.
#[test]
fn a_check_false_baseline_makes_the_first_keyed_bad_a_real_occurrence() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("RunnerOOMKilled", Some("2026-10-31T00:00:00Z"), false),
    );
    expect_silent(
        "the known not-check-failing baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the first keyed bad after it",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert_eq!(fact.reason, "ChecksumMismatch", "{fact:?}");
}

/// A repeated mark stays one occurrence even as the reason words and the sampling
/// stamp move around it: no duplicate event.
#[test]
fn a_repeated_mark_with_a_new_reason_or_stamp_stays_one_occurrence() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the first keyed bad",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    with_backups(
        &mut report,
        true,
        failing("ScratchDetectedOnDisk3", Some(MARK_A), true),
    );
    expect_silent(
        "the same mark under a new reason",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the same mark at a backwards sampling stamp",
        observe(&mut tracker, &report, 2_500, 9_999).expect("a classified read"),
    );
}

/// Every unknown shape — a missing view, an enabled `None` health, `NotKnown`,
/// `NotReported`, and an unkeyable bad with no usable mark — retains the saved
/// mark: the same key afterwards stays silent, and a different key still emits.
#[test]
fn every_unknown_shape_retains_the_mark_and_the_same_key_stays_silent() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the keyed bad A",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");

    // Silence alone would also pass if Unknown erased all state and the return
    // to A silently rebaselined. Pin the complete retained state after EACH shape.
    let known = format!("{tracker:?}");
    report.backups = None;
    expect_silent(
        "the missing view",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);
    with_backups(&mut report, true, None);
    expect_silent(
        "the malformed None health",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);
    with_backups(&mut report, true, not_known("OperatorQuiet"));
    expect_silent(
        "the unknown verdict",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);
    with_backups(&mut report, true, not_reported());
    expect_silent(
        "the unwritten verdict",
        observe(&mut tracker, &report, 6_000, 6_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);
    with_backups(&mut report, true, failing("ChecksumMismatch", None, true));
    expect_silent(
        "the unkeyable bad with no mark",
        observe(&mut tracker, &report, 7_000, 7_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(""), true),
    );
    expect_silent(
        "the unkeyable bad with an empty mark",
        observe(&mut tracker, &report, 8_000, 8_100).expect("a classified read"),
    );
    assert_eq!(format!("{tracker:?}"), known);

    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the same key A after the whole matrix",
        observe(&mut tracker, &report, 9_000, 9_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the different key B still emits",
        observe(&mut tracker, &report, 10_000, 10_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");
}

/// A known-false stretch keeps the last bad mark: after a keyed bad A, a `Working`
/// view and then a disabled view (with a contrived check verdict) each confirm
/// known not-check-failing, and the
/// same mark A afterwards is still the same occurrence — the raw condition never
/// minted a new one.
#[test]
fn a_known_false_stretch_keeps_the_mark_so_the_same_key_stays_silent() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the keyed bad A",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");

    with_backups(&mut report, true, working(Some("2026-11-01T12:00:00Z")));
    expect_silent(
        "the working confirm",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the same key A after working",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    with_backups(&mut report, false, failing(SEED, Some(MARK_B), true));
    expect_silent(
        "the disabled flag overrides the contrived check verdict",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert!(!format!("{tracker:?}").contains(SEED));
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the same key A after disabled",
        observe(&mut tracker, &report, 6_000, 6_100).expect("a classified read"),
    );
}

/// A genuinely different raw mark after a known-false stretch is a new observed
/// occurrence: one emitted fact, carrying the new key.
#[test]
fn a_different_mark_after_known_false_is_a_new_occurrence() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the first keyed bad A is the baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, true, working(Some("2026-11-01T12:00:00Z")));
    expect_silent(
        "the known-false stretch",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the different key B after known-false",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");
}

/// An unkeyable bad (no usable mark) never fabricates an event, before or after a
/// baseline: after a known-false baseline both markless shapes stay silent and the
/// later valid keyed bad still emits, because the known baseline was kept; on a
/// fresh tracker the markless shape also never invents the baseline, so the first
/// valid keyed bad remains the silent one.
#[test]
fn an_unkeyable_bad_never_fabricates_an_event_and_never_invents_the_baseline() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the known-false baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, true, failing("ChecksumMismatch", None, true));
    expect_silent(
        "the markless bad after the baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(""), true),
    );
    expect_silent(
        "the empty-mark bad after the baseline",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the valid keyed bad still emits, the baseline was kept",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");

    let mut fresh = BackupIntegrityTracker::new(TARGET);
    with_backups(&mut report, true, failing("ChecksumMismatch", None, true));
    expect_silent(
        "the markless bad on a fresh tracker",
        observe(&mut fresh, &report, 5_000, 5_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the first valid keyed bad stays the silent baseline",
        observe(&mut fresh, &report, 6_000, 6_100).expect("a classified read"),
    );
}

/// A `check_verdict: false` with an accusing, check-shaped reason is never
/// classified as an integrity failure: Core's flag decides, the words are never
/// parsed, and nothing about the message reaches the state.
#[test]
fn a_check_false_with_a_misleading_reason_is_never_a_keyed_bad() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing(
            "the weekly integrity check failed on node-3",
            Some(MARK_A),
            false,
        ),
    );
    expect_silent(
        "the check-false view with the misleading reason",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    let debug = format!("{tracker:?}");
    assert!(
        !debug.contains("integrity check failed") && !debug.contains(MARK_A),
        "neither the reason nor the unused mark is state: {debug}"
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the real keyed bad afterwards is not silenced by mark A",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");
}

/// A `check_verdict: true` is keyed whatever the reason says — an innocuous or
/// absurd message never talks the flag out of an integrity failure, and a reason
/// change alone never mints a second occurrence.
#[test]
fn a_check_true_verdict_is_keyed_on_the_core_bool_not_the_words() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("all good, nothing to see here", Some(MARK_A), true),
    );
    expect_silent(
        "the keyed bad with the innocuous reason is the baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("utterly different prose", Some(MARK_A), true),
    );
    expect_silent(
        "the same mark under new words is no new occurrence",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("also not the question", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the different mark emits with its own words verbatim",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");
    assert_eq!(fact.reason, "also not the question", "{fact:?}");
}

/// Fields outside the backups view, a cached-fresh or backwards sampling stamp and
/// any `found_at` the caller picks do not gate the diff: the classification reads
/// the view alone.
#[test]
fn unrelated_fields_and_backwards_stamps_do_not_gate_the_diff() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the first keyed bad A is the baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    report.apps = Section::NotChecked;
    expect_silent(
        "the same key A with the apps section gone and a backwards stamp",
        observe(&mut tracker, &report, 1_500, 5_000).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "the same key A at a third stamp",
        observe(&mut tracker, &report, 3_000, 0).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the different key B emits even at the same sampling stamp",
        observe(&mut tracker, &report, 3_000, 4_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_C), true),
    );
    let fact = expect_fact(
        "the different key C emits at a backwards sampling stamp",
        observe(&mut tracker, &report, 1_000, 4_200).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_C, "{fact:?}");
}

/// `found_at` passes through exactly — `0` and `u64::MAX` included — never the
/// sampling stamp and never derived from the raw mark string.
#[test]
fn found_at_passes_through_exactly_never_the_stamp_or_the_mark() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 500, 500).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the zero-stamped occurrence",
        observe(&mut tracker, &report, 77_777, 0).expect("a classified read"),
    );
    assert_eq!(fact.found_at, 0, "{fact:?}");
    assert_ne!(fact.found_at, 77_777, "never the sampling stamp: {fact:?}");
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");

    with_backups(&mut report, true, working(Some("2026-11-01T12:00:00Z")));
    expect_silent(
        "the known-false confirm",
        observe(&mut tracker, &report, 600, 600).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_C), true),
    );
    let fact = expect_fact(
        "the far-boundary occurrence",
        observe(&mut tracker, &report, 88_888, u64::MAX).expect("a classified read"),
    );
    assert_eq!(fact.found_at, u64::MAX, "{fact:?}");
    assert_ne!(fact.found_at, 88_888, "never the sampling stamp: {fact:?}");
    assert_eq!(fact.last_transition, MARK_C, "{fact:?}");
}

/// A reading answered for another target is refused with the structured mismatch
/// before any state changes: the tracker's full state is untouched, and its own
/// first keyed read afterwards is still the silent baseline.
#[test]
fn a_foreign_reading_is_refused_and_the_full_state_stays_untouched() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    let mut foreign = fixture_report();
    foreign.target.name = "other-target".to_string();
    let reading = project_reading(&foreign, 1_000);
    let before = format!("{tracker:?}");
    let err = tracker
        .observe(&reading, 1_100)
        .expect_err("a foreign reading is refused");
    assert_eq!(
        err,
        TargetMismatch {
            expected: TARGET.to_string(),
            actual: "other-target".to_string(),
        },
        "{err:?}"
    );
    assert_eq!(format!("{tracker:?}"), before, "the full state rolls back");
    expect_silent(
        "the tracker's own first keyed read after the refusal",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
}

/// Two trackers for one target share nothing: each owns its own baseline and its
/// own last known mark, starting from its own first accepted observation.
#[test]
fn two_trackers_on_one_target_stay_isolated() {
    let mut tracker_a = BackupIntegrityTracker::new(TARGET);
    let mut tracker_b = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();

    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "tracker a's baseline",
        observe(&mut tracker_a, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_B), true),
    );
    let fact = expect_fact(
        "tracker a's own keyed bad",
        observe(&mut tracker_a, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");

    with_backups(
        &mut report,
        true,
        failing("ChecksumMismatch", Some(MARK_A), true),
    );
    expect_silent(
        "tracker b's own first keyed bad is its own baseline",
        observe(&mut tracker_b, &report, 3_000, 3_100).expect("a classified read"),
    );
}

/// A seeded reason stays only in the ephemeral owned fact — never tracker state —
/// and neither observing nor editing that fact touches the source report.
#[test]
fn a_seeded_reason_is_an_ephemeral_fact_never_state_and_the_source_stays_immutable() {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, true, working(Some("2026-11-01T00:00:00Z")));
    expect_silent(
        "the working baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, true, failing(SEED, Some(MARK_A), true));
    let source = serde_json::to_value(&report).expect("a serializable fixture");
    let mut fact = expect_fact(
        "the real keyed bad",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_eq!(fact.reason, SEED, "the reason rides verbatim: {fact:?}");
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert!(
        !format!("{tracker:?}").contains(SEED),
        "a raw reason is never tracker state"
    );
    fact.reason.clear();
    fact.last_transition.clear();
    assert!(fact.reason.is_empty() && fact.last_transition.is_empty());
    assert_eq!(serde_json::to_value(&report).unwrap(), source);
    expect_silent(
        "the same source still stays inside mark A's occurrence",
        observe(&mut tracker, &report, 2_000, 2_200).expect("a classified read"),
    );
    assert_eq!(serde_json::to_value(&report).unwrap(), source);
}
