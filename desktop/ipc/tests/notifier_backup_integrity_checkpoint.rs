// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The backup integrity checkpoint leaf (WI-761), pinned from outside the app
//! crate like [`notifier_backup_integrity`]: the tracker's private child codec —
//! auto-loaded through the same `#[path]` harness — exports and restores the
//! baseline flag and the last known bad mark as a strict V1 key capsule, and
//! this file drives the real tracker through actual owned fixture files under
//! the git-ignored `desktop/target`.
//!
//! Pinned rules: the capsule carries exactly four required camelCase keys —
//! `version`, `target`, `baselineKnown` and `lastKnownBadMark` — where `null`
//! is a value for the nullable mark, never a stand-in for a missing key. A
//! `baselineKnown: false` capsule never carries a mark; `true` with `null` is
//! the valid known-false history; any held mark is a nonempty OPAQUE string —
//! raw whitespace allowed, compared only as a raw string, never date-ordered,
//! trimmed or normalized. Unknown fields (including a poisoned key name in otherwise
//! valid JSON), duplicate same-name keys, positional root arrays, wrong types
//! and impossible states fail closed with a coded error that leaves the whole
//! tracker state and the canonical bytes untouched. A restore is bootstrap
//! only: a fresh tracker (`false`/`null`) adopts the exact restored keys,
//! while a tracker holding any knowledge accepts only its identically decoded
//! keys back — never a rollback, a null reset, a different mark or a
//! same-instant respelling. Restart scenarios write an owned file (owner-only
//! from its first byte, atomically replaced) and reopen into a brand-new
//! tracker; schema-only samples need no file. Nothing clones a tracker to
//! fake a restart, the seeded raw reason and every UI-error payload stay out
//! of the saved bytes, and the identity marks are exactly that — identity
//! keys, never a generic secret-admission proof.

