// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's backup completion diff, pinned from outside the crate
//! (WI-721): one caller-owned, per-store-and-target [`BackupCompletionTracker`]
//! turns each provided [`Reading`] into the backup-completed facts that
//! reading newly introduces, keyed by the core's own runner last-success stamp
//! compared as a full RFC 3339 instant through the app-owned time bridge.
//!
//! Every input here is declared scripted test data: a pure core fixture
//! `StatusReport` (Healthy baseline, plus one real pipeline BackupsFailing and
//! one real pipeline Unreachable read) whose `backups` section is either kept
//! exactly as the core fixture produced it or overwritten with declared
//! synthetic [`BackupsView`]/[`BackupHealth`] values. Every emitted fact comes
//! out of the actual Rust tracker — nothing is prebuilt, and no reader, clock,
//! store, OS notification or persistence is involved anywhere.
//!
//! These tests pin THIS leaf only: completion on strict valid success-instant
//! advancement, unknown retention, first-valid baseline and verbatim raw
//! marks. The failure/integrity/disabled-warning kinds, the owned restart
//! file, the inbox and the OS notification layer remain other leaves, and none
//! of them is claimed here.

use apprafter_core::fixtures::report::{
    fixed_now, status as fixture_status, StatusCase, FIXED_EPOCH_MS,
};
use apprafter_core::status::{BackupHealth, BackupsView, StatusReport};
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use backup_completion::{BackupCompletionTracker, CompletionBatch};
use inputs::{project_reading, Reading};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// A second target name, for the mismatch test only.
const OTHER: &str = "other-prod";
/// The first raw last-success stamp: the per-channel first valid baseline.
const STAMP_1: &str = "2026-10-16T10:00:00Z";
/// A strictly later instant.
const STAMP_2: &str = "2026-10-16T11:00:00Z";
/// A still later instant, kept above every earlier one.
const STAMP_3: &str = "2026-10-16T12:00:00Z";
/// A far future instant, for mismatch and contrived-disabled probes.
const STAMP_9: &str = "2026-10-16T19:00:00Z";
/// The same instant as [`STAMP_1`] spelled with a non-UTC offset.
const OFFSET_EQUAL: &str = "2026-10-16T12:00:00+02:00";
/// Lexically after [`STAMP_1`] but naming an earlier instant (09:00:00Z).
const OFFSET_OLDER: &str = "2026-10-16T11:00:00+02:00";
/// One nanosecond (chrono's full 9-digit fraction) after [`STAMP_1`].
const FRACTION: &str = "2026-10-16T10:00:00.000000001Z";
/// A stamp that will not parse: unknown for the success cursor, never an age.
const INVALID: &str = "not-a-stamp";

/// A declared [`BackupsView`] with exactly the given gate and verdict.
fn view(enabled: bool, health: Option<BackupHealth>) -> BackupsView {
    BackupsView {
        enabled,
        health,
        retention: None,
    }
}

/// An enabled backup whose verdict is [`BackupHealth::Working`] with the given
/// raw stamp (`None` included — an unknown for the success cursor).
fn working(stamp: Option<&str>) -> BackupsView {
    view(
        true,
        Some(BackupHealth::Working {
            last_success: stamp.map(str::to_string),
        }),
    )
}

/// The pure core fixture Healthy read, with the declared `backups` section (or
/// `None`) and, when named, a declared target header overwrite.
fn report_with(backups: Option<BackupsView>, target: Option<&str>) -> StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.backups = backups;
    if let Some(target) = target {
        report.target.name = target.to_string();
    }
    report
}

/// The tracker's one diff step over a declared report: the reading is the
/// actual projection, `checked_at` exactly the caller's value.
fn observe(
    tracker: &mut BackupCompletionTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<CompletionBatch, backup_completion::TargetMismatch> {
    let reading: Reading<'_> = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// The batch's single fact, or a failure naming how many arrived.
fn single(batch: &CompletionBatch) -> &backup_completion::CompletionFact {
    assert_eq!(batch.completions.len(), 1, "exactly one completion fact");
    &batch.completions[0]
}

/// The first valid success observation is the explicit per-channel baseline:
/// it stores the cursor and emits nothing, however many unknown readings came
/// before it.
#[test]
fn first_valid_success_is_the_baseline_and_emits_nothing() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let empty = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        0,
        7,
    )
    .expect("the fixture target");
    assert!(empty.completions.is_empty(), "a baseline emits no fact");
    assert_eq!(empty.target, TARGET);
}

