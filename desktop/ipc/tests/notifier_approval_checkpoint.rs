// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approval checkpoint leaf (WI-747), pinned from outside the app crate
//! like [`notifier_approvals`]: the private child codec of
//! [`approvals::ApprovalTracker`] — auto-loaded through the same `#[path]`
//! harness — exports and restores the tracker's last-known subject set as a
//! versioned, key-only V1 format, and this file drives the real diff through
//! actual owned fixture files under the git-ignored `desktop/target`.
//!
//! Pinned rules: the fresh tracker (`null` `lastKnown`) stays unknown across
//! a restore, so its first comparable plans are still the initial marker; a
//! known-empty baseline crosses the file and keeps later plans new; a known
//! set replays without duplicates, keeps unknown and unkeyable reads from
//! touching it, and accepts only its identical decoded set back — never a
//! `None` reset, never a different set. Identity is the exact
//! `namespace`/`name`/`created` triple with an opaque, never-parsed creation
//! mark; row order and JSON spacing are not identity. Malformed, mistyped,
//! missing, duplicated, extra or empty bytes fail closed with a structured
//! error that leaves the old state and export bytes untouched, and nothing
//! but the three identity keys ever reaches the bytes — no classification,
//! no diagnostic, no seeded word.

use std::collections::BTreeMap;
use std::path::Path;

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::status::{Section, StatusReport};
use apprafter_core::UiError;

#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;

use approvals::{
    ApprovalBatch, ApprovalCheckpointError, ApprovalTracker, Comparison, UncomparableReason,
};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker, a reading and the checkpoint bytes all agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// A distinctive diagnostic seed a real [`UiError`] payload would carry; the
/// saved checkpoint keys must never repeat it, and neither may a schema
/// error's debug output.
const SEED: &str = "confidential-seed-747-unreachable-words";
/// Synthetic token-shaped and kubeconfig-shaped sentinels, not credentials.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTc0Ny1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
const KUBECONFIG_SEED: &str =
    "apiVersion: v1\nkind: Config\nusers:\n- name: wi747-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";

/// Plan A's identity pieces (B36): namespace, name and the raw creation mark.
const A_NS: &str = "shop";
const A_NAME: &str = "shop-1";
const A_MARK: &str = "2026-10-01T09:00:00Z";
/// Plan B's identity pieces: another plan in the same namespace.
const B_NS: &str = "shop";
const B_NAME: &str = "shop-2";
const B_MARK: &str = "2026-11-01T09:00:00Z";

// ── Scripted input builders (declared data, no recompute) ───────────────

/// A pure core fixture read ([`StatusCase::Healthy`] answers the plans
/// section known-empty). The report is synthetic fixture data, declared as
/// such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// One actual [`PendingPlan`] with a complete B36 identity and the given
/// classification (which is not part of identity).
fn plan(namespace: &str, name: &str, created: &str, classification: Option<&str>) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: classification.map(str::to_string),
        created: Some(created.to_string()),
    }
}

/// The tests' workhorse plan A.
fn a_plan() -> PendingPlan {
    plan(A_NS, A_NAME, A_MARK, Some("destructive"))
}

/// The tests' second plan B.
fn b_plan() -> PendingPlan {
    plan(B_NS, B_NAME, B_MARK, Some("routine"))
}

/// Scripted input: overwrite the plans section with the given actual Core
/// [`PendingPlan`] values, exactly as a real read would have produced them.
fn with_plans(report: &mut StatusReport, plans: Vec<PendingPlan>) {
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
}

/// A synthetic refusal diagnostic for the `NotRead` section, declared input.
fn refusal_seed() -> UiError {
    seeded_error(SEED)
}

/// Scripted input: the plans section was asked for and refused.
fn with_plans_not_read(report: &mut StatusReport, error: UiError) {
    report.plans = Section::NotRead { error };
}

/// Scripted input: the plans section was never asked.
fn with_plans_not_checked(report: &mut StatusReport) {
    report.plans = Section::NotChecked;
}

/// A synthetic refusal diagnostic with the given seed words, declared input:
/// every [`UiError`] field and the map key carry the sentinels.
fn seeded_error(seed: &str) -> UiError {
    let payload = format!("{seed}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    UiError {
        code: Some(payload.clone()),
        message: payload.clone(),
        help: Some(payload.clone()),
        causes: vec![payload.clone()],
        fields: BTreeMap::from([(payload.clone(), serde_json::Value::String(payload))]),
    }
}

// ── Observation and assertion helpers ───────────────────────────────────

/// One observation for the tracker's own target, at the given instant: the
/// actual projection seam, no reader involved.
fn observe(tracker: &mut ApprovalTracker, report: &StatusReport, found_at: u64) -> ApprovalBatch {
    let source = report.clone();
    let batch = tracker
        .observe(&inputs::project_reading(report, found_at), found_at)
        .expect("the reading answers for the tracker's own target");
    assert_eq!(
        report, &source,
        "the observation leaves the source report intact"
    );
    batch
}

/// The emitted facts' identities, in the order they were emitted.
fn subjects(batch: &ApprovalBatch) -> Vec<(&str, &str, &str)> {
    batch
        .found
        .iter()
        .map(|found| {
            (
                found.namespace.as_str(),
                found.name.as_str(),
                found.created.as_str(),
            )
        })
        .collect()
}

/// The batch's reason class, failing loudly when the read compared instead.
fn expect_uncomparable(batch: &ApprovalBatch) -> UncomparableReason {
    match batch.comparison {
        Comparison::Uncomparable { reason } => reason,
        Comparison::Comparable { first_comparable } => {
            panic!("the read compared (first: {first_comparable}): {batch:?}")
        }
    }
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &ApprovalTracker) -> String {
    format!("{tracker:?}")
}

