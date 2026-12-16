// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup completion checkpoint leaf (WI-760), pinned from outside the app
//! crate like [`notifier_backup_completion`]: the tracker's private child codec —
//! auto-loaded through the same `#[path]` harness — exports and restores exactly
//! the target and the raw highest success instant as a strict V1 three-key
//! capsule, and this file drives the real tracker through actual owned fixture
//! files under the git-ignored `desktop/target`.
//!
//! Pinned rules: exactly the three required keys `version`, `target` and
//! `highest` — `null` is a value for the nullable highest (never baselined),
//! never a stand-in for a missing key — and unknown fields, duplicate fields,
//! positional root arrays, wrong types and an empty or undateable highest fail
//! closed with a coded error that leaves the whole tracker state and the
//! canonical bytes untouched. A restore is bootstrap-only: a fresh tracker —
//! all-unknown read history included — adopts the restored keys, while a
//! tracker holding a highest accepts only its identically decoded RAW string
//! back: even the same instant with a different offset spelling is refused,
//! because the raw mark is the identity and the source observe rule never
//! re-spells it either. Restart scenarios write an owned file (owner-only from
//! its first byte, atomically replaced) and reopen into a brand-new tracker,
//! whose full immediate state is inspected before any observation; schema-only
//! samples need no file. Nothing clones a tracker to fake a restart, every
//! seeded diagnostic and UI-error payload stays out of the saved bytes, and no
//! clock, count or fact key ever rides.

use std::path::{Path, PathBuf};

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;
use serde_json::Value;

#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use backup_completion::{
    BackupCompletionCheckpointError, BackupCompletionTracker, CompletionBatch, CompletionFact,
};
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker, a reading and a capsule agree without invention.
const TARGET: &str = "fixture-prod";
/// A second target for the isolation proofs.
const OTHER: &str = "fixture-dr";
/// The first raw last-success stamp: the per-channel first valid baseline.
const STAMP_1: &str = "2026-10-16T10:00:00Z";
/// One nanosecond (chrono's full 9-digit fraction) after [`STAMP_1`] — a
/// strictly newer instant WITHIN the same second.
const STAMP_2: &str = "2026-10-16T10:00:00.000000001Z";
/// A later fraction of that same second, still strictly newer than [`STAMP_2`].
const STAMP_3: &str = "2026-10-16T10:00:00.500000000Z";
/// The same instant as [`STAMP_1`] spelled with a non-UTC offset.
const OFFSET_EQUAL: &str = "2026-10-16T12:00:00+02:00";
/// The same instant as [`STAMP_2`] spelled with a non-UTC offset.
const OFFSET_EQUAL_2: &str = "2026-10-16T12:00:00.000000001+02:00";
/// Lexically after [`STAMP_1`] but naming an earlier instant (09:00:00Z).
const OFFSET_OLDER: &str = "2026-10-16T11:00:00+02:00";
/// A stamp that will not parse: undateable, never a valid highest.
const UNDATEABLE: &str = "not-a-stamp";
/// Synthetic token-shaped sentinel, not a credential.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTc2MC1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
/// Synthetic kubeconfig-shaped sentinel with real line breaks, not a
/// credential.
const KUBECONFIG_SEED: &str =
    "apiVersion: v1\nkind: Config\nusers:\n- name: wi760-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";
/// [`KUBECONFIG_SEED`] with its line breaks JSON-encoded — the exact bytes a
/// valid JSON string must carry so the poison inputs stay valid JSON by
/// positive precondition.
const KUBECONFIG_ENCODED: &str = "apiVersion: v1\\nkind: Config\\nusers:\\n- name: wi760-synthetic\\n  user:\\n    token: NOT_A_REAL_TOKEN\\n";

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything known
/// and clean; its backups view is the canonical disabled one). Synthetic
/// fixture data, declared as such.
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

/// Scripted input: a known working verdict with the given raw stamp.
fn working(stamp: Option<&str>) -> BackupsView {
    view(
        true,
        Some(BackupHealth::Working {
            last_success: stamp.map(str::to_string),
        }),
    )
}

/// Scripted input: a known failing verdict with its raw context.
fn failing(reason: &str, since: Option<&str>, check_verdict: bool) -> Option<BackupHealth> {
    Some(BackupHealth::Failing {
        reason: reason.to_string(),
        since: since.map(str::to_string),
        check_verdict,
    })
}

/// Scripted input: a verdict of no known class, with the given raw reason.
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