use std::path::{Path, PathBuf};

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{BackupHealth, BackupsView, Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/backup_integrity.rs"]
pub mod backup_integrity;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;

use backup_integrity::{
    BackupIntegrityCheckpointError, BackupIntegrityTracker, IntegrityBatch, IntegrityFailedFact,
    TargetMismatch,
};
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker, a reading and a capsule agree without invention.
const TARGET: &str = "fixture-prod";
/// A second target for the isolation proofs.
const OTHER: &str = "fixture-dr";
/// Synthetic token-shaped sentinel, not a credential.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTc2MS1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
/// Synthetic kubeconfig-shaped sentinel, not a credential.
const KUBECONFIG_SEED: &str =
    "apiVersion: v1\nkind: Config\nusers:\n- name: wi761-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";
/// Raw condition marks, exactly as the core would hand them over. Mark A is
/// the first keyed bad; B and C are genuinely different raw marks.
const MARK_A: &str = "2026-11-01T09:00:00Z";
const MARK_B: &str = "2026-11-02T10:30:00Z";
const MARK_C: &str = "2026-11-03T08:15:00Z";
/// The same instant as mark A in another spelling: a different raw string,
/// and so a different key for every purpose of this capsule.
const MARK_A_RESPIELLED: &str = "2026-11-01T09:00:00+00:00";
/// A padded raw mark: the whitespace is part of the opaque identity.
const MARK_B_PADDED: &str = "  2026-11-02T10:30:00Z  ";
/// An undateable raw mark: legitimate source text, never parsed here.
const MARK_UNDATEABLE: &str = "during the storm window";
/// A pure-whitespace raw mark: three spaces, nonempty, never trimmed.
const MARK_SPACES: &str = "   ";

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

/// Scripted input: a failing verdict with its raw context and Core's own flag.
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
/// projected through the real projection helper ([`project_reading`], a
/// borrowed projection, not a new sampling), handed to the tracker with the
/// caller's exact `found_at`; the source report must survive every observation.
fn observe(
    tracker: &mut BackupIntegrityTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<IntegrityBatch, TargetMismatch> {
    let source = report.clone();
    let reading = project_reading(report, checked_at);
    let outcome = tracker.observe(&reading, found_at);
    assert_eq!(
        report, &source,
        "every observation leaves its source report intact"
    );
    outcome
}

/// The batch's integrity-failed fact, failing loudly on absence, on any kind
/// but the frozen [`InboxKind::IntegrityFailed`], and on any target but its own.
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

/// An owned scratch directory under the git-ignored `desktop/target` (built
/// from the compile-time manifest path; `/tmp` may not exist inside Nix).
fn owned_dir() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(1)
        .expect("desktop/ above the ipc crate")
        .join("target");
    tempfile::Builder::new()
        .prefix("wi761-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The capsule file's path inside `dir`.
fn capsule_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("backup-integrity-keys.json")
}

/// The first write of the capsule file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed.
fn write_first(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of the capsule file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi761-checkpoint", Some(0o600))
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

/// A brand-new tracker restored from exactly `bytes`: the bootstrap path.
fn restored_from(bytes: &[u8]) -> BackupIntegrityTracker {
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    tracker
        .restore_checkpoint(bytes)
        .expect("the capsule restores into a fresh tracker");
    tracker
}

/// The capsule file reopened into a brand-new tracker — the restart path.
fn reopened(path: &Path) -> BackupIntegrityTracker {
    restored_from(&file_bytes(path))
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &BackupIntegrityTracker) -> String {
    format!("{tracker:?}")
}

/// The tracker's canonical capsule text, failing loudly on any export error.
fn canonical_text(tracker: &BackupIntegrityTracker) -> String {
    String::from_utf8(tracker.checkpoint().expect("a valid export")).expect("utf-8 capsule")
}

/// The exact declared capsule keys for a state, spelled out raw — used both
/// as a crafted fixture and as the expected canonical form of the states the
/// real observations reach.
fn declared_keys(target: &str, baseline_known: bool, mark: Option<&str>) -> String {
    let mark = match mark {
        Some(mark) => format!("\"{mark}\""),
        None => "null".to_string(),
    };
    format!(
        r#"{{"version":1,"target":"{target}","baselineKnown":{baseline_known},"lastKnownBadMark":{mark}}}"#
    )
}

/// Asserts the tracker holds exactly the named baseline flag and bad mark,
/// through both its full Debug text and its canonical capsule bytes.
fn assert_state(
    why: &str,
    tracker: &BackupIntegrityTracker,
    baseline_known: bool,
    mark: Option<&str>,
) {
    assert_eq!(
        debug_of(tracker),
        format!(
            "BackupIntegrityTracker {{ target: {TARGET:?}, baseline_known: {baseline_known:?}, last_known_bad_mark: {mark:?} }}"
        ),
        "{why}: the complete immediate state"
    );
    assert_eq!(
        canonical_text(tracker),
        declared_keys(TARGET, baseline_known, mark),
        "{why}: the canonical keys"
    );
}

/// The whole-payload seeded UI error: every field and the map key carry the
/// synthetic sentinels. Its words ride only scripted input — never tracker
/// state, never capsule bytes.
fn seeded_ui_error() -> UiError {
    UiError {
        code: Some(format!("{TOKEN_SEED}code")),
        message: format!("{TOKEN_SEED}\n{KUBECONFIG_SEED}unreachable words"),
        help: Some(format!("{KUBECONFIG_SEED}help")),
        causes: vec![format!("{TOKEN_SEED}cause")],
        fields: [(
            format!("{TOKEN_SEED}fieldkey"),
            serde_json::Value::String(format!("{KUBECONFIG_SEED}fieldvalue")),
        )]
        .into_iter()
        .collect(),
    }
}

/// A false/null capsule file reopens into a fresh tracker, every unknown
/// shape it then observes — a missing view, the unknown verdict matrix and a
/// keyed-class bad without a usable mark — changes nothing, and the first
/// keyed bad becomes the SILENT baseline: no integrity event, just the keys.
#[test]
fn a_fresh_capsule_restores_false_null_and_the_first_keyed_bad_is_the_silent_baseline() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let fresh = restored_from(declared_keys(TARGET, false, None).as_bytes());
    assert_state("the restored fresh keys", &fresh, false, None);

    write_first(
        &path,
        fresh.checkpoint().expect("the fresh export").as_slice(),
    );
    assert_owner_only(&path, "the first owned write");
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened fresh keys, before any observe",
        &tracker,
        false,
        None,
    );

    let mut report = fixture_report();
    report.backups = None;
    expect_silent(
        "the missing view",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    assert_state(
        "the missing view preserves the fresh keys",
        &tracker,
        false,
        None,
    );

    for (why, health) in [
        ("an unknown verdict", not_known("unknown words")),
        ("no verdict at all", not_reported()),
        ("an enabled view without health", None),
        (
            "a keyed-class bad without a mark",
            failing("words", None, true),
        ),
        (
            "a keyed-class bad with an empty mark",
            failing("words", Some(""), true),
        ),
    ] {
        with_backups(&mut report, true, health);
        expect_silent(
            why,
            observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
        );
        assert_state(why, &tracker, false, None);
    }

    with_backups(
        &mut report,
        true,
        failing("first bad words", Some(MARK_A), true),
    );
    expect_silent(
        "the first keyed bad on fresh knowledge is the silent baseline",
        observe(&mut tracker, &report, 2_000, 2_100).expect("a classified read"),
    );
    assert_state("the silent baseline keys", &tracker, true, Some(MARK_A));

    rewrite(&path, &tracker.checkpoint().expect("the baseline export"));
    assert_owner_only(&path, "after the atomic rewrite");
    let tracker = reopened(&path);
    assert_state("the saved baseline reopens", &tracker, true, Some(MARK_A));
}

/// A true/null capsule reached from actual known-false shapes (the fixture's
/// disabled view, a Working view, a check_verdict: false) reopens and its
/// first keyed bad EMITS the frozen integrity fact — never a silent fresh
/// reset — carrying the raw mark, the raw reason and the caller's exact
/// `found_at` (0 here, never the `checked_at`).
#[test]
fn a_known_false_capsule_of_true_null_reopens_and_its_first_keyed_bad_emits() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = BackupIntegrityTracker::new(TARGET);
    let mut report = fixture_report();

    expect_silent(
        "the fixture's disabled view is known false",
        observe(&mut tracker, &report, 1_000, 1_100).expect("a classified read"),
    );
    with_backups(&mut report, true, working(Some("2026-11-01T08:00:00Z")));
    expect_silent(
        "a working view is known false too",
        observe(&mut tracker, &report, 1_100, 1_200).expect("a classified read"),
    );
    with_backups(
        &mut report,
        true,
        failing("accusing words", Some(MARK_B), false),
    );
    expect_silent(
        "a check_verdict of false is known false, its reason never parsed",
        observe(&mut tracker, &report, 1_200, 1_300).expect("a classified read"),
    );
    assert_state("the actual known-false history", &tracker, true, None);

    write_first(
        &path,
        tracker
            .checkpoint()
            .expect("the known-false export")
            .as_slice(),
    );
    assert_owner_only(&path, "the first owned write");
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened known-false keys, before any observe",
        &tracker,
        true,
        None,
    );

    with_backups(
        &mut report,
        true,
        failing("raw first bad words", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "the first keyed bad over a known-false capsule emits",
        observe(&mut tracker, &report, 2_000, 0).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert_eq!(fact.reason, "raw first bad words", "{fact:?}");
    assert_eq!(fact.found_at, 0, "{fact:?}: the caller's exact found_at");
    assert_state(
        "the emitted occurrence is held",
        &tracker,
        true,
        Some(MARK_A),
    );

    rewrite(&path, &tracker.checkpoint().expect("the occurrence export"));
    let tracker = reopened(&path);
    assert_state("the saved occurrence reopens", &tracker, true, Some(MARK_A));
}

/// A true/Some(A) capsule file keeps A exactly through a known-false read and
/// the whole unknown matrix — each selected state saved and reopened — and
/// the same raw mark A after them is the same occurrence: silent, never a
/// duplicate.
#[test]
fn a_saved_bad_mark_retains_a_through_known_false_and_unknowns_without_a_duplicate() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let seeded = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    assert_state("the declared A keys", &seeded, true, Some(MARK_A));

    write_first(&path, seeded.checkpoint().expect("the A export").as_slice());
    assert_owner_only(&path, "the first owned write");
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened A keys, before any observe",
        &tracker,
        true,
        Some(MARK_A),
    );

    let mut report = fixture_report();
    with_backups(
        &mut report,
        false,
        failing("ignored words", Some(MARK_B), true),
    );
    expect_silent(
        "the known-false read retains A",
        observe(&mut tracker, &report, 3_000, 3_100).expect("a classified read"),
    );
    assert_state("A through known false", &tracker, true, Some(MARK_A));
    rewrite(&path, &tracker.checkpoint().expect("the A export"));
    let mut tracker = reopened(&path);
    assert_state(
        "A reopens after the known-false save",
        &tracker,
        true,
        Some(MARK_A),
    );

    with_backups(&mut report, true, working(Some("2026-11-01T08:00:00Z")));
    expect_silent(
        "the working view retains A",
        observe(&mut tracker, &report, 3_400, 3_500).expect("a classified read"),
    );
    assert_state("A through the working view", &tracker, true, Some(MARK_A));
    rewrite(&path, &tracker.checkpoint().expect("the A export"));
    let mut tracker = reopened(&path);
    assert_state(
        "A reopens after the working save",
        &tracker,
        true,
        Some(MARK_A),
    );

    with_backups(
        &mut report,
        true,
        failing("check false words", Some(MARK_B), false),
    );
    expect_silent(
        "the check_verdict:false view retains A",
        observe(&mut tracker, &report, 3_600, 3_700).expect("a classified read"),
    );
    assert_state(
        "A through the check-verdict false",
        &tracker,
        true,
        Some(MARK_A),
    );
    rewrite(&path, &tracker.checkpoint().expect("the A export"));
    let mut tracker = reopened(&path);
    assert_state(
        "A reopens after the check-false save",
        &tracker,
        true,
        Some(MARK_A),
    );

    report.backups = None;
    expect_silent(
        "the missing view retains A",
        observe(&mut tracker, &report, 3_200, 3_300).expect("a classified read"),
    );
    for (why, health) in [
        ("an unknown verdict retains A", not_known("unknown words")),
        ("no verdict retains A", not_reported()),
        ("an enabled view without health retains A", None),
        (
            "a keyed-class bad without a mark retains A",
            failing("words", None, true),
        ),
        (
            "a keyed-class bad with an empty mark retains A",
            failing("words", Some(""), true),
        ),
    ] {
        with_backups(&mut report, true, health);
        expect_silent(
            why,
            observe(&mut tracker, &report, 3_200, 3_300).expect("a classified read"),
        );
        assert_state(why, &tracker, true, Some(MARK_A));
    }
    rewrite(&path, &tracker.checkpoint().expect("the A export"));
    let mut tracker = reopened(&path);
    assert_state(
        "A reopens after the unknown saves",
        &tracker,
        true,
        Some(MARK_A),
    );

    with_backups(
        &mut report,
        true,
        failing("later words", Some(MARK_A), true),
    );
    expect_silent(
        "the same raw mark A is the same occurrence, never a duplicate",
        observe(&mut tracker, &report, 4_000, 4_100).expect("a classified read"),
    );
    assert_state("A after its own repeat", &tracker, true, Some(MARK_A));
}