/// A fresh tracker restored from `bytes` — the exact bootstrap path a real
/// startup takes with its checkpoint file.
fn restored(bytes: &[u8]) -> ApprovalTracker {
    let mut tracker = ApprovalTracker::new(TARGET);
    tracker
        .restore_checkpoint(bytes)
        .expect("a valid restore into a fresh tracker");
    tracker
}

// ── Declared V1 checkpoint bytes (every strict shape spelled out) ───────

/// The exact V1 fresh bytes: three required camelCase keys, `null` where the
/// state is truly absent.
fn fresh_keys(target: &str) -> Vec<u8> {
    format!(r#"{{"version":1,"target":"{target}","lastKnown":null}}"#).into_bytes()
}

/// Declared checkpoint input with the `lastKnown` rows spliced in raw, so no
/// codec help is involved anywhere.
fn declared_keys(target: &str, rows: &str) -> Vec<u8> {
    format!(r#"{{"version":1,"target":"{target}","lastKnown":{rows}}}"#).into_bytes()
}

/// One declared subject row: exactly the three required identity keys.
fn row(namespace: &str, name: &str, created: &str) -> String {
    format!(r#"{{"namespace":"{namespace}","name":"{name}","created":"{created}"}}"#)
}

/// The declared canonical A rows (the set's own order, A before B).
fn a_rows() -> String {
    format!("[{}]", row(A_NS, A_NAME, A_MARK))
}

/// The declared canonical A+B rows.
fn ab_rows() -> String {
    format!(
        "[{},{}]",
        row(A_NS, A_NAME, A_MARK),
        row(B_NS, B_NAME, B_MARK)
    )
}

/// The exact canonical bytes of a tracker holding A only.
fn a_keys(target: &str) -> Vec<u8> {
    declared_keys(target, &a_rows())
}

/// The exact canonical bytes of a tracker holding A+B.
fn ab_keys(target: &str) -> Vec<u8> {
    declared_keys(target, &ab_rows())
}

// ── Owned fixture file under the ignored desktop/target ─────────────────

/// An owned scratch directory under the git-ignored `desktop/target` (built
/// from the compile-time manifest path; `/tmp` may not exist inside Nix).
fn owned_dir() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(1)
        .expect("desktop/ above the ipc crate")
        .join("target");
    tempfile::Builder::new()
        .prefix("wi747-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("approval-keys.json")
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
    cli_core::fsutil::atomic_replace(path, bytes, "wi747-checkpoint", Some(0o600))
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

/// Every refused restore must keep every state bit and canonical byte intact.
fn reject_unchanged(
    tracker: &mut ApprovalTracker,
    bytes: &[u8],
    err: ApprovalCheckpointError,
    why: &str,
) {
    let state = debug_of(tracker);
    let keys = tracker.checkpoint().expect("valid holding state");
    assert_eq!(tracker.restore_checkpoint(bytes), Err(err), "{why}");
    assert_eq!(debug_of(tracker), state, "{why}");
    assert_eq!(tracker.checkpoint().unwrap(), keys, "{why}");
}

/// Check decoded strings as well: JSON escaping must not hide a multiline
/// seed.
fn no_seeded_json_strings(value: &serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            for seed in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
                assert!(!text.contains(seed), "decoded checkpoint leaked a sentinel");
            }
        }
        serde_json::Value::Array(values) => values.iter().for_each(no_seeded_json_strings),
        serde_json::Value::Object(values) => {
            for (key, value) in values {
                no_seeded_json_strings(&serde_json::Value::String(key.clone()));
                no_seeded_json_strings(value);
            }
        }
        _ => {}
    }
}

/// The fresh `null` snapshot restores into a brand-new tracker as the exact
/// unknown state — its Debug and bytes equal a fresh tracker's before any
/// observation can mask a bad restore — so the first plan A afterwards is
/// still the initial marker, and the file was owner-only on disk.
#[test]
fn a_fresh_null_file_restores_unknown_and_the_first_plan_stays_initial() {
    let dir = owned_dir();
    let path = fixture_path(&dir);

    // The fresh snapshot is the exact declared V1 shape, and it restores.
    let fresh = ApprovalTracker::new(TARGET)
        .checkpoint()
        .expect("a fresh export");
    assert_eq!(fresh, fresh_keys(TARGET), "the fresh bytes are the keys");
    write_first(&path, &fresh);
    assert_eq!(read_file(&path), fresh, "the reopened bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // Restart: a NEW tracker from the reopened file's bytes alone, checked
    // immediately — unknown state, unchanged bytes — before any observation.
    let mut tracker = restored(&read_file(&path));
    assert_eq!(
        debug_of(&tracker),
        debug_of(&ApprovalTracker::new(TARGET)),
        "a null restore is the exact unknown state"
    );
    assert_eq!(
        tracker.checkpoint().expect("the re-export"),
        fresh_keys(TARGET),
        "the null restore moved no key"
    );

    // Unknown before that first comparable read must not invent a baseline.
    let mut report = fixture_report();
    let unknown_state = debug_of(&tracker);
    with_plans_not_read(&mut report, refusal_seed());
    assert_eq!(
        expect_uncomparable(&observe(&mut tracker, &report, 0)),
        UncomparableReason::NotRead
    );
    assert_eq!(debug_of(&tracker), unknown_state);
    assert_eq!(tracker.checkpoint().unwrap(), fresh);
    with_plans_not_checked(&mut report);
    assert_eq!(
        expect_uncomparable(&observe(&mut tracker, &report, 1)),
        UncomparableReason::NotChecked
    );
    assert_eq!(debug_of(&tracker), unknown_state);
    assert_eq!(tracker.checkpoint().unwrap(), fresh);
    // The first comparable read is still the initial marker.
    with_plans(&mut report, vec![a_plan()]);
    let batch = observe(&mut tracker, &report, 1_000);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert!(batch.found[0].initial, "{batch:?}");
    assert!(!batch.found[0].notification_candidate(), "B93: inbox only");
}

/// A known-empty baseline (`lastKnown: []`) crosses the file into a NEW
/// tracker: the first plan A afterwards is new but not the initial marker —
/// the restored baseline, never a fresh reset, decides.
#[test]
fn a_known_empty_file_makes_the_first_plan_non_initial() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut source = ApprovalTracker::new(TARGET);
    let mut empty = fixture_report();
    with_plans(&mut empty, vec![]);
    assert!(observe(&mut source, &empty, 0).found.is_empty());
    let expected_state = debug_of(&source);
    let keys = source.checkpoint().unwrap();
    assert_eq!(keys, declared_keys(TARGET, "[]"));

    write_first(&path, &keys);
    assert_eq!(read_file(&path), keys, "the reopened bytes");
    let mut tracker = restored(&read_file(&path));
    assert_eq!(
        debug_of(&tracker),
        expected_state,
        "inspect before any comparable read"
    );
    assert_eq!(
        tracker.checkpoint().expect("the re-export"),
        keys,
        "the empty baseline crosses exactly"
    );
    assert_ne!(
        debug_of(&tracker),
        debug_of(&ApprovalTracker::new(TARGET)),
        "known-empty is not the fresh unknown state"
    );

    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    let batch = observe(&mut tracker, &report, 2_000);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, A_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "the baseline was first: {batch:?}");
    assert!(batch.found[0].notification_candidate());
}