/// Scripted override: set the report's backups view to exactly this shape.
fn with_backups(report: &mut StatusReport, backups: BackupsView) {
    report.backups = Some(backups);
}

/// One actual fixture reading — its backups view whatever the caller
/// scripted — projected through the real reading projection, handed to the
/// tracker with the caller's exact `found_at`. Every observation proves its
/// source report is Eq before and after.
fn observe(
    tracker: &mut BackupCompletionTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<CompletionBatch, backup_completion::TargetMismatch> {
    let source = report.clone();
    let reading = project_reading(report, checked_at);
    let outcome = tracker.observe(&reading, found_at);
    assert_eq!(
        report, &source,
        "every observation leaves its source report intact"
    );
    outcome
}

/// The batch's single completion fact, failing loudly on absence and on any
/// extra fact riding alongside it.
fn expect_backup(why: &str, batch: CompletionBatch) -> CompletionFact {
    assert_eq!(
        batch.completions.len(),
        1,
        "{why}: exactly one completion fact: {batch:?}"
    );
    let fact = batch.completions.into_iter().next().expect("the one fact");
    assert_eq!(fact.kind, InboxKind::Backup, "{why}: {fact:?}");
    fact
}

/// The batch emitted no completion at all.
fn expect_silent(why: &str, batch: CompletionBatch) {
    assert!(
        batch.completions.is_empty(),
        "{why} must stay silent: {batch:?}"
    );
}

/// An owned scratch directory under the git-ignored `desktop/target` (built
/// from the compile-time manifest path; `/tmp` may not exist inside Nix).
fn owned_dir() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(1)
        .expect("desktop/ above the ipc crate")
        .join("target");
    tempfile::Builder::new()
        .prefix("wi760-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The capsule file's path inside `dir`.
fn capsule_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("backup-completion-keys.json")
}

/// The first write of the capsule file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed.
fn write_first(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of the capsule file: `cli_core::fsutil::atomic_replace` with
/// the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi760-checkpoint", Some(0o600))
        .expect("the atomic rewrite");
}

/// The capsule file's bytes, read back for a reopen.
fn file_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("the capsule file re-read")
}

#[cfg(unix)]
fn assert_owner_only(path: &Path, why: &str) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .unwrap_or_else(|e| panic!("{why}: {e}"))
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "{why}");
}

#[cfg(not(unix))]
fn assert_owner_only(_path: &Path, _why: &str) {}

/// A brand-new tracker for `target` restored from exactly `bytes`: the
/// bootstrap path.
fn restored_from(target: &str, bytes: &[u8]) -> BackupCompletionTracker {
    let mut tracker = BackupCompletionTracker::new(target);
    tracker
        .restore_checkpoint(bytes)
        .expect("the capsule restores into a fresh tracker");
    tracker
}

/// The capsule file reopened into a brand-new tracker — the restart path.
fn reopened(path: &Path) -> BackupCompletionTracker {
    restored_from(TARGET, &file_bytes(path))
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &BackupCompletionTracker) -> String {
    format!("{tracker:?}")
}

/// The tracker's canonical capsule text, failing loudly on any export error.
fn canonical_text(tracker: &BackupCompletionTracker) -> String {
    String::from_utf8(tracker.checkpoint().expect("a valid export")).expect("utf-8 capsule")
}