/// A pure-whitespace mark — three spaces, nonempty, never trimmed — is a
/// legitimate opaque identity: a real observed keyed bad emits it raw, the
/// emitted state is saved to the owned 0600 file, a brand-new tracker
/// reopens it verbatim (immediate Debug and canonical keys before any
/// observe), and the same whitespace mark afterwards is the same
/// occurrence, never a duplicate. No date is parsed anywhere.
#[test]
fn a_pure_whitespace_mark_is_held_verbatim_through_the_file_without_a_duplicate() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let seeded = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    assert_state("the declared A keys", &seeded, true, Some(MARK_A));
    write_first(&path, seeded.checkpoint().expect("the A export").as_slice());

    let mut report = fixture_report();
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened A keys, before any observe",
        &tracker,
        true,
        Some(MARK_A),
    );

    with_backups(
        &mut report,
        true,
        failing("whitespace words", Some(MARK_SPACES), true),
    );
    let fact = expect_fact(
        "the pure-whitespace mark is a genuinely different occurrence",
        observe(&mut tracker, &report, 7_000, 7_100).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_SPACES, "{fact:?}");
    assert_eq!(fact.reason, "whitespace words", "{fact:?}");
    assert_state(
        "the whitespace mark is held verbatim",
        &tracker,
        true,
        Some(MARK_SPACES),
    );
    rewrite(&path, &tracker.checkpoint().expect("the whitespace export"));
    assert_owner_only(&path, "after the atomic rewrite");
    let mut tracker = reopened(&path);
    assert_state(
        "the whitespace mark reopens verbatim",
        &tracker,
        true,
        Some(MARK_SPACES),
    );

    with_backups(
        &mut report,
        true,
        failing("repeat words", Some(MARK_SPACES), true),
    );
    expect_silent(
        "the same whitespace mark is the same occurrence, never a duplicate",
        observe(&mut tracker, &report, 7_200, 7_300).expect("a classified read"),
    );
    assert_state(
        "the whitespace mark after its own repeat",
        &tracker,
        true,
        Some(MARK_SPACES),
    );
}