/// Every unknown for the success cursor — no section, disabled (even with a
/// contrived Working stamp), health `None`, `Failing`, `NotKnown`,
/// `NotReported`, a `Working` stamp that is `None`, empty or unparseable, and
/// the real fixture's own disabled section — emits nothing and stores no
/// cursor: the next valid stamp is still a baseline, not an advance.
#[test]
fn unknown_readings_store_nothing_and_the_next_valid_stamp_stays_baseline() {
    let real_healthy = fixture_status(StatusCase::Healthy, fixed_now())
        .expect("a pure core fixture read")
        .backups;
    let unknowns: Vec<Option<BackupsView>> = vec![
        None,
        real_healthy,
        Some(view(
            false,
            Some(BackupHealth::Working {
                last_success: Some(STAMP_9.to_string()),
            }),
        )),
        Some(view(true, None)),
        Some(working(None)),
        Some(working(Some(""))),
        Some(working(Some(INVALID))),
        Some(view(
            true,
            Some(BackupHealth::Failing {
                reason: "RunnerOOMKilled".to_string(),
                since: Some(STAMP_1.to_string()),
                check_verdict: false,
            }),
        )),
        Some(view(
            true,
            Some(BackupHealth::NotKnown {
                reason: "weird".to_string(),
            }),
        )),
        Some(view(
            true,
            Some(BackupHealth::NotReported {
                predates: None,
                stale_left: false,
            }),
        )),
    ];
    for backups in unknowns {
        let mut tracker = BackupCompletionTracker::new(TARGET);
        let report = report_with(backups.clone(), None);
        let batch = observe(&mut tracker, &report, FIXED_EPOCH_MS, 7).expect("the fixture target");
        assert!(
            batch.completions.is_empty(),
            "unknown emits nothing: {backups:?}"
        );
        // The next valid stamp is a first baseline, not an advance off a
        // cursor some unknown reading wrongly planted.
        let report = report_with(Some(working(Some(STAMP_1))), None);
        let batch = observe(&mut tracker, &report, FIXED_EPOCH_MS, 8).expect("the fixture target");
        assert!(batch.completions.is_empty(), "still baseline: {backups:?}");
    }
}

/// A strictly newer instant emits exactly one actual fact: the real frozen
/// [`InboxKind::Backup`], the target, the raw stamp verbatim (never
/// normalized) and the caller's exact `found_at`.
#[test]
fn strictly_newer_emits_one_actual_backup_fact() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        42,
    )
    .expect("the fixture target");
    let fact = single(&batch);
    assert_eq!(fact.target, TARGET);
    assert_eq!(fact.last_success, STAMP_2, "the raw mark, verbatim");
    assert_eq!(fact.found_at, 42, "the caller's exact found_at");
    assert_eq!(fact.kind, InboxKind::Backup);
    assert_eq!(batch.target, TARGET);
}

/// The same instant again — raw-identical or offset-respelled — never
/// duplicates, and the cursor keeps its own raw spelling: the next advance
/// emits the NEW stamp's raw text, never a rewritten cursor.
#[test]
fn equal_instant_never_duplicates_and_the_cursor_stays_raw() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(OFFSET_EQUAL))), None),
        5,
        1,
    )
    .expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "the same instant is no advance"
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        2,
    )
    .expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "no duplicate on the raw spelling either"
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(FRACTION))), None),
        5,
        3,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        FRACTION,
        "the new stamp raw, never the cursor's spelling"
    );
}

/// A one-nanosecond (9-digit) fraction inside the same second is a strictly
/// newer instant: chrono's full precision, no whole-second quantization.
#[test]
fn nine_digit_fraction_inside_one_second_advances() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(FRACTION))), None),
        5,
        6,
    )
    .expect("the fixture target");
    assert_eq!(single(&batch).last_success, FRACTION);
}

/// A stamp that sorts after the cursor as text but names an earlier instant
/// emits nothing and regresses nothing: comparison is by instant, never
/// lexical.
#[test]
fn lexically_newer_but_instant_older_emits_nothing() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(OFFSET_OLDER))), None),
        5,
        1,
    )
    .expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "09:00:00Z is older than 10:00:00Z"
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        2,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_2,
        "the cursor never regressed"
    );
}

/// An older stamp neither emits nor rewrites the cursor: a later stamp still
/// below the highest stays silent, and only a real advance past the highest
/// emits.
#[test]
fn older_never_regresses_and_intermediates_stay_silent() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_3))), None),
        5,
        0,
    )
    .expect("the fixture target");
    for stamp in [STAMP_1, STAMP_2] {
        let batch = observe(
            &mut tracker,
            &report_with(Some(working(Some(stamp))), None),
            5,
            1,
        )
        .expect("the fixture target");
        assert!(batch.completions.is_empty(), "{stamp} is not an advance");
    }
    let later = "2026-10-16T13:00:00Z";
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(later))), None),
        5,
        2,
    )
    .expect("the fixture target");
    assert_eq!(single(&batch).last_success, later, "the highest was kept");
}