/// The exact declared capsule keys for a state, spelled out raw — used both as
/// trusted fixture bytes and as the expected canonical form of the states the
/// real observations reach.
fn declared_keys(target: &str, highest: Option<&str>) -> String {
    match highest {
        Some(stamp) => format!(r#"{{"version":1,"target":"{target}","highest":"{stamp}"}}"#),
        None => format!(r#"{{"version":1,"target":"{target}","highest":null}}"#),
    }
}

/// Asserts a tracker for `target` holds exactly the named raw highest (or
/// none), through both its full Debug text and its canonical capsule bytes.
fn assert_state_for(
    why: &str,
    tracker: &BackupCompletionTracker,
    target: &str,
    highest: Option<&str>,
) {
    let highest_text = match highest {
        Some(stamp) => format!("Some({stamp:?})"),
        None => "None".to_string(),
    };
    assert_eq!(
        debug_of(tracker),
        format!("BackupCompletionTracker {{ target: {target:?}, highest: {highest_text} }}"),
        "{why}: the complete immediate state"
    );
    assert_eq!(
        canonical_text(tracker),
        declared_keys(target, highest),
        "{why}: the canonical keys"
    );
}

/// Asserts a tracker for the fixture's own target holds exactly the named raw
/// highest (or none).
fn assert_state(why: &str, tracker: &BackupCompletionTracker, highest: Option<&str>) {
    assert_state_for(why, tracker, TARGET, highest);
}

/// The whole-payload seeded UI error: every field and the map key carry the
/// synthetic sentinels. Its words ride only scripted input and the ephemeral
/// draft — never tracker state, never capsule bytes.
fn seeded_ui_error() -> UiError {
    UiError {
        code: Some(format!("{TOKEN_SEED}code")),
        message: format!("{TOKEN_SEED}\n{KUBECONFIG_SEED}unreachable words"),
        help: Some(format!("{KUBECONFIG_SEED}help")),
        causes: vec![format!("{TOKEN_SEED}cause")],
        fields: [(
            format!("{TOKEN_SEED}fieldkey"),
            Value::String(format!("{KUBECONFIG_SEED}fieldvalue")),
        )]
        .into_iter()
        .collect(),
    }
}

/// Whether any string anywhere inside the JSON value carries the needle.
fn contains_string(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.contains(needle),
        Value::Array(items) => items.iter().any(|item| contains_string(item, needle)),
        Value::Object(map) => map.values().any(|item| contains_string(item, needle)),
        _ => false,
    }
}

/// A NULL capsule file reopens into a brand-new tracker whose complete
/// immediate state — Debug and canonical keys — is inspected BEFORE any
/// observation; a battery of unknown readings retains that fresh state; the
/// first valid stamp is the silent baseline; and the baseline crosses the
/// file into another brand-new tracker.
#[test]
fn a_null_capsule_file_reopens_fresh_and_the_first_valid_stamp_is_a_silent_baseline() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    write_first(&path, declared_keys(TARGET, None).as_bytes());
    assert_owner_only(&path, "the first owned write");
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened fresh keys, before any observe",
        &tracker,
        None,
    );

    let mut report = fixture_report();
    let unknown_views: [(&str, Option<BackupsView>); 10] = [
        ("the missing whole view", None),
        ("an enabled view with no verdict", Some(view(true, None))),
        ("a disabled view with no verdict", Some(view(false, None))),
        (
            "a disabled view with a contrived working stamp",
            Some(view(
                false,
                Some(BackupHealth::Working {
                    last_success: Some(STAMP_3.to_string()),
                }),
            )),
        ),
        (
            "a failing verdict",
            Some(view(true, failing("RunnerOOMKilled", None, false))),
        ),
        (
            "a NotKnown verdict",
            Some(view(true, not_known("OperatorQuiet"))),
        ),
        ("a NotReported verdict", Some(view(true, not_reported()))),
        ("a working verdict without a stamp", Some(working(None))),
        (
            "a working verdict with an empty stamp",
            Some(working(Some(""))),
        ),
        (
            "a working verdict with an undateable stamp",
            Some(working(Some(UNDATEABLE))),
        ),
    ];
    for (why, backups) in unknown_views {
        report.backups = backups;
        expect_silent(
            &format!("{why} over the fresh tracker"),
            observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
        );
        assert_state(&format!("{why} retained the fresh state"), &tracker, None);
    }

    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the first valid success is the silent baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_state("the baselined keys", &tracker, Some(STAMP_1));

    rewrite(&path, &tracker.checkpoint().expect("the baseline export"));
    assert_owner_only(&path, "the atomic rewrite keeps the file owner-only");
    assert_state(
        "the baseline across the file",
        &reopened(&path),
        Some(STAMP_1),
    );
}