/// A different OPAQUE mark emits exactly one raw fact — even when it is
/// padded with whitespace, undateable, or backwards in time — because the
/// mark is an identity string, never a date. Every emitted state is saved,
/// reopened into a brand-new tracker, and the raw mark rides verbatim with
/// the caller's exact `found_at` (0 and `u64::MAX` included).
#[test]
fn a_different_opaque_mark_emits_once_raw_even_undateable_backwards_or_whitespace() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let seeded = restored_from(declared_keys(TARGET, true, Some(MARK_C)).as_bytes());
    assert_state("the declared C keys", &seeded, true, Some(MARK_C));
    write_first(&path, seeded.checkpoint().expect("the C export").as_slice());

    let mut report = fixture_report();
    let mut tracker = reopened(&path);
    assert_state(
        "the reopened C keys, before any observe",
        &tracker,
        true,
        Some(MARK_C),
    );

    with_backups(
        &mut report,
        true,
        failing("padded words", Some(MARK_B_PADDED), true),
    );
    let fact = expect_fact(
        "the padded raw mark is a genuinely different occurrence",
        observe(&mut tracker, &report, 5_000, 0).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_B_PADDED, "{fact:?}");
    assert_eq!(fact.reason, "padded words", "{fact:?}");
    assert_eq!(fact.found_at, 0, "{fact:?}");
    assert_state(
        "the padded mark is held verbatim",
        &tracker,
        true,
        Some(MARK_B_PADDED),
    );
    rewrite(&path, &tracker.checkpoint().expect("the padded export"));
    let mut tracker = reopened(&path);
    assert_state(
        "the padded mark reopens",
        &tracker,
        true,
        Some(MARK_B_PADDED),
    );

    with_backups(
        &mut report,
        true,
        failing("storm words", Some(MARK_UNDATEABLE), true),
    );
    let fact = expect_fact(
        "an undateable raw mark is still a legitimately different occurrence",
        observe(&mut tracker, &report, 5_100, u64::MAX).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_UNDATEABLE, "{fact:?}");
    assert_eq!(fact.reason, "storm words", "{fact:?}");
    assert_eq!(fact.found_at, u64::MAX, "{fact:?}");
    assert_state(
        "the undateable mark is held verbatim",
        &tracker,
        true,
        Some(MARK_UNDATEABLE),
    );
    rewrite(&path, &tracker.checkpoint().expect("the undateable export"));
    let mut tracker = reopened(&path);
    assert_state(
        "the undateable mark reopens",
        &tracker,
        true,
        Some(MARK_UNDATEABLE),
    );

    with_backups(
        &mut report,
        true,
        failing("backwards words", Some(MARK_A), true),
    );
    let fact = expect_fact(
        "a backwards raw mark is allowed — the mark is opaque, never ordered",
        observe(&mut tracker, &report, 5_200, 5_300).expect("a classified read"),
    );
    assert_eq!(fact.last_transition, MARK_A, "{fact:?}");
    assert_eq!(fact.reason, "backwards words", "{fact:?}");
    assert_state(
        "the backwards mark is held verbatim",
        &tracker,
        true,
        Some(MARK_A),
    );
    rewrite(&path, &tracker.checkpoint().expect("the backwards export"));
    let tracker = reopened(&path);
    assert_state(
        "the backwards mark reopens from the file",
        &tracker,
        true,
        Some(MARK_A),
    );
}