/// A known set restored from the file replays without duplicates, keeps
/// every unknown and unkeyable read from touching it (exact keys, immutable
/// source report), and the next real arrival emits only what is new and
/// non-initial.
#[test]
fn a_known_set_replays_without_duplicates_and_unknown_reads_keep_it() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut source = ApprovalTracker::new(TARGET);
    let mut source_report = fixture_report();
    with_plans(&mut source_report, vec![a_plan()]);
    observe(&mut source, &source_report, 0);
    let expected_state = debug_of(&source);
    let keys = source.checkpoint().unwrap();
    assert_eq!(keys, a_keys(TARGET));

    write_first(&path, &keys);
    let mut tracker = restored(&read_file(&path));
    assert_eq!(
        debug_of(&tracker),
        expected_state,
        "inspect before replay could mask a bad restore"
    );
    assert_eq!(tracker.checkpoint().unwrap(), keys);

    // The saved subject replayed emits nothing: no duplicate across restart.
    let mut report = fixture_report();
    with_plans(&mut report, vec![a_plan()]);
    let replay = observe(&mut tracker, &report, 1_000);
    assert!(replay.found.is_empty(), "{replay:?}");

    // Unknown and unkeyable reads retain the known set exactly, and each
    // observed source report stays immutable through the observation.
    with_plans_not_read(&mut report, refusal_seed());
    let refused = observe(&mut tracker, &report, 2_000);
    assert_eq!(
        expect_uncomparable(&refused),
        UncomparableReason::NotRead,
        "{refused:?}"
    );
    assert_eq!(debug_of(&tracker), expected_state);
    assert_eq!(tracker.checkpoint().unwrap(), keys);
    with_plans_not_checked(&mut report);
    let skipped = observe(&mut tracker, &report, 3_000);
    assert_eq!(
        expect_uncomparable(&skipped),
        UncomparableReason::NotChecked,
        "{skipped:?}"
    );
    assert_eq!(debug_of(&tracker), expected_state);
    assert_eq!(tracker.checkpoint().unwrap(), keys);
    let mut unkeyable = a_plan();
    unkeyable.name = None;
    with_plans(&mut report, vec![unkeyable]);
    let before = report.clone();
    let missing = observe(&mut tracker, &report, 4_000);
    assert_eq!(
        expect_uncomparable(&missing),
        UncomparableReason::MissingIdentity,
        "{missing:?}"
    );
    assert_eq!(report, before, "the observed report was never mutated");
    assert_eq!(debug_of(&tracker), expected_state);
    assert_eq!(tracker.checkpoint().unwrap(), keys);
    with_plans(&mut report, vec![a_plan(), a_plan()]);
    let before = report.clone();
    let ambiguous = observe(&mut tracker, &report, 5_000);
    assert_eq!(
        expect_uncomparable(&ambiguous),
        UncomparableReason::AmbiguousIdentity,
        "{ambiguous:?}"
    );
    assert_eq!(report, before, "the observed report was never mutated");
    assert_eq!(debug_of(&tracker), expected_state);
    assert_eq!(
        tracker.checkpoint().expect("the retained export"),
        keys,
        "every unknown read kept the exact known set"
    );

    // The next comparable read emits only B, and B is not initial.
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let batch = observe(&mut tracker, &report, 6_000);
    assert_eq!(subjects(&batch), [(B_NS, B_NAME, B_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "{batch:?}");
}

/// A full restart chain through the actual owned file: A+B saved and
/// re-replayed without duplicates, a known-empty read clears the keys,
/// and A's reappearance is new but non-initial — removal updates the keys
/// only and invents no cleared kind.
#[test]
fn the_restart_chain_saves_replays_clears_and_reappears_without_resets() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    // Build A+B live: A initial, B new, then checkpoint and save.
    let mut tracker = ApprovalTracker::new(TARGET);
    with_plans(&mut report, vec![a_plan()]);
    let first = observe(&mut tracker, &report, 1_000);
    assert_eq!(subjects(&first), [(A_NS, A_NAME, A_MARK)], "{first:?}");
    assert!(first.found[0].initial, "{first:?}");
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    let second = observe(&mut tracker, &report, 2_000);
    assert_eq!(subjects(&second), [(B_NS, B_NAME, B_MARK)], "{second:?}");
    let bytes = tracker.checkpoint().expect("the A+B export");
    let ab_state = debug_of(&tracker);
    assert_eq!(bytes, ab_keys(TARGET), "the canonical A+B bytes");
    write_first(&path, &bytes);
    assert_eq!(read_file(&path), bytes, "the reopened A+B bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // Restart: a NEW tracker, immediately re-exporting the same keys.
    let mut tracker = restored(&read_file(&path));
    assert_eq!(debug_of(&tracker), ab_state);
    assert_eq!(tracker.checkpoint().unwrap(), bytes, "A+B crossed exactly");
    with_plans(&mut report, vec![b_plan(), a_plan()]);
    let replay = observe(&mut tracker, &report, 3_000);
    assert!(replay.found.is_empty(), "no dup across restart: {replay:?}");

    // The plans were garbage-collected: known-empty, keys only, nothing
    // emitted, no cleared kind anywhere.
    with_plans(&mut report, vec![]);
    let cleared = observe(&mut tracker, &report, 4_000);
    assert!(cleared.found.is_empty(), "{cleared:?}");
    let empty_bytes = tracker.checkpoint().expect("the empty export");
    let empty_state = debug_of(&tracker);
    assert_eq!(
        empty_bytes,
        declared_keys(TARGET, "[]"),
        "removal updates the keys only"
    );
    rewrite(&path, &empty_bytes);
    assert_eq!(read_file(&path), empty_bytes, "the reopened empty bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the atomic rewrite keeps 0600");

    // Restart on the empty baseline: A's reappearance is new, not initial.
    let mut tracker = restored(&read_file(&path));
    assert_eq!(debug_of(&tracker), empty_state);
    assert_eq!(tracker.checkpoint().unwrap(), empty_bytes);
    with_plans(&mut report, vec![a_plan()]);
    let again = observe(&mut tracker, &report, 5_000);
    assert_eq!(subjects(&again), [(A_NS, A_NAME, A_MARK)], "{again:?}");
    assert!(!again.found[0].initial, "{again:?}");
}

/// The creation mark is opaque and never parsed: a changed mark at the same
/// namespace/name is a distinct subject emitted verbatim, and an arbitrary
/// nonempty mark crosses the file with its raw spelling preserved.
#[test]
fn a_changed_creation_mark_is_distinct_and_raw_marks_stay_opaque() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let keys = a_keys(TARGET);
    write_first(&path, &keys);
    let mut tracker = restored(&read_file(&path));

    // Same namespace/name, new mark: a new subject, the raw mark verbatim.
    let mut report = fixture_report();
    with_plans(&mut report, vec![plan(A_NS, A_NAME, B_MARK, None)]);
    let batch = observe(&mut tracker, &report, 1_000);
    assert_eq!(subjects(&batch), [(A_NS, A_NAME, B_MARK)], "{batch:?}");
    assert!(!batch.found[0].initial, "{batch:?}");
    assert_eq!(batch.found[0].created, B_MARK, "the raw mark, verbatim");

    // An arbitrary nonempty mark is accepted and preserved byte for byte.
    let opaque = "  day 4097 of the rewrite (opaque, not an RFC 3339 date)  ";
    let raw = declared_keys(TARGET, &format!("[{}]", row(A_NS, A_NAME, opaque)));
    let fresh = restored(&raw);
    let raw_state = debug_of(&fresh);
    rewrite(&path, &fresh.checkpoint().unwrap());
    let mut fresh = restored(&read_file(&path));
    assert_eq!(
        debug_of(&fresh),
        raw_state,
        "opaque spelling actually crosses the file"
    );
    assert_eq!(
        fresh.checkpoint().expect("the raw re-export"),
        raw,
        "the raw spelling is preserved, never parsed or trimmed"
    );
    let mut report = fixture_report();
    with_plans(&mut report, vec![plan(A_NS, A_NAME, opaque, None)]);
    let batch = observe(&mut fresh, &report, 2_000);
    assert!(
        batch.found.is_empty(),
        "the same raw mark replays: {batch:?}"
    );
}