/// The full restart flow over one owned file: a baselined and reopened
/// tracker stays silent through unknown, same, equal-offset and older stamps
/// while never rewriting its raw highest; a strictly newer fraction within
/// the same second emits one actual backup fact (found_at `0`); the advance
/// crosses the file without replay; and a further newer suffix emits again
/// (found_at `MAX`).
#[test]
fn the_file_flow_rewrites_nothing_until_a_strict_fraction_advance_and_never_replays() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut report = fixture_report();

    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    write_first(&path, &tracker.checkpoint().expect("the baseline export"));
    let mut tracker = reopened(&path);
    assert_state("the reopened baseline", &tracker, Some(STAMP_1));

    report.backups = None;
    expect_silent(
        "the missing view after the reopen",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the same stamp after the reopen",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert_state("the same stamp rewrote nothing", &tracker, Some(STAMP_1));
    with_backups(&mut report, working(Some(OFFSET_EQUAL)));
    expect_silent(
        "the equal instant in another offset spelling",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    assert_state(
        "the equal offset never re-spelled the cursor",
        &tracker,
        Some(STAMP_1),
    );
    with_backups(&mut report, working(Some(OFFSET_OLDER)));
    expect_silent(
        "the lexically newer but older instant",
        observe(&mut tracker, &report, 5_000, 5_100).expect("a classified read"),
    );
    assert_state("the older instant rewrote nothing", &tracker, Some(STAMP_1));

    with_backups(&mut report, working(Some(STAMP_2)));
    let fact = expect_backup(
        "the strictly newer fraction within the same second",
        observe(&mut tracker, &report, 6_000, 0).expect("a classified read"),
    );
    assert_eq!(
        fact.last_success, STAMP_2,
        "{fact:?}: the raw mark verbatim"
    );
    assert_eq!(fact.found_at, 0, "{fact:?}");
    assert_state("the new raw highest", &tracker, Some(STAMP_2));

    rewrite(&path, &tracker.checkpoint().expect("the advanced export"));
    let mut tracker = reopened(&path);
    assert_state("the advanced keys across the file", &tracker, Some(STAMP_2));

    with_backups(&mut report, working(Some(STAMP_2)));
    expect_silent(
        "no replay of the same stamp after the reopen",
        observe(&mut tracker, &report, 7_000, 7_100).expect("a classified read"),
    );
    with_backups(&mut report, working(Some(OFFSET_EQUAL_2)));
    expect_silent(
        "no replay of the equal-offset spelling after the reopen",
        observe(&mut tracker, &report, 8_000, 8_100).expect("a classified read"),
    );
    assert_state(
        "the reopened cursor stays raw and unrewritten",
        &tracker,
        Some(STAMP_2),
    );

    with_backups(&mut report, working(Some(STAMP_3)));
    let fact = expect_backup(
        "another newer suffix after the reopen",
        observe(&mut tracker, &report, 9_000, u64::MAX).expect("a classified read"),
    );
    assert_eq!(fact.last_success, STAMP_3, "{fact:?}");
    assert_eq!(fact.found_at, u64::MAX, "{fact:?}");
    rewrite(
        &path,
        &tracker.checkpoint().expect("the second advance export"),
    );
    assert_state(
        "the second advance across the file",
        &reopened(&path),
        Some(STAMP_3),
    );
}

/// Unknown shapes must preserve an already-restored cursor, not merely an
/// unbaselined None. Each saved file is reopened before the next shape.
#[test]
fn every_unknown_shape_preserves_the_reopened_known_highest() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut source = BackupCompletionTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, working(Some(STAMP_2)));
    expect_silent(
        "live baseline",
        observe(&mut source, &report, 0, 0).unwrap(),
    );
    let state = debug_of(&source);
    let keys = source.checkpoint().unwrap();
    write_first(&path, &keys);
    for backups in [
        None,
        Some(view(true, None)),
        Some(view(false, None)),
        Some(view(
            false,
            Some(BackupHealth::Working {
                last_success: Some(STAMP_3.into()),
            }),
        )),
        Some(view(
            true,
            failing("RunnerOOMKilled", Some("opaque failure mark"), true),
        )),
        Some(view(true, not_known("OperatorQuiet"))),
        Some(view(true, not_reported())),
        Some(working(None)),
        Some(working(Some(""))),
        Some(working(Some(UNDATEABLE))),
    ] {
        let mut tracker = reopened(&path);
        assert_eq!(debug_of(&tracker), state, "inspect before any observation");
        assert_eq!(tracker.checkpoint().unwrap(), keys);
        report.backups = backups;
        expect_silent(
            "a held unknown",
            observe(&mut tracker, &report, 1, u64::MAX).unwrap(),
        );
        assert_eq!(debug_of(&tracker), state);
        assert_eq!(tracker.checkpoint().unwrap(), keys);
        rewrite(&path, &tracker.checkpoint().unwrap());
        assert_state(
            "the retained cursor crosses the file",
            &reopened(&path),
            Some(STAMP_2),
        );
    }
}