/// A holding tracker accepts only its identically decoded keys back, across
/// JSON field order, whitespace and string escapes; a fresh-state rollback,
/// a null reset, a different mark and a same-instant respelling are each
/// refused with the coded [`BackupIntegrityCheckpointError::InvalidState`],
/// leaving the whole state and the canonical bytes untouched.
#[test]
fn a_holding_tracker_accepts_only_its_identically_decoded_keys() {
    let mut holding = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    let canonical = holding.checkpoint().expect("the holding export");
    let before = debug_of(&holding);

    let refusals: [(&str, String); 4] = [
        (
            "fresh keys never roll a holder back",
            declared_keys(TARGET, false, None),
        ),
        (
            "null never resets a held mark",
            declared_keys(TARGET, true, None),
        ),
        (
            "a different raw mark is never adopted",
            declared_keys(TARGET, true, Some(MARK_B)),
        ),
        (
            "the same instant in another spelling is another key",
            declared_keys(TARGET, true, Some(MARK_A_RESPIELLED)),
        ),
    ];
    for (why, text) in refusals {
        let err = holding.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidState,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&holding), before, "{why}: the holding state stays");
        assert_eq!(
            holding.checkpoint().expect("the export"),
            canonical,
            "{why}"
        );
    }

    // The identical decoded keys, in another JSON spelling: reordered keys,
    // pretty whitespace, and one escape inside the mark. Same decoded state.
    let pretty = format!(
        r#"{{
  "lastKnownBadMark": "2026-11-01T09:00:0\u0030Z",
  "baselineKnown": true,
  "target": "{TARGET}",
  "version": 1
}}"#
    );
    assert!(
        pretty.contains("\\u0030"),
        "the escape is really in the bytes: {pretty:?}"
    );
    let decoded: serde_json::Value =
        serde_json::from_str(&pretty).expect("the fixture is valid JSON");
    assert_eq!(
        decoded["lastKnownBadMark"],
        serde_json::json!(MARK_A),
        "the escape decodes to the identical raw mark"
    );
    assert_eq!(decoded["baselineKnown"], serde_json::json!(true));
    assert_eq!(decoded["target"], serde_json::json!(TARGET));
    assert_eq!(decoded["version"], serde_json::json!(1));
    holding
        .restore_checkpoint(pretty.as_bytes())
        .expect("the identically decoded keys restore across format and order");
    assert_eq!(debug_of(&holding), before, "the decoded state is identical");
    assert_eq!(
        holding.checkpoint().expect("the export"),
        canonical,
        "the canonical bytes are unchanged"
    );

    let mut known_false = restored_from(declared_keys(TARGET, true, None).as_bytes());
    let before = debug_of(&known_false);
    known_false
        .restore_checkpoint(declared_keys(TARGET, true, None).as_bytes())
        .expect("the identical known-false keys restore idempotently");
    assert_eq!(debug_of(&known_false), before);
    let err = known_false
        .restore_checkpoint(declared_keys(TARGET, true, Some(MARK_A)).as_bytes())
        .expect_err("a held known-false history never adopts a mark out of nowhere");
    assert_eq!(err, BackupIntegrityCheckpointError::InvalidState, "{err:?}");
    let err = known_false
        .restore_checkpoint(declared_keys(TARGET, false, None).as_bytes())
        .expect_err("a held known-false history never rolls back to fresh");
    assert_eq!(err, BackupIntegrityCheckpointError::InvalidState, "{err:?}");
    assert_eq!(debug_of(&known_false), before);
}

/// A holder reopened from an actual file refuses every error family —
/// encoding (malformed UTF-8, a bare null root, a positional root array, a
/// duplicated key, an unknown field), a foreign version, a foreign target
/// and an impossible-or-different state — and after EACH refusal the FULL
/// immediate state and the canonical export bytes are exactly unchanged.
#[test]
fn a_file_reopened_holder_refuses_every_error_family_and_keeps_its_state_and_bytes() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let seeded = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    write_first(&path, seeded.checkpoint().expect("the A export").as_slice());
    let mut holder = reopened(&path);
    assert_state(
        "the reopened holder, before any refusal",
        &holder,
        true,
        Some(MARK_A),
    );
    let canonical = holder.checkpoint().expect("the holding export");
    let before = debug_of(&holder);

    let encoding_cases: Vec<(&str, Vec<u8>)> = vec![
        ("malformed UTF-8 bytes", b"\xff\xfe{\"version\":1".to_vec()),
        ("a bare JSON null root", b"null".to_vec()),
        (
            "the positional root array",
            br#"[1,"fixture-prod",true,"2026-11-01T09:00:00Z"]"#.to_vec(),
        ),
        (
            "a duplicated mark key",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":"{MARK_A}","lastKnownBadMark":"{MARK_A}"}}"#
            )
            .into_bytes(),
        ),
        (
            "an unknown field",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":"{MARK_A}","operatorNote":"seeded"}}"#
            )
            .into_bytes(),
        ),
    ];
    for (why, bytes) in encoding_cases {
        let err = holder.restore_checkpoint(&bytes).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&holder), before, "{why}: the full state stays");
        assert_eq!(holder.checkpoint().expect("the export"), canonical, "{why}");
    }

    let version_two = format!(
        r#"{{"version":2,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":"{MARK_A}"}}"#
    );
    let err = holder
        .restore_checkpoint(version_two.as_bytes())
        .expect_err("a foreign version is refused");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::UnsupportedVersion,
        "{err:?}"
    );
    assert_eq!(debug_of(&holder), before);
    assert_eq!(holder.checkpoint().expect("the export"), canonical);

    let foreign = declared_keys(OTHER, true, Some(MARK_A));
    let err = holder
        .restore_checkpoint(foreign.as_bytes())
        .expect_err("a valid capsule for another target is refused");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::TargetMismatch,
        "{err:?}"
    );
    assert_eq!(debug_of(&holder), before);
    assert_eq!(holder.checkpoint().expect("the export"), canonical);

    let state_cases: [(&str, String); 4] = [
        (
            "fresh keys never roll a holder back",
            declared_keys(TARGET, false, None),
        ),
        (
            "null never resets a held mark",
            declared_keys(TARGET, true, None),
        ),
        (
            "a different raw mark is never adopted",
            declared_keys(TARGET, true, Some(MARK_B)),
        ),
        (
            "the same instant in another spelling is another key",
            declared_keys(TARGET, true, Some(MARK_A_RESPIELLED)),
        ),
    ];
    for (why, text) in state_cases {
        let err = holder.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidState,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&holder), before, "{why}: the full state stays");
        assert_eq!(holder.checkpoint().expect("the export"), canonical, "{why}");
    }

    assert_eq!(
        debug_of(&holder),
        before,
        "the holder ends exactly as it began"
    );
    assert_eq!(holder.checkpoint().expect("the export"), canonical);
}