/// Instances share nothing: a file's keys restore into one tracker without
/// moving a second tracker for the same target, and a foreign target is
/// refused as its own structured error, fresh or holding.
#[test]
fn trackers_and_targets_are_isolated_with_no_shared_state() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let keys = a_keys(TARGET);
    write_first(&path, &keys);

    let holder = restored(&read_file(&path));
    assert_eq!(
        holder.checkpoint().expect("the holder export"),
        keys,
        "the file's keys restored into the holder"
    );
    let bystander = ApprovalTracker::new(TARGET);
    assert_eq!(
        bystander.checkpoint().expect("the bystander export"),
        fresh_keys(TARGET),
        "the second tracker knew nothing"
    );

    // A foreign target refuses the same file bytes, fresh and holding.
    let foreign = a_keys("another-cluster");
    let mut fresh = ApprovalTracker::new(TARGET);
    assert_eq!(
        fresh.restore_checkpoint(&foreign),
        Err(ApprovalCheckpointError::TargetMismatch),
        "foreign keys on a fresh tracker"
    );
    assert_eq!(
        debug_of(&fresh),
        debug_of(&ApprovalTracker::new(TARGET)),
        "the foreign refusal changed nothing"
    );
    let mut other = ApprovalTracker::new("another-cluster");
    other
        .restore_checkpoint(&foreign)
        .expect("its own keys restore on its own target");
    reject_unchanged(
        &mut other,
        &keys,
        ApprovalCheckpointError::TargetMismatch,
        "the fixture-prod keys answer for another target",
    );
}