/// A non-UTC raw baseline really crosses the file and remains non-UTC even
/// when an equivalent Z reading arrives. Only a later instant advances it.
#[test]
fn a_non_utc_highest_crosses_the_file_without_being_respelled() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, working(Some(OFFSET_EQUAL)));
    expect_silent(
        "non-UTC baseline",
        observe(&mut tracker, &report, 0, 0).unwrap(),
    );
    write_first(&path, &tracker.checkpoint().unwrap());
    let mut tracker = reopened(&path);
    assert_state(
        "inspect the exact raw offset before reading",
        &tracker,
        Some(OFFSET_EQUAL),
    );
    let state = debug_of(&tracker);
    let keys = tracker.checkpoint().unwrap();
    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "equal Z instant",
        observe(&mut tracker, &report, 1, 0).unwrap(),
    );
    assert_eq!(debug_of(&tracker), state);
    assert_eq!(tracker.checkpoint().unwrap(), keys);
    assert_eq!(
        tracker.restore_checkpoint(declared_keys(TARGET, Some(STAMP_1)).as_bytes()),
        Err(BackupCompletionCheckpointError::InvalidState)
    );
    assert_eq!(debug_of(&tracker), state);
    assert_eq!(tracker.checkpoint().unwrap(), keys);
    with_backups(&mut report, working(Some(STAMP_2)));
    let fact = expect_backup(
        "fraction advances the same instant's second",
        observe(&mut tracker, &report, 2, u64::MAX).unwrap(),
    );
    assert_eq!(fact.last_success, STAMP_2);
    assert_eq!(fact.found_at, u64::MAX);
    rewrite(&path, &tracker.checkpoint().unwrap());
    assert_state(
        "the new spelling belongs only to a genuine advance",
        &reopened(&path),
        Some(STAMP_2),
    );
}