/// Fully valid candidate keys stay bound to their own target: after schema
/// and state validation, a tracker of another target refuses adoption with
/// the coded [`BackupIntegrityCheckpointError::TargetMismatch`].
#[test]
fn a_capsule_stays_bound_to_its_own_target() {
    let home = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    let mut away = BackupIntegrityTracker::new(OTHER);
    let err = away
        .restore_checkpoint(home.checkpoint().expect("the home export").as_slice())
        .expect_err("each capsule stays bound to its own target");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::TargetMismatch,
        "{err:?}"
    );

    let mut away = BackupIntegrityTracker::new(OTHER);
    away.restore_checkpoint(declared_keys(OTHER, false, None).as_bytes())
        .expect("the away capsule bootstraps into the away tracker");
    let err = away
        .restore_checkpoint(declared_keys(TARGET, false, None).as_bytes())
        .expect_err("the away tracker refuses the home capsule too");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::TargetMismatch,
        "{err:?}"
    );
    assert_eq!(
        debug_of(&away),
        format!("BackupIntegrityTracker {{ target: {OTHER:?}, baseline_known: false, last_known_bad_mark: None }}"),
        "the refused capsule leaves the away tracker untouched"
    );
    assert_eq!(
        canonical_text(&away),
        declared_keys(OTHER, false, None),
        "the away canonical keys are unchanged"
    );
}

/// The constructor's target is taken exactly as given — the empty target is a
/// valid identity, never trimmed, defaulted or repaired — and its capsule
/// binds to it exactly.
#[test]
fn the_constructor_takes_the_target_exactly_including_the_empty_one() {
    let mut empty = BackupIntegrityTracker::new("");
    assert_eq!(
        debug_of(&empty),
        r#"BackupIntegrityTracker { target: "", baseline_known: false, last_known_bad_mark: None }"#,
        "the empty-target fresh state"
    );
    assert_eq!(
        canonical_text(&empty),
        declared_keys("", false, None),
        "the empty-target fresh keys"
    );
    empty
        .restore_checkpoint(declared_keys("", true, Some(MARK_A)).as_bytes())
        .expect("the empty-target capsule bootstraps");
    assert_eq!(
        debug_of(&empty),
        format!("BackupIntegrityTracker {{ target: \"\", baseline_known: true, last_known_bad_mark: Some({MARK_A:?}) }}"),
        "the empty-target A state"
    );
    assert_eq!(
        canonical_text(&empty),
        declared_keys("", true, Some(MARK_A)),
        "the empty-target A keys"
    );
    let err = empty
        .restore_checkpoint(declared_keys(TARGET, true, Some(MARK_A)).as_bytes())
        .expect_err("a named capsule never answers for the empty target");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::TargetMismatch,
        "{err:?}"
    );
}