/// After a real advance, every unknown reading retains the highest cursor —
/// never a baseline reset — so the next real advance emits exactly once.
#[test]
fn unknown_after_baseline_retains_the_highest() {
    for backups in [
        None,
        Some(view(false, None)),
        Some(view(false, working(Some(STAMP_9)).health)),
        Some(view(true, None)),
        Some(working(None)),
        Some(working(Some(""))),
        Some(working(Some(INVALID))),
        Some(view(
            true,
            Some(BackupHealth::Failing {
                reason: "RunnerOOMKilled".into(),
                since: Some(STAMP_9.into()),
                check_verdict: true,
            }),
        )),
        Some(view(
            true,
            Some(BackupHealth::NotKnown {
                reason: "unknown".into(),
            }),
        )),
        Some(view(
            true,
            Some(BackupHealth::NotReported {
                predates: None,
                stale_left: false,
            }),
        )),
    ] {
        let mut tracker = BackupCompletionTracker::new(TARGET);
        observe(
            &mut tracker,
            &report_with(Some(working(Some(STAMP_1))), None),
            5,
            0,
        )
        .expect("the fixture target");
        observe(
            &mut tracker,
            &report_with(Some(working(Some(STAMP_2))), None),
            5,
            1,
        )
        .expect("the fixture target");
        let report = report_with(backups.clone(), None);
        let batch = observe(&mut tracker, &report, 5, 2).expect("the fixture target");
        assert!(
            batch.completions.is_empty(),
            "unknown emits nothing: {backups:?}"
        );
        for stamp in [STAMP_1, STAMP_2] {
            let report = report_with(Some(working(Some(stamp))), None);
            let batch = observe(&mut tracker, &report, 5, 3).expect("the fixture target");
            assert!(
                batch.completions.is_empty(),
                "cursor retained after {backups:?}"
            );
        }
        let batch = observe(
            &mut tracker,
            &report_with(Some(working(Some(STAMP_3))), None),
            5,
            4,
        )
        .expect("the fixture target");
        assert_eq!(
            single(&batch).last_success,
            STAMP_3,
            "retained after {backups:?}"
        );
    }
}

/// The real core fixture pipeline's failing read (`StatusCase::BackupsFailing`,
/// no live API) carries no last-success fact: it emits nothing and invents no
/// cursor, so the first valid stamp afterwards is still a baseline.
#[test]
fn real_failing_fixture_read_never_completes_or_invents() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let failing =
        fixture_status(StatusCase::BackupsFailing, fixed_now()).expect("a pure core fixture read");
    assert!(matches!(
        failing.backups.as_ref().and_then(|b| b.health.as_ref()),
        Some(BackupHealth::Failing { .. })
    ));
    let batch = observe(&mut tracker, &failing, FIXED_EPOCH_MS, 7).expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "failing carries no completion"
    );
    let report = report_with(Some(working(Some(STAMP_1))), None);
    let batch = observe(&mut tracker, &report, FIXED_EPOCH_MS, 8).expect("the fixture target");
    assert!(batch.completions.is_empty(), "still a first baseline");
}

/// The real fixture pipeline's unreachable read has no backups section at all
/// and the missing section is simply unknown and emits nothing. Positive
/// backup data under non-Reached is tested separately below.
#[test]
fn real_unreachable_fixture_read_has_an_unknown_backup_section() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let unreachable =
        fixture_status(StatusCase::Unreachable, fixed_now()).expect("a pure core fixture read");
    assert!(unreachable.backups.is_none());
    assert_ne!(unreachable.target.name, OTHER);
    let batch = observe(&mut tracker, &unreachable, 0, 7).expect("the fixture target");
    assert!(batch.completions.is_empty());
}

/// Declared backup overrides on a real Unreachable fixture prove that reach is
/// not a second gate: the provided Core backup facts still advance the cursor.
#[test]
fn provided_backup_facts_still_diff_when_reach_is_not_reached() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut report =
        fixture_status(StatusCase::Unreachable, fixed_now()).expect("a pure core fixture read");
    report.backups = Some(working(Some(STAMP_1)));
    assert!(observe(&mut tracker, &report, 5, 0)
        .unwrap()
        .completions
        .is_empty());
    report.backups = Some(working(Some(STAMP_2)));
    let batch = observe(&mut tracker, &report, 5, 1).expect("the fixture target");
    assert_eq!(single(&batch).last_success, STAMP_2);
}

/// `checked_at` is never a gate in either direction: a backward clock and a
/// repeated (cached-fresh) sample time still diff the provided stamp.
#[test]
fn checked_at_is_irrelevant_in_both_directions() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5_000,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        0,
        1,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_2,
        "a backward clock gates nothing"
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_3))), None),
        0,
        2,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_3,
        "a repeated sample time still diffs"
    );
}