/// Malformed, mistyped, missing, duplicated, unknown and empty bytes — each
/// root key and each row key one at a time, the nullable key's missing form
/// included — are structured errors that leave the holding tracker's full
/// state and export bytes exactly as they were, and no error debug output
/// ever repeats the seeded words.
#[test]
fn malformed_and_strict_schema_bytes_fail_closed_and_change_nothing() {
    let mut report = fixture_report();
    let mut tracker = ApprovalTracker::new(TARGET);
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1_000);
    let bytes = tracker.checkpoint().expect("the valid export");
    let state = debug_of(&tracker);

    // Each of the three root keys dropped, each body spelled out in full:
    // even the nullable `lastKnown` is required — `missing` is never `null`.
    let missing: &[(&str, &str)] = &[
        (
            "version",
            r#"{"target":"fixture-prod","lastKnown":[{"namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z"}]}"#,
        ),
        (
            "target",
            r#"{"version":1,"lastKnown":[{"namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z"}]}"#,
        ),
        ("lastKnown", r#"{"version":1,"target":"fixture-prod"}"#),
    ];
    let mut matrix: Vec<(String, Vec<u8>, ApprovalCheckpointError)> = Vec::new();
    for (key, raw) in missing {
        matrix.push((
            format!("missing {key}"),
            raw.as_bytes().to_vec(),
            ApprovalCheckpointError::InvalidEncoding,
        ));
    }
    // Simple malformed shapes.
    for (why, raw) in [
        ("empty", Vec::new()),
        ("not json", b"not json at all".to_vec()),
        ("bad utf8", vec![0xFF_u8, 0xFE, b'{', b'}']),
        (
            "truncated",
            br#"{"version":1,"target":"fixture-prod","lastKno"#.to_vec(),
        ),
        ("array body", b"[]".to_vec()),
        ("empty object", b"{}".to_vec()),
    ] {
        matrix.push((
            why.to_string(),
            raw,
            ApprovalCheckpointError::InvalidEncoding,
        ));
    }
    // Null where null is not allowed.
    let nulled: &[(&str, &str)] = &[
        (
            "version",
            r#"{"version":null,"target":"fixture-prod","lastKnown":null}"#,
        ),
        ("target", r#"{"version":1,"target":null,"lastKnown":null}"#),
    ];
    for (key, raw) in nulled {
        matrix.push((
            format!("null {key}"),
            raw.as_bytes().to_vec(),
            ApprovalCheckpointError::InvalidEncoding,
        ));
    }
    // Wrong types, unknown and duplicate fields, one row key at a time.
    let mut typed: Vec<(String, Vec<u8>)> = vec![
        (
            "version as string".to_string(),
            br#"{"version":"1","target":"fixture-prod","lastKnown":null}"#.to_vec(),
        ),
        (
            "version negative".to_string(),
            br#"{"version":-1,"target":"fixture-prod","lastKnown":null}"#.to_vec(),
        ),
        (
            "version overflow".to_string(),
            br#"{"version":300,"target":"fixture-prod","lastKnown":null}"#.to_vec(),
        ),
        (
            "target as number".to_string(),
            br#"{"version":1,"target":7,"lastKnown":null}"#.to_vec(),
        ),
        (
            "lastKnown as number".to_string(),
            br#"{"version":1,"target":"fixture-prod","lastKnown":5}"#.to_vec(),
        ),
        (
            "lastKnown as string".to_string(),
            br#"{"version":1,"target":"fixture-prod","lastKnown":"[]"}"#.to_vec(),
        ),
        (
            "lastKnown as object".to_string(),
            br#"{"version":1,"target":"fixture-prod","lastKnown":{}}"#.to_vec(),
        ),
        (
            "extra root field".to_string(),
            br#"{"version":1,"target":"fixture-prod","lastKnown":null,"extra":1}"#.to_vec(),
        ),
        (
            "duplicate root field".to_string(),
            br#"{"version":1,"version":1,"target":"fixture-prod","lastKnown":null}"#.to_vec(),
        ),
        ("row as number".to_string(), declared_keys(TARGET, "[1]")),
        (
            "row as string".to_string(),
            declared_keys(TARGET, r#"["shop"]"#),
        ),
        (
            "row missing namespace".to_string(),
            declared_keys(
                TARGET,
                r#"[{"name":"shop-1","created":"2026-10-01T09:00:00Z"}]"#,
            ),
        ),
        (
            "row missing name".to_string(),
            declared_keys(
                TARGET,
                r#"[{"namespace":"shop","created":"2026-10-01T09:00:00Z"}]"#,
            ),
        ),
        (
            "row missing created".to_string(),
            declared_keys(TARGET, r#"[{"namespace":"shop","name":"shop-1"}]"#),
        ),
        (
            "row extra field".to_string(),
            declared_keys(
                TARGET,
                r#"[{"namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z","classification":"destructive"}]"#,
            ),
        ),
        (
            "row duplicate field".to_string(),
            declared_keys(
                TARGET,
                r#"[{"namespace":"shop","namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z"}]"#,
            ),
        ),
        (
            "row name as number".to_string(),
            declared_keys(
                TARGET,
                r#"[{"namespace":"shop","name":7,"created":"2026-10-01T09:00:00Z"}]"#,
            ),
        ),
        (
            "row created null".to_string(),
            declared_keys(
                TARGET,
                r#"[{"namespace":"shop","name":"shop-1","created":null}]"#,
            ),
        ),
    ];
    for (why, fields) in [
        (
            "namespace null",
            r#"{"namespace":null,"name":"shop-1","created":"opaque"}"#,
        ),
        (
            "namespace number",
            r#"{"namespace":7,"name":"shop-1","created":"opaque"}"#,
        ),
        (
            "name null",
            r#"{"namespace":"shop","name":null,"created":"opaque"}"#,
        ),
        (
            "name array",
            r#"{"namespace":"shop","name":[],"created":"opaque"}"#,
        ),
        (
            "created number",
            r#"{"namespace":"shop","name":"shop-1","created":7}"#,
        ),
        (
            "created boolean",
            r#"{"namespace":"shop","name":"shop-1","created":true}"#,
        ),
        (
            "duplicate name",
            r#"{"namespace":"shop","name":"shop-1","name":"shop-1","created":"opaque"}"#,
        ),
        (
            "duplicate created",
            r#"{"namespace":"shop","name":"shop-1","created":"opaque","created":"opaque"}"#,
        ),
    ] {
        typed.push((
            why.to_string(),
            declared_keys(TARGET, &format!("[{fields}]")),
        ));
    }
    for (why, raw) in typed {
        matrix.push((why, raw, ApprovalCheckpointError::InvalidEncoding));
    }
    // Unknown versions out of the codec's range.
    for version in ["0", "2", "255"] {
        matrix.push((
            format!("version {version}"),
            format!(r#"{{"version":{version},"target":"fixture-prod","lastKnown":null}}"#)
                .into_bytes(),
            ApprovalCheckpointError::UnsupportedVersion,
        ));
    }
    // Empty identity pieces: the tracker's own write guard makes them
    // unreachable, so the keys describe an impossible state.
    for (why, ns, name) in [("empty namespace", "", A_NAME), ("empty name", A_NS, "")] {
        matrix.push((
            why.to_string(),
            declared_keys(TARGET, &format!("[{}]", row(ns, name, A_MARK))),
            ApprovalCheckpointError::InvalidState,
        ));
    }
    matrix.push((
        "empty created".to_string(),
        declared_keys(TARGET, &format!("[{}]", row(A_NS, A_NAME, ""))),
        ApprovalCheckpointError::InvalidState,
    ));
    // Duplicate complete triples: refused, never Set-deduped away.
    matrix.push((
        "duplicate triples".to_string(),
        declared_keys(TARGET, &format!("[{a},{a}]", a = row(A_NS, A_NAME, A_MARK))),
        ApprovalCheckpointError::InvalidState,
    ));

    for (why, raw, err) in matrix {
        assert_eq!(
            tracker.restore_checkpoint(&raw),
            Err(err),
            "{why} must fail closed"
        );
        assert_eq!(debug_of(&tracker), state, "{why} must not move the state");
        assert_eq!(
            tracker.checkpoint().expect("the export after a refusal"),
            bytes,
            "{why} must not move the export bytes"
        );
    }

    // Seeded words ride in the malformed input, never in the error's debug.
    let seeded =
        format!(r#"{{"version":1,"note":"{SEED}","target":"fixture-prod","lastKnown":null}}"#)
            .into_bytes();
    let err = tracker
        .restore_checkpoint(&seeded)
        .expect_err("the unknown field must fail");
    let shown = format!("{err:?} {err:#?}");
    assert!(
        !shown.contains(SEED) && !shown.contains(TOKEN_SEED) && !shown.contains(KUBECONFIG_SEED),
        "the error echoed the seeded words: {shown}"
    );
    assert_eq!(
        debug_of(&tracker),
        state,
        "the seeded refusal changed nothing"
    );
    let payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let named = serde_json::to_string(&payload).unwrap();
    let seeded_name =
        format!(r#"{{"version":1,"target":"{TARGET}","lastKnown":null,{named}:0}}"#).into_bytes();
    let seeded_row_name = declared_keys(
        TARGET,
        &format!(r#"[{{"namespace":"shop","name":"shop-1","created":"opaque",{named}:0}}]"#),
    );
    let seeded_type =
        format!(r#"{{"version":{named},"target":"{TARGET}","lastKnown":null}}"#).into_bytes();
    for input in [seeded_name, seeded_row_name, seeded_type] {
        let err = tracker.restore_checkpoint(&input).unwrap_err();
        assert_eq!(err, ApprovalCheckpointError::InvalidEncoding);
        for sentinel in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
            assert!(!format!("{err:?}").contains(sentinel));
        }
        assert_eq!(debug_of(&tracker), state);
        assert_eq!(tracker.checkpoint().unwrap(), bytes);
    }
}

/// Required named root keys cannot be replaced by a positional sequence.
#[test]
fn positional_root_array_is_not_a_named_checkpoint() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let bytes = format!(r#"[1,"{TARGET}",{}]"#, a_rows()).into_bytes();
    reject_unchanged(
        &mut tracker,
        &bytes,
        ApprovalCheckpointError::InvalidEncoding,
        "a complete positional root is not a named V1 object",
    );
}

/// Required named subject fields cannot be replaced by a positional row.
#[test]
fn positional_subject_array_is_not_an_object_row() {
    let mut tracker = ApprovalTracker::new(TARGET);
    let bytes = declared_keys(TARGET, &format!(r#"[["{A_NS}","{A_NAME}","{A_MARK}"]]"#));
    reject_unchanged(
        &mut tracker,
        &bytes,
        ApprovalCheckpointError::InvalidEncoding,
        "a complete positional subject is not an object row",
    );
}

/// Row order and JSON spacing are not identity: the same decoded set is
/// accepted however its rows are reversed or its keys spaced out, and an
/// idempotent re-restore moves no canonical byte.
#[test]
fn row_order_and_json_spacing_are_not_identity() {
    let mut tracker = restored(&ab_keys(TARGET));
    let canonical = tracker.checkpoint().expect("the canonical export");
    assert_eq!(canonical, ab_keys(TARGET), "A before B, canonically");

    // The identical set, rows reversed.
    let reversed = declared_keys(
        TARGET,
        &format!(
            "[{},{}]",
            row(B_NS, B_NAME, B_MARK),
            row(A_NS, A_NAME, A_MARK)
        ),
    );
    assert_eq!(
        tracker.restore_checkpoint(&reversed),
        Ok(()),
        "the same decoded set, reversed"
    );
    // The identical set, reordered and spaced.
    let spaced = r#"
        { "lastKnown" : [ { "created" : "2026-10-01T09:00:00Z" ,
                            "name" : "shop-1" ,
                            "namespace" : "shop" } ,
                          { "created" : "2026-11-01T09:00:00Z" ,
                            "name" : "shop-2" ,
                            "namespace" : "shop" } ] ,
          "target" : "fixture-prod" ,
          "version" : 1 }
    "#
    .as_bytes()
    .to_vec();
    assert_eq!(
        tracker.restore_checkpoint(&spaced),
        Ok(()),
        "the same decoded values, reordered and spaced"
    );
    assert_eq!(
        tracker
            .checkpoint()
            .expect("the export after the idempotent restores"),
        canonical,
        "an idempotent restore moves no key"
    );
}

/// A tracker already holding a known set refuses every different decoded
/// set — the `null` reset, the empty reset, an older, newer or changed set —
/// while a fresh tracker adopts even the known-empty baseline.
#[test]
fn nonfresh_resets_and_different_sets_are_refused_but_fresh_adopts_empty() {
    let mut report = fixture_report();
    let mut tracker = ApprovalTracker::new(TARGET);
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut tracker, &report, 1_000);

    reject_unchanged(
        &mut tracker,
        &fresh_keys(TARGET),
        ApprovalCheckpointError::InvalidState,
        "a live tracker never rolls back to the null reset",
    );
    reject_unchanged(
        &mut tracker,
        &declared_keys(TARGET, "[]"),
        ApprovalCheckpointError::InvalidState,
        "a live tracker is never emptied by a restore",
    );
    reject_unchanged(
        &mut tracker,
        &ab_keys(TARGET),
        ApprovalCheckpointError::InvalidState,
        "a newer set is not a bootstrap either",
    );
    reject_unchanged(
        &mut tracker,
        &declared_keys(TARGET, &format!("[{}]", row(B_NS, B_NAME, B_MARK))),
        ApprovalCheckpointError::InvalidState,
        "a different set is refused",
    );
    reject_unchanged(
        &mut tracker,
        &declared_keys(TARGET, &format!("[{}]", row(A_NS, A_NAME, B_MARK))),
        ApprovalCheckpointError::InvalidState,
        "a changed creation mark at the same namespace/name is refused",
    );
    // The identical set back is the one idempotent acceptance.
    assert_eq!(
        tracker.restore_checkpoint(&a_keys(TARGET)),
        Ok(()),
        "the identical decoded set"
    );

    // A fresh tracker adopts the known-empty baseline as its own.
    let mut fresh = ApprovalTracker::new(TARGET);
    assert_eq!(
        fresh.restore_checkpoint(&declared_keys(TARGET, "[]")),
        Ok(()),
        "a fresh tracker may adopt a valid empty history"
    );
    reject_unchanged(
        &mut fresh,
        &fresh_keys(TARGET),
        ApprovalCheckpointError::InvalidState,
        "known-empty is nonfresh too; null cannot reset the initial marker",
    );
    reject_unchanged(
        &mut fresh,
        &a_keys(TARGET),
        ApprovalCheckpointError::InvalidState,
        "known-empty cannot hotload a different set",
    );
}

/// The event time is exactly the caller's `found_at` — `0` and `u64::MAX`
/// included — and a changed classification is ephemeral: it emits nothing
/// and never reaches the checkpoint bytes.
#[test]
fn found_at_extremes_ride_exactly_and_classification_is_not_a_key() {
    let mut report = fixture_report();
    with_plans(
        &mut report,
        vec![plan(A_NS, A_NAME, A_MARK, Some("destructive"))],
    );

    for found_at in [0_u64, u64::MAX] {
        let mut tracker = restored(&fresh_keys(TARGET));
        let batch = observe(&mut tracker, &report, found_at);
        assert_eq!(batch.found.len(), 1, "{batch:?}");
        assert_eq!(batch.found[0].found_at, found_at, "typed: {found_at}");
    }

    let mut tracker = restored(&fresh_keys(TARGET));
    let first = observe(&mut tracker, &report, 1_000);
    assert_eq!(
        first.found[0].classification.as_deref(),
        Some("destructive"),
        "the fact carries it verbatim, once"
    );
    let bytes = tracker.checkpoint().expect("the holding export");
    assert!(
        !String::from_utf8_lossy(&bytes).contains("destructive"),
        "the classification never reaches the bytes: {}",
        String::from_utf8_lossy(&bytes)
    );

    // Only the classification changed: no event, no key movement.
    with_plans(
        &mut report,
        vec![plan(A_NS, A_NAME, A_MARK, Some("routine"))],
    );
    let reclassified = observe(&mut tracker, &report, 2_000);
    assert!(reclassified.found.is_empty(), "{reclassified:?}");
    assert_eq!(
        tracker.checkpoint().expect("the export after the change"),
        bytes,
        "a classification change moves no key"
    );
}

/// The saved keys stay finite and safe: a tracker fed seeded classifications
/// and seeded refusal diagnostics saves the three identity keys only — no
/// seed word anywhere in the reopened file or its decoded strings — and the
/// exact root and row key sets are pinned.
#[test]
fn saved_bytes_carry_only_identity_keys_never_seeded_words() {
    let dir = owned_dir();
    let path = fixture_path(&dir);

    // Precondition: the sentinels really ride the seeded classification.
    let seeded_classification = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let mut report = fixture_report();
    with_plans(
        &mut report,
        vec![plan(A_NS, A_NAME, A_MARK, Some(&seeded_classification))],
    );
    let mut tracker = ApprovalTracker::new(TARGET);
    let fact = observe(&mut tracker, &report, 1_000).found.remove(0);
    assert!(
        fact.classification.as_deref() == Some(seeded_classification.as_str()),
        "the ephemeral fact carries the seeded classification verbatim"
    );

    // Precondition, on the real fields: every UiError field and the map
    // key carry the sentinels (serde's JSON view, so no Debug escaping).
    let diagnostic = seeded_error(SEED);
    for part in [
        diagnostic.code.as_deref(),
        Some(diagnostic.message.as_str()),
        diagnostic.help.as_deref(),
        diagnostic.causes.first().map(String::as_str),
    ] {
        let part = part.expect("the declared field");
        assert!(part.contains(SEED) && part.contains(TOKEN_SEED) && part.contains(KUBECONFIG_SEED));
    }
    let fields = serde_json::to_value(&diagnostic).expect("the declared diagnostic");
    let fields = fields["fields"].as_object().expect("the map");
    let (field_key, field_value) = fields.iter().next().expect("one seeded map entry");
    assert!(
        field_key.contains(TOKEN_SEED)
            && field_key.contains(KUBECONFIG_SEED)
            && field_value.as_str().unwrap().contains(TOKEN_SEED)
            && field_value.as_str().unwrap().contains(KUBECONFIG_SEED)
    );

    let bytes = tracker.checkpoint().expect("the holding export");
    write_first(&path, &bytes);
    let disk = read_file(&path);
    assert_eq!(disk, bytes, "the assertion uses reopened file bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the saved file is owner-only");

    // Restart on the file, then confront the restored tracker with the
    // seeded refusal: nothing may enter the state or the bytes.
    let mut tracker = restored(&disk);
    let before = debug_of(&tracker);
    with_plans_not_read(&mut report, diagnostic);
    let refused = observe(&mut tracker, &report, 2_000);
    assert_eq!(
        expect_uncomparable(&refused),
        UncomparableReason::NotRead,
        "{refused:?}"
    );
    assert_eq!(
        debug_of(&tracker),
        before,
        "the seeded refusal moved nothing"
    );
    let current = tracker.checkpoint().unwrap();
    assert_eq!(current, bytes);
    rewrite(&path, &current);
    let after_unknown = read_file(&path);
    let loaded = restored(&after_unknown);
    assert_eq!(debug_of(&loaded), before, "saved AFTER the seeded unknown");
    assert_eq!(loaded.checkpoint().unwrap(), current);

    // The reopened bytes: no sentinel raw, none in any decoded string.
    let shown = String::from_utf8(after_unknown).expect("the keys are UTF-8 JSON");
    for sentinel in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
        assert!(
            !shown.contains(sentinel),
            "saved keys leaked diagnostics: {shown}"
        );
    }
    let json: serde_json::Value = serde_json::from_str(&shown).expect("the decoded JSON");
    no_seeded_json_strings(&json);
    let mut names: Vec<_> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["lastKnown", "target", "version"], "the root keys");
    let rows = json["lastKnown"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{json:?}");
    let mut row_names: Vec<_> = rows[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    row_names.sort_unstable();
    assert_eq!(row_names, ["created", "name", "namespace"], "the row keys");

    // The exporting tracker and its report stayed untouched throughout.
    let report_text = format!("{report:?}");
    let twin = restored(&tracker.checkpoint().unwrap());
    assert_eq!(
        twin.checkpoint().expect("the restored tracker's export"),
        tracker.checkpoint().expect("the holding export"),
        "the restored tracker agrees with the source"
    );
    assert_eq!(debug_of(&tracker), before, "the exporting tracker moved");
    assert_eq!(format!("{report:?}"), report_text, "the report moved");
}

/// One export feeds many restores: every fresh instance restores to the
/// same full state and re-exports byte-identically, and none of them moves
/// the source tracker's own bytes.
#[test]
fn one_export_feeds_many_restores_byte_identically() {
    let mut report = fixture_report();
    let mut source = ApprovalTracker::new(TARGET);
    with_plans(&mut report, vec![a_plan()]);
    observe(&mut source, &report, 1_000);
    with_plans(&mut report, vec![a_plan(), b_plan()]);
    observe(&mut source, &report, 2_000);
    let bytes = source.checkpoint().expect("the A+B export");
    let state = debug_of(&source);

    for _ in 0..3 {
        let twin = restored(&bytes);
        assert_eq!(debug_of(&twin), state, "every restore is exact");
        assert_eq!(
            twin.checkpoint().expect("the re-export"),
            bytes,
            "every re-export is byte-identical"
        );
    }
    assert_eq!(
        source.checkpoint().expect("the source export"),
        bytes,
        "exporting moved nothing"
    );
}