/// Strict decode: wrong roots, every one of the four keys missing, duplicate
/// same-name keys in the raw literal, unknown fields, wrong scalar types and
/// out-of-range versions are refused; the impossible states — a mark under a
/// false baseline, an empty mark — are refused as states; every refusal
/// leaves the fresh tracker and its canonical bytes exactly as they were.
#[test]
fn strict_decode_and_validate_refuse_every_wrong_shape() {
    let mut fresh = BackupIntegrityTracker::new(TARGET);
    let canonical = fresh.checkpoint().expect("the fresh export");
    let before = debug_of(&fresh);

    let root_cases: [(&str, &[u8], BackupIntegrityCheckpointError); 7] = [
        (
            "the positional root array",
            br#"[1,"fixture-prod",false,null]"#,
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "the empty root array",
            b"[]",
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "a scalar root",
            b"1",
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "a string root",
            b"\"fixture-prod\"",
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "an empty object",
            b"{}",
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "a truncated object",
            br#"{"version":1,"target":"fixture-prod""#,
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
        (
            "not JSON at all",
            b"version one",
            BackupIntegrityCheckpointError::InvalidEncoding,
        ),
    ];
    for (why, bytes, expected) in root_cases {
        let err = fresh.restore_checkpoint(bytes).expect_err(why);
        assert_eq!(err, expected, "{why}: {err:?}");
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    let missing_cases: [(&str, String); 4] = [
        (
            "version missing",
            r#"{"target":"fixture-prod","baselineKnown":false,"lastKnownBadMark":null}"#
                .to_string(),
        ),
        (
            "target missing",
            r#"{"version":1,"baselineKnown":false,"lastKnownBadMark":null}"#.to_string(),
        ),
        (
            "baselineKnown missing",
            r#"{"version":1,"target":"fixture-prod","lastKnownBadMark":null}"#.to_string(),
        ),
        (
            "lastKnownBadMark missing",
            r#"{"version":1,"target":"fixture-prod","baselineKnown":false}"#.to_string(),
        ),
    ];
    for (why, text) in missing_cases {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
    }

    let duplicate_mark = format!(
        r#"{{"version":1,"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null,"lastKnownBadMark":"{MARK_A}"}}"#
    );
    let err = fresh
        .restore_checkpoint(duplicate_mark.as_bytes())
        .expect_err("a duplicated same-name mark key is refused in the raw literal");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::InvalidEncoding,
        "{err:?}"
    );
    let duplicate_target = format!(
        r#"{{"version":1,"target":"{TARGET}","target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null}}"#
    );
    let err = fresh
        .restore_checkpoint(duplicate_target.as_bytes())
        .expect_err("a duplicated target is refused too");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::InvalidEncoding,
        "{err:?}"
    );

    let unknown = format!(
        r#"{{"version":1,"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null,"operatorNote":"seeded"}}"#
    );
    let err = fresh
        .restore_checkpoint(unknown.as_bytes())
        .expect_err("an unknown field is refused");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::InvalidEncoding,
        "{err:?}"
    );

    let shape_cases: [(&str, String); 9] = [
        (
            "a number where the baseline flag belongs",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":1,"lastKnownBadMark":null}}"#
            ),
        ),
        (
            "a string where the baseline flag belongs",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":"true","lastKnownBadMark":null}}"#
            ),
        ),
        (
            "a number where the mark belongs",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":5}}"#
            ),
        ),
        (
            "an array where the mark belongs",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":[]}}"#
            ),
        ),
        (
            "an object where the mark belongs",
            format!(
                r#"{{"version":1,"target":"{TARGET}","baselineKnown":true,"lastKnownBadMark":{{}}}}"#
            ),
        ),
        (
            "a number where the target belongs",
            r#"{"version":1,"target":5,"baselineKnown":false,"lastKnownBadMark":null}"#.to_string(),
        ),
        (
            "a string version",
            format!(
                r#"{{"version":"1","target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null}}"#
            ),
        ),
        (
            "a boolean version",
            format!(
                r#"{{"version":true,"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null}}"#
            ),
        ),
        (
            "a fractional version",
            format!(
                r#"{{"version":1.0,"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null}}"#
            ),
        ),
    ];
    for (why, text) in shape_cases {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidEncoding,
            "{why}: {err:?}"
        );
    }

    for (why, version) in [("version 2", 2), ("version 0", 0)] {
        let text = format!(
            r#"{{"version":{version},"target":"{TARGET}","baselineKnown":false,"lastKnownBadMark":null}}"#
        );
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::UnsupportedVersion,
            "{why}: {err:?}"
        );
    }

    let state_cases: [(&str, String); 3] = [
        (
            "a mark under a false baseline is an impossible state",
            declared_keys(TARGET, false, Some(MARK_A)),
        ),
        (
            "an empty mark under a true baseline is refused",
            declared_keys(TARGET, true, Some("")),
        ),
        (
            "an empty mark under a false baseline is doubly impossible",
            declared_keys(TARGET, false, Some("")),
        ),
    ];
    for (why, text) in state_cases {
        let err = fresh.restore_checkpoint(text.as_bytes()).expect_err(why);
        assert_eq!(
            err,
            BackupIntegrityCheckpointError::InvalidState,
            "{why}: {err:?}"
        );
        assert_eq!(debug_of(&fresh), before, "{why}: the fresh state stays");
    }

    assert_eq!(fresh.checkpoint().expect("the fresh export"), canonical);
    assert_eq!(debug_of(&fresh), before);
}