/// `found_at` is carried exactly as the caller supplied it: `0` and `u64::MAX`
/// are legitimate event times, never replaced by a stamp parse or a clock.
#[test]
fn found_at_zero_and_max_are_carried_exactly() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        0,
    )
    .expect("the fixture target");
    assert_eq!(single(&batch).found_at, 0);
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_3))), None),
        5,
        u64::MAX,
    )
    .expect("the fixture target");
    assert_eq!(single(&batch).found_at, u64::MAX);
}

/// A reading for another target is refused whole — `Err`, no event — and
/// leaves the ENTIRE state untouched: the refused stamp neither entered the
/// cursor nor cleared it, which the continuation proves.
#[test]
fn target_mismatch_leaves_the_entire_state_unchanged() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        1,
    )
    .expect("the fixture target");
    let stranger = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_9))), Some(OTHER)),
        5,
        2,
    );
    assert_eq!(
        stranger.err(),
        Some(backup_completion::TargetMismatch {
            expected: TARGET.to_string(),
            actual: OTHER.to_string(),
        })
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_3))), None),
        5,
        3,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_3,
        "the cursor is still STAMP_2: the mismatch changed nothing"
    );
    assert_ne!(
        single(&batch).last_success,
        STAMP_9,
        "the refused stamp never landed"
    );
}

/// Two trackers over the same target share nothing: each owns its baseline,
/// its advances and its duplicates.
#[test]
fn trackers_are_isolated_per_instance() {
    let mut first = BackupCompletionTracker::new(TARGET);
    let mut second = BackupCompletionTracker::new(TARGET);
    observe(
        &mut first,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    observe(
        &mut first,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        1,
    )
    .expect("the fixture target");
    let batch = observe(
        &mut second,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        2,
    )
    .expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "the second tracker has its own baseline"
    );
    let batch = observe(
        &mut second,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        3,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_2,
        "the second tracker advances alone"
    );
    let batch = observe(
        &mut first,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        4,
    )
    .expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "the first tracker does not re-emit"
    );
}

/// Disabled never completes, even with a contrived `Some` Working stamp: the
/// gate is read first, nothing is stored, and the later enabled stamp below
/// the contrived one is still a first baseline.
#[test]
fn disabled_never_completes_even_with_a_contrived_working_stamp() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let contrived = view(
        false,
        Some(BackupHealth::Working {
            last_success: Some(STAMP_2.to_string()),
        }),
    );
    for found_at in [0, 1] {
        let report = report_with(Some(contrived.clone()), None);
        let batch = observe(&mut tracker, &report, 5, found_at).expect("the fixture target");
        assert!(batch.completions.is_empty(), "disabled never completes");
    }
    let report = report_with(Some(working(Some(STAMP_1))), None);
    let batch = observe(&mut tracker, &report, 5, 2).expect("the fixture target");
    assert!(
        batch.completions.is_empty(),
        "STAMP_1 is a first baseline, not a regression"
    );
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        3,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_2,
        "the contrived stamp never entered the cursor: against the real baseline STAMP_1 \
         this very advance emits — against a planted STAMP_2 it would be a silent equal"
    );
}

/// Empty and unparseable stamps on an enabled Working verdict are unknown:
/// silent, cursor kept, and the reading itself is never consumed as health.
#[test]
fn empty_and_invalid_stamps_are_unknown() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_1))), None),
        5,
        0,
    )
    .expect("the fixture target");
    for stamp in ["", INVALID] {
        let report = report_with(Some(working(Some(stamp))), None);
        let batch = observe(&mut tracker, &report, 5, 1).expect("the fixture target");
        assert!(batch.completions.is_empty(), "{stamp:?} is unknown");
    }
    let batch = observe(
        &mut tracker,
        &report_with(Some(working(Some(STAMP_2))), None),
        5,
        2,
    )
    .expect("the fixture target");
    assert_eq!(
        single(&batch).last_success,
        STAMP_2,
        "the cursor survived both"
    );
}

/// The provided reading is borrowed input: observing leaves the report's own
/// backups facts byte-for-byte what the core produced.
#[test]
fn the_source_report_is_never_mutated() {
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let report = report_with(Some(working(Some(STAMP_1))), None);
    let before = format!("{:?}", report.backups);
    observe(&mut tracker, &report, 5, 0).expect("the fixture target");
    assert_eq!(
        format!("{:?}", report.backups),
        before,
        "the source stays immutable"
    );
    assert_eq!(
        report.target.name, TARGET,
        "even the header the tracker echoed stays as the core wrote it"
    );
}