/// A fresh tracker adopts a valid history capsule directly — and the adopted
/// raw highest really is the cursor, so the next strict advance emits — while
/// an adopted `null` leaves the tracker fresh, its first valid stamp still
/// the silent baseline.
#[test]
fn a_fresh_tracker_adopts_a_valid_history_or_null_capsule_directly() {
    let mut tracker = restored_from(TARGET, declared_keys(TARGET, Some(STAMP_1)).as_bytes());
    assert_state("the adopted history", &tracker, Some(STAMP_1));

    let mut report = fixture_report();
    with_backups(&mut report, working(Some(STAMP_2)));
    let fact = expect_backup(
        "the first advance over the adopted history",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert_eq!(fact.last_success, STAMP_2, "{fact:?}");

    let mut fresh = restored_from(TARGET, declared_keys(TARGET, None).as_bytes());
    assert_state("the adopted null is still fresh", &fresh, None);
    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the first valid stamp after the adopted null",
        observe(&mut fresh, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_state("the adopted-null baseline", &fresh, Some(STAMP_1));
}

/// Strict decode: wrong roots, a missing version/target/highest key, a
/// missing nullable highest (never defaulted), duplicate same-name keys in
/// the raw literal, unknown fields, wrong-type values and wrong or
/// out-of-range versions are all refused before anything is adopted, with
/// the whole state and the canonical bytes untouched after every refusal.
#[test]
fn strict_decode_refuses_every_wrong_shape() {
    let mut fresh = BackupCompletionTracker::new(TARGET);
    let canonical = fresh.checkpoint().expect("the fresh export");
    let before = debug_of(&fresh);

    let root_cases: [(&str, &[u8], BackupCompletionCheckpointError); 8] = [
        (
            "the positional root array",
            br#"[1,"fixture-prod",null]"#,
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "the empty root array",
            b"[]",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "a scalar root",
            b"1",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "a string root",
            b"\"fixture-prod\"",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "an empty object",
            b"{}",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "a truncated object",
            br#"{"version":1,"target":"fixture-prod""#,
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "not JSON at all",
            b"version one",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
        (
            "malformed UTF-8",
            b"\xff\xfe not json",
            BackupCompletionCheckpointError::InvalidEncoding,
        ),
    ];
    for (why, bytes, expected) in root_cases {
        let err = fresh.restore_checkpoint(bytes).expect_err(why);
        assert_eq!(err, expected, "{why}: {err:?}");
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    let missing_cases: [(&str, String); 3] = [
        (
            "version missing",
            r#"{"target":"fixture-prod","highest":null}"#.to_string(),
        ),
        (
            "target missing",
            r#"{"version":1,"highest":null}"#.to_string(),
        ),
        (
            "highest missing — null is a value, never a stand-in",
            r#"{"version":1,"target":"fixture-prod"}"#.to_string(),
        ),
    ];
    for (why, text) in missing_cases {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    let shape_cases: [(&str, String); 12] = [
        (
            "a duplicated highest key",
            format!(r#"{{"version":1,"target":"{TARGET}","highest":null,"highest":null}}"#),
        ),
        (
            "a duplicated target key",
            format!(r#"{{"version":1,"target":"{TARGET}","target":"{TARGET}","highest":null}}"#),
        ),
        (
            "a duplicated version key",
            format!(r#"{{"version":1,"version":1,"target":"{TARGET}","highest":null}}"#),
        ),
        (
            "an unknown field",
            format!(
                r#"{{"version":1,"target":"{TARGET}","highest":null,"operatorNote":"seeded"}}"#
            ),
        ),
        (
            "a number where the target belongs",
            r#"{"version":1,"target":5,"highest":null}"#.to_string(),
        ),
        (
            "a number where the highest belongs",
            r#"{"version":1,"target":"fixture-prod","highest":5}"#.to_string(),
        ),
        (
            "a boolean where the highest belongs",
            r#"{"version":1,"target":"fixture-prod","highest":true}"#.to_string(),
        ),
        (
            "an array where the highest belongs",
            r#"{"version":1,"target":"fixture-prod","highest":[]}"#.to_string(),
        ),
        (
            "an object where the highest belongs",
            r#"{"version":1,"target":"fixture-prod","highest":{}}"#.to_string(),
        ),
        (
            "a string version",
            r#"{"version":"1","target":"fixture-prod","highest":null}"#.to_string(),
        ),
        (
            "a boolean version",
            r#"{"version":true,"target":"fixture-prod","highest":null}"#.to_string(),
        ),
        (
            "a fractional version",
            r#"{"version":1.0,"target":"fixture-prod","highest":null}"#.to_string(),
        ),
    ];
    for (why, text) in shape_cases {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    for (why, version) in [("version 2", 2), ("version 0", 0)] {
        let text = format!(r#"{{"version":{version},"target":"{TARGET}","highest":null}}"#);
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::UnsupportedVersion,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    assert_eq!(fresh.checkpoint().expect("the fresh export"), canonical);
    assert_eq!(debug_of(&fresh), before);
}

/// A held highest must be exactly what the tracker's own rule can reach —
/// nonempty and dateable through the existing compare helper — so an empty
/// or undateable string is refused even for a fresh tracker and for a
/// holder alike, and nothing about the state or bytes moves.
#[test]
fn an_empty_or_undateable_highest_is_refused_even_fresh() {
    let mut fresh = BackupCompletionTracker::new(TARGET);
    let before = debug_of(&fresh);
    let canonical = fresh.checkpoint().expect("the fresh export");

    let invalid: [(&str, String); 3] = [
        ("an empty highest", declared_keys(TARGET, Some(""))),
        (
            "an undateable highest",
            declared_keys(TARGET, Some(UNDATEABLE)),
        ),
        (
            "a lexically plausible but undateable highest",
            declared_keys(TARGET, Some("2026-13-45T99:99:99Z")),
        ),
    ];
    for (why, text) in invalid {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::InvalidState,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&fresh), before, "{why}: nothing was adopted");
        assert_eq!(
            fresh.checkpoint().expect("the fresh export"),
            canonical,
            "{why}: the bytes stay"
        );
    }

    let mut holder = restored_from(TARGET, declared_keys(TARGET, Some(STAMP_1)).as_bytes());
    let held = debug_of(&holder);
    let held_bytes = holder.checkpoint().expect("the held export");
    let err = holder
        .restore_checkpoint(declared_keys(TARGET, Some("")).as_bytes())
        .expect_err("an empty highest is refused for a holder too");
    assert_eq!(
        err,
        BackupCompletionCheckpointError::InvalidState,
        "{err:?}"
    );
    assert_eq!(debug_of(&holder), held, "the held state stays");
    assert_eq!(
        holder.checkpoint().expect("the held export"),
        held_bytes,
        "the held bytes stay"
    );
}

/// A tracker holding a highest accepts only its identically decoded RAW
/// string back — JSON field order, whitespace and string escapes aside — and
/// refuses `null`, an older or newer instant, and even the SAME instant
/// spelled with a different offset: the raw mark is the identity, and no
/// error ever rewrites the state or the bytes.
#[test]
fn a_holder_accepts_only_its_identically_decoded_raw_highest() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut report = fixture_report();
    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the baseline",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    write_first(&path, &tracker.checkpoint().expect("the baseline export"));
    let mut holder = reopened(&path);

    holder
        .restore_checkpoint(&holder.checkpoint().expect("its own keys"))
        .expect("the identical keys restore");
    assert_state("the holder after its own keys", &holder, Some(STAMP_1));

    let respelled = r#"  { "highest" : "2026-10-16T10:00:00\u005A" , "target" : "fixture-prod" , "version" : 1 }  "#;
    holder
        .restore_checkpoint(respelled.as_bytes())
        .expect("the same decoded string in another JSON spelling restores");
    assert_state(
        "the holder after the re-spelled JSON",
        &holder,
        Some(STAMP_1),
    );

    let held = debug_of(&holder);
    let held_bytes = holder.checkpoint().expect("the held export");
    let refusals: [(&str, String); 6] = [
        (
            "null instead of the held stamp",
            declared_keys(TARGET, None),
        ),
        (
            "an older instant",
            declared_keys(TARGET, Some(OFFSET_OLDER)),
        ),
        ("a newer instant", declared_keys(TARGET, Some(STAMP_2))),
        (
            "the SAME instant with a different offset spelling",
            declared_keys(TARGET, Some(OFFSET_EQUAL)),
        ),
        ("an empty highest", declared_keys(TARGET, Some(""))),
        (
            "an undateable highest",
            declared_keys(TARGET, Some(UNDATEABLE)),
        ),
    ];
    for (why, text) in refusals {
        let err = holder.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::InvalidState,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&holder), held, "{why}: the held state stays");
        assert_eq!(
            holder.checkpoint().expect("the held export"),
            held_bytes,
            "{why}: the held bytes stay"
        );
    }
    assert_eq!(file_bytes(&path), held_bytes, "the file stays untouched");

    let err = holder
        .restore_checkpoint(declared_keys(OTHER, Some(STAMP_1)).as_bytes())
        .expect_err("a foreign target is refused");
    assert_eq!(
        err,
        BackupCompletionCheckpointError::TargetMismatch,
        "{err:?}"
    );
    assert_eq!(debug_of(&holder), held, "the mismatch leaves the state");
}

/// Two trackers for two targets share nothing: each capsule answers only its
/// own target, a home cursor reopens while the other baselines independently,
/// and the scripted report every observation reads is Eq before and after.
#[test]
fn two_instances_and_targets_stay_isolated_and_the_report_is_never_touched() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut home = BackupCompletionTracker::new(TARGET);
    let mut away = BackupCompletionTracker::new(OTHER);
    let mut report = fixture_report();

    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the home baseline",
        observe(&mut home, &report, 1_000, 1_100).expect("a classified read"),
    );
    let home_keys = home.checkpoint().expect("the home export");
    let err = away
        .restore_checkpoint(&home_keys)
        .expect_err("the home keys answer for another tracker");
    assert_eq!(
        err,
        BackupCompletionCheckpointError::TargetMismatch,
        "{err:?}"
    );
    assert_state_for("the away tracker stays fresh", &away, OTHER, None);

    rewrite(&path, &home_keys);
    let mut home = reopened(&path);
    assert_state("the home keys across the file", &home, Some(STAMP_1));

    report.target.name = OTHER.to_string();
    with_backups(&mut report, working(Some(STAMP_2)));
    expect_silent(
        "the away baseline follows its own target",
        observe(&mut away, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_state_for(
        "the away cursor planted its own baseline",
        &away,
        OTHER,
        Some(STAMP_2),
    );
    let away_keys = away.checkpoint().expect("the away export");
    let err = home
        .restore_checkpoint(&away_keys)
        .expect_err("each capsule stays bound to its own target");
    assert_eq!(
        err,
        BackupCompletionCheckpointError::TargetMismatch,
        "{err:?}"
    );
    assert_state("the refusal leaves the home cursor", &home, Some(STAMP_1));
}

/// Finite privacy: while the cursor is held at a known stamp, a reading
/// seeded with synthetic token and kubeconfig sentinels — the whole
/// multi-field UI error genuinely entering a `NotRead` section, the seeded
/// reason riding an unknown verdict — is classified only by the tracker's
/// existing unknown rules; the file saved AFTER the seeded observation
/// carries exactly the three decoded keys and scalars, with no sentinel and
/// no diagnostic anywhere, and the reopened tracker still advances.
#[test]
fn seeded_diagnostics_never_reach_the_capsule_saved_after_the_seeded_observation() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = BackupCompletionTracker::new(TARGET);
    let mut report = fixture_report();

    with_backups(&mut report, working(Some(STAMP_1)));
    expect_silent(
        "the baseline held at a known stamp",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );

    let seeded_error = seeded_ui_error();
    assert!(seeded_error.code.as_deref().unwrap().contains(TOKEN_SEED));
    assert!(
        seeded_error.message.contains(TOKEN_SEED) && seeded_error.message.contains(KUBECONFIG_SEED)
    );
    assert!(seeded_error
        .help
        .as_deref()
        .unwrap()
        .contains(KUBECONFIG_SEED));
    assert!(seeded_error.causes[0].contains(TOKEN_SEED));
    let (field_key, field_value) = seeded_error.fields.iter().next().unwrap();
    assert!(field_key.contains(TOKEN_SEED));
    assert!(field_value.as_str().unwrap().contains(KUBECONFIG_SEED));

    // The seeded payload ACTUALLY enters the report: the whole UI error rides
    // a NotRead section and the seeded reason an unknown verdict.
    report.plans = Section::NotRead {
        error: seeded_error.clone(),
    };
    assert!(matches!(&report.plans, Section::NotRead { error } if error == &seeded_error));
    with_backups(&mut report, view(true, not_known(&seeded_error.message)));
    expect_silent(
        "the seeded unknown verdict is classified by the existing rule",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_state(
        "the seeded read retained the cursor",
        &tracker,
        Some(STAMP_1),
    );

    // The file is saved AFTER the seeded observation and carries only keys.
    write_first(
        &path,
        &tracker.checkpoint().expect("the export after the seed"),
    );
    let bytes = file_bytes(&path);
    let text = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert!(
        !text.contains(TOKEN_SEED),
        "no token in the capsule: {text}"
    );
    assert!(
        !text.contains(KUBECONFIG_SEED),
        "no kubeconfig text in the capsule: {text}"
    );
    let value: Value = serde_json::from_slice(&bytes).expect("the capsule decodes");
    let map = value.as_object().expect("a JSON object capsule");
    assert_eq!(map.len(), 3, "exactly the three keys: {map:?}");
    assert_eq!(map["version"], Value::from(1), "a scalar version");
    assert_eq!(map["target"], Value::from(TARGET), "a scalar target");
    assert_eq!(
        map["highest"],
        Value::from(STAMP_1),
        "the scalar raw highest, nothing else"
    );

    let mut tracker = reopened(&path);
    assert_state(
        "the reopened cursor after the seeded save",
        &tracker,
        Some(STAMP_1),
    );
    with_backups(&mut report, working(Some(STAMP_2)));
    let fact = expect_backup(
        "the reopened tracker still advances",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert_eq!(fact.last_success, STAMP_2, "{fact:?}");
}

/// Poison inputs that carry synthetic sentinels INSIDE valid JSON — an
/// unknown field name and a wrong-typed highest, line breaks JSON-encoded —
/// fail closed with the coded unit error whose Debug echoes nothing, and the
/// tracker state and bytes stay exactly as they were.
#[test]
fn poisoned_but_valid_json_inputs_fail_closed_without_echo() {
    let mut tracker = restored_from(TARGET, declared_keys(TARGET, Some(STAMP_1)).as_bytes());
    let held = debug_of(&tracker);
    let held_bytes = tracker.checkpoint().expect("the held export");

    let unknown_field = format!(
        r#"{{"version":1,"target":"{TARGET}","highest":null,"{TOKEN_SEED}.poison":"{KUBECONFIG_ENCODED}"}}"#
    );
    let bad_type = format!(
        r#"{{"version":1,"target":"{TARGET}","highest":["{TOKEN_SEED}","{KUBECONFIG_ENCODED}"]}}"#
    );
    for (why, text) in [
        ("the unknown-field poison", unknown_field),
        ("the wrong-type poison", bad_type),
    ] {
        // Positive preconditions: the poison parses as valid JSON, its line
        // breaks ride JSON-encoded, and the seeded text really is inside the
        // decoded values — the refusal is schema work, not a syntax accident.
        let parsed: Value = serde_json::from_str(&text).expect(why);
        assert!(text.contains("\\n"), "{why}: the line breaks are encoded");
        assert!(
            contains_string(&parsed, KUBECONFIG_SEED),
            "{why}: the decoded poison really carries the seeded line breaks"
        );
        let err = tracker.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupCompletionCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
        assert_eq!(
            format!("{err:?}"),
            "InvalidEncoding",
            "{why}: the coded unit echoes nothing"
        );
        assert_eq!(debug_of(&tracker), held, "{why}: the held state stays");
        assert_eq!(
            tracker.checkpoint().expect("the held export"),
            held_bytes,
            "{why}: the held bytes stay"
        );
    }
}