/// An unknown key name poisons otherwise-valid JSON: the crafted bytes carry
/// the escaped LF and the sentinel (asserted as an explicit precondition, so
/// the refusal is never a vacuous absence), the refusal is the coded
/// [`BackupIntegrityCheckpointError::InvalidEncoding`], and the coded unit
/// never echoes the payload.
#[test]
fn an_unknown_key_name_poisons_valid_json_without_an_echo() {
    let mut fresh = BackupIntegrityTracker::new(TARGET);
    let canonical = fresh.checkpoint().expect("the fresh export");
    let before = debug_of(&fresh);

    let poison_key = format!("{TOKEN_SEED}field\n{KUBECONFIG_SEED}");
    let poisoned = serde_json::json!({
        "version": 1,
        "target": TARGET,
        "baselineKnown": false,
        "lastKnownBadMark": serde_json::Value::Null,
        poison_key.clone(): format!("{TOKEN_SEED}value"),
    });
    let raw = poisoned.to_string();
    assert!(
        raw.contains("\\n"),
        "the LF is JSON-escaped, so the bytes are valid JSON: {raw:?}"
    );
    assert!(
        raw.contains(TOKEN_SEED),
        "the poisoned key really rides the encoded bytes: {raw:?}"
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).expect("the poison rides VALID JSON");
    assert_eq!(
        parsed["version"],
        serde_json::json!(1),
        "the valid capsule keys survive alongside the poison"
    );
    let decoded_poison = parsed
        .get(poison_key.as_str())
        .and_then(serde_json::Value::as_str)
        .expect("the poisoned unknown key is present in the decoded JSON");
    assert_eq!(
        decoded_poison,
        format!("{TOKEN_SEED}value"),
        "the poison key decodes to its real LF form and carries its payload"
    );

    let err = fresh
        .restore_checkpoint(raw.as_bytes())
        .expect_err("an unknown key name is refused even in valid JSON");
    assert_eq!(
        err,
        BackupIntegrityCheckpointError::InvalidEncoding,
        "{err:?}"
    );
    let rendered = format!("{err:?}");
    assert!(
        !rendered.contains(TOKEN_SEED) && !rendered.contains(KUBECONFIG_SEED),
        "the coded unit never echoes the payload: {rendered}"
    );
    assert_eq!(debug_of(&fresh), before, "the fresh state stays");
    assert_eq!(fresh.checkpoint().expect("the export"), canonical);
}

/// Finite privacy: the seeded raw reason reaches the real ephemeral fact and
/// a whole-payload seeded UI error reaches the real read input, and the
/// snapshot saved AFTER those seeded observations carries exactly the four
/// decoded keys and scalars — the seeded words appear in no decoded key, no
/// decoded value and no tracker Debug text, while the identity mark (a key,
/// not a claimed secret) rides exactly as itself.
#[test]
fn seeded_reason_and_ui_error_payloads_never_reach_the_saved_capsule() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = restored_from(declared_keys(TARGET, true, Some(MARK_A)).as_bytes());
    assert_state(
        "the reopened A keys, before any observe",
        &tracker,
        true,
        Some(MARK_A),
    );
    write_first(
        &path,
        tracker.checkpoint().expect("the A export").as_slice(),
    );

    let mut report = fixture_report();
    let seeded_reason = format!("{TOKEN_SEED}\n{KUBECONFIG_SEED}integrity words");
    with_backups(
        &mut report,
        true,
        failing(&seeded_reason, Some(MARK_B), true),
    );
    let fact = expect_fact(
        "the seeded failing fact",
        observe(&mut tracker, &report, 6_000, 6_100).expect("a classified read"),
    );
    assert!(
        fact.reason.contains(TOKEN_SEED) && fact.reason.contains(KUBECONFIG_SEED),
        "the raw fact really carries the seed: {fact:?}"
    );
    assert_eq!(fact.last_transition, MARK_B, "{fact:?}");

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
    report.plans = Section::NotRead {
        error: seeded_error.clone(),
    };
    assert!(matches!(&report.plans, Section::NotRead { error } if error == &seeded_error));
    with_backups(&mut report, true, not_known(&seeded_error.message));
    expect_silent(
        "the seeded unknown verdict holds the occurrence",
        observe(&mut tracker, &report, 6_200, 6_300).expect("a classified read"),
    );

    // The file is saved AFTER the seeded observations: the atomic rewrite of
    // the very capsule the reopen came from.
    rewrite(
        &path,
        &tracker.checkpoint().expect("the export after the seeds"),
    );

    let text = String::from_utf8(file_bytes(&path)).expect("utf-8 capsule");
    for seed in [
        TOKEN_SEED,
        KUBECONFIG_SEED,
        "integrity words",
        "unreachable words",
        "fieldkey",
    ] {
        assert!(!text.contains(seed), "the capsule leaked {seed:?}: {text}");
    }

    let value: serde_json::Value =
        serde_json::from_slice(&file_bytes(&path)).expect("the canonical JSON object");
    let object = value.as_object().expect("a named object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["baselineKnown", "lastKnownBadMark", "target", "version"],
        "exactly the four decoded keys, none else: {keys:?}"
    );
    assert_eq!(object["version"], serde_json::json!(1), "{object:?}");
    assert_eq!(object["target"], serde_json::json!(TARGET), "{object:?}");
    assert_eq!(
        object["baselineKnown"],
        serde_json::json!(true),
        "{object:?}"
    );
    assert_eq!(
        object["lastKnownBadMark"],
        serde_json::json!(MARK_B),
        "{object:?}: the identity mark rides exactly as itself"
    );
    for text in object
        .keys()
        .map(String::as_str)
        .chain(object.values().filter_map(serde_json::Value::as_str))
    {
        for seed in [TOKEN_SEED, KUBECONFIG_SEED, "fieldkey", "unreachable words"] {
            assert!(
                !text.contains(seed),
                "decoded JSON string leaked a diagnostic"
            );
        }
    }

    let reopened = reopened(&path);
    assert_state(
        "the reopened seeded occurrence",
        &reopened,
        true,
        Some(MARK_B),
    );
    let debug = debug_of(&reopened);
    for seed in [TOKEN_SEED, KUBECONFIG_SEED, "integrity words", "fieldkey"] {
        assert!(
            !debug.contains(seed),
            "the tracker Debug leaked {seed:?}: {debug}"
        );
    }
    assert!(
        debug.contains(MARK_B),
        "the identity mark is state: {debug}"
    );
}
