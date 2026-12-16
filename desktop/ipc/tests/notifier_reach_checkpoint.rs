// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The reach checkpoint leaf (WI-727), pinned from outside the app crate like
//! [`notifier_reach`]: the private child codec of [`reach::ReachTracker`] —
//! auto-loaded through the same `#[path]` harness — exports and restores the
//! tracker's exactly five state fields as a versioned, key-only V1 format,
//! and this file drives the real finite state machine through actual owned
//! fixture files under the git-ignored `desktop/target`.
//!
//! Pinned rules: every reachable five-field state round-trips exactly — the
//! latched offline with a pending-first `false` included, both
//! [`NoClusterWhy`]s as distinct safe keys, `0`/`u64::MAX` stamps, and the
//! counter at [`u64::MAX`] — while unknown, missing, mistyped, duplicated,
//! extra or invariant-breaking bytes fail closed with a structured error that
//! leaves the old state and export bytes untouched. A restore loads valid
//! keys into a fresh tracker, or accepts only the identically decoded values
//! it already holds (bootstrap-only: no rollback, not even at the same
//! counter); the target must match before any commit; nothing but safe
//! classes and counts ever reaches the bytes; and a restart between two
//! flaps through a real owned file replays no duplicate fact.

use std::collections::BTreeMap;
use std::path::Path;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::StatusReport;
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;

use inputs::{project_reading, ReachKind};
use reach::{ReachCheckpointError, ReachTracker};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker, a reading and the checkpoint bytes all agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// A distinctive diagnostic seed a real [`UiError`] payload would carry; the
/// saved checkpoint keys must never repeat it, and neither may a schema
/// error's debug output.
const SEED: &str = "confidential-seed-727-unreachable-words";
/// Synthetic token-shaped and kubeconfig-shaped sentinels, not credentials.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTcyNy1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
const KUBECONFIG_SEED: &str = "apiVersion: v1\nkind: Config\nusers:\n- name: wi727-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean). The report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic with the given seed words, declared input.
fn seeded_error(seed: &str) -> UiError {
    let payload = format!("{seed}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    UiError {
        code: Some(payload.clone()),
        message: payload.clone(),
        help: Some(payload.clone()),
        causes: vec![payload.clone()],
        fields: BTreeMap::from([(payload.clone(), payload.into())]),
    }
}

/// Scripted input: the read never answered — a confirmed bad observation.
fn unreachable_reach(seed: &str) -> ClusterReach {
    ClusterReach::Unreachable {
        error: seeded_error(seed),
    }
}

/// Scripted input: a 401 stopped the read — the other bad observation.
fn unauthorized_reach(seed: &str) -> ClusterReach {
    ClusterReach::Unauthorized {
        error: seeded_error(seed),
    }
}

/// Scripted input: nothing to read; `why` is the core's own reason class.
fn no_cluster_reach(why: NoClusterWhy) -> ClusterReach {
    ClusterReach::NoCluster { why }
}

/// Scripted override: set the report's reach to exactly the given class.
fn with_reach(report: &mut StatusReport, reach: ClusterReach) {
    report.reach = reach;
}

/// One actual fixture reading — its reach whatever the caller scripted —
/// projected through the real sampling seam at `checked_at`, handed to the
/// tracker with the caller's exact `found_at`.
fn observe(
    tracker: &mut ReachTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<reach::ReachBatch, reach::ReachError> {
    let reading = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// The batch's offline fact, failing loudly on absence and on any
/// back-online fact riding alongside it.
fn expect_offline(batch: reach::ReachBatch) -> reach::OfflineFact {
    assert!(
        batch.back_online.is_none(),
        "offline rides alone: {batch:?}"
    );
    let fact = batch.offline.expect("an offline fact");
    assert_eq!(fact.kind, InboxKind::Offline, "{fact:?}");
    assert_eq!(fact.target, TARGET, "{fact:?}");
    fact
}

/// The batch's back-online fact, failing loudly on absence and on any
/// offline fact riding alongside it.
fn expect_back_online(batch: reach::ReachBatch) -> reach::BackOnlineFact {
    assert!(
        batch.offline.is_none(),
        "back-online rides alone: {batch:?}"
    );
    let fact = batch.back_online.expect("a back-online fact");
    assert_eq!(fact.kind, InboxKind::BackOnline, "{fact:?}");
    assert_eq!(fact.target, TARGET, "{fact:?}");
    fact
}

/// The batch emitted neither fact, with the reason named in the panic.
fn expect_silent(why: &str, batch: reach::ReachBatch) {
    assert!(
        batch.offline.is_none() && batch.back_online.is_none(),
        "{why} must stay silent: {batch:?}"
    );
}

/// One offline fact from the standard second distinct bad sample at stamp
/// `2_000`, with `occurrences` and `initial` pinned by the caller.
fn confirm_offline(
    tracker: &mut ReachTracker,
    report: &StatusReport,
    occurrences: u64,
    initial: bool,
) -> reach::OfflineFact {
    let fact = expect_offline(observe(tracker, report, 2_000, 2_500).expect("the confirming read"));
    assert_eq!(fact.occurrences, occurrences, "{fact:?}");
    assert_eq!(fact.initial, initial, "{fact:?}");
    fact
}

/// The checkpoint codec's exact fresh-state bytes: the whole private V1
/// format is six required camelCase keys in this order, `null` allowed only
/// where the state is truly absent.
fn fresh_keys(target: &str) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{target}","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}}"#
    )
    .into_bytes()
}

/// Declared checkpoint input, exactly as a caller would hand the codec any
/// byte slice: every key spelled out, no codec help. `last` and `pending`
/// are raw JSON (`"null"`, `"true"`, `"[1000,\"unreachable\"]"`).
fn declared_keys(target: &str, last: &str, pending: &str, offline: bool, count: u64) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{target}","lastObservation":{last},"pendingInitial":{pending},"offlineEmitted":{offline},"occurrences":{count}}}"#
    )
    .into_bytes()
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
        .prefix("wi727-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("reach-keys.json")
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
    cli_core::fsutil::atomic_replace(path, bytes, "wi727-checkpoint", Some(0o600))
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

/// A fresh tracker restored from `bytes` — the exact bootstrap path a real
/// startup takes with its checkpoint file.
fn restored(bytes: &[u8]) -> ReachTracker {
    let mut tracker = ReachTracker::new(TARGET);
    tracker
        .restore_checkpoint(bytes)
        .expect("a valid restore into a fresh tracker");
    tracker
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &ReachTracker) -> String {
    format!("{tracker:?}")
}

/// Every refused replacement must keep every field and canonical byte intact.
fn reject_unchanged(tracker: &mut ReachTracker, bytes: &[u8], why: &str) {
    let state = debug_of(tracker);
    let keys = tracker.checkpoint().expect("valid holding state");
    assert_eq!(
        tracker.restore_checkpoint(bytes),
        Err(ReachCheckpointError::InvalidState),
        "{why}"
    );
    assert_eq!(debug_of(tracker), state, "{why}");
    assert_eq!(tracker.checkpoint().unwrap(), keys, "{why}");
}

/// Check decoded strings as well: JSON escaping must not hide a multiline seed.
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

/// The fresh snapshot restores into a brand-new tracker, and the first bad
/// observation after that restore is still the INITIAL pending one: the
/// same pair replayed never confirms, and the next distinct bad confirms
/// occurrence 1 with `initial` true — the hysteresis crossed the file whole.
#[test]
fn fresh_snapshot_restores_and_the_first_bad_stays_initial_across_the_file() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    // The fresh snapshot is the exact declared V1 shape, and it restores.
    let fresh = ReachTracker::new(TARGET)
        .checkpoint()
        .expect("a fresh export");
    assert_eq!(
        fresh,
        fresh_keys(TARGET),
        "the fresh bytes are the exact keys"
    );
    write_first(&path, &fresh);
    assert_eq!(read_file(&path), fresh, "the reopened bytes");
    let mut tracker = restored(&read_file(&path));
    assert_eq!(
        debug_of(&tracker),
        debug_of(&ReachTracker::new(TARGET)),
        "a fresh restore is a fresh tracker"
    );

    // First bad after the restore: silent, pending, and initial.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the restored tracker's first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    let pending_state = debug_of(&tracker);
    rewrite(
        &path,
        &tracker.checkpoint().expect("the initial-pending export"),
    );
    let mut tracker = restored(&read_file(&path));
    assert_eq!(
        debug_of(&tracker),
        pending_state,
        "pending initial crosses the file"
    );
    expect_silent(
        "the same failed sample replayed",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );

    // The next distinct bad confirms occurrence 1, initial true.
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, true);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
}

/// A known Reached baseline crosses the file too: the restored tracker keeps
/// the pending marker non-initial, so the next confirmed offline says
/// `initial` false — the baseline is never silently reset by a restore.
#[test]
fn a_reached_baseline_across_the_file_keeps_the_next_offline_not_initial() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent(
        "the baseline reached read",
        observe(&mut tracker, &report, 500, 500).expect("a classified read"),
    );
    let bytes = tracker.checkpoint().expect("the baseline export");
    write_first(&path, &bytes);
    let mut tracker = restored(&read_file(&path));

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad after the restored baseline",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    let pending_state = debug_of(&tracker);
    rewrite(
        &path,
        &tracker
            .checkpoint()
            .expect("the non-initial-pending export"),
    );
    let mut tracker = restored(&read_file(&path));
    assert_eq!(debug_of(&tracker), pending_state);
    expect_silent(
        "the pending sample replayed after its own file restore",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, false);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
}

/// A restart between two flaps through the actual owned file — first write
/// via `create_new`, later write via `atomic_replace`, every restore reading
/// the reopened bytes into a NEW tracker — yields occurrences 1, 2, 3, 4
/// with no replayed duplicate anywhere, and the file stays owner-only.
#[test]
fn restart_between_two_flaps_via_the_owned_file_yields_1234_without_a_replay_dup() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    // Flap one: two distinct bads confirm occurrence 1.
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    let bytes = tracker.checkpoint().expect("the flap-one export");
    write_first(&path, &bytes);
    assert_eq!(read_file(&path), bytes, "the reopened flap-one bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // Restart: a NEW tracker, from the reopened file's bytes alone.
    let mut tracker = restored(&read_file(&path));
    // The confirming sample replayed across the restart stays a replay.
    expect_silent(
        "the confirming sample replayed after the restart",
        observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
    );

    // The return confirms occurrence 2 — the latch crossed the file.
    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 3_000, 3_500).expect("the return"));
    assert_eq!(back.occurrences, 2, "{back:?}");

    // Flap two: two fresh bads confirm occurrence 3.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the second flap's first bad",
        observe(&mut tracker, &report, 4_000, 4_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 3, false);
    let bytes = tracker.checkpoint().expect("the flap-two export");
    rewrite(&path, &bytes);
    assert_eq!(read_file(&path), bytes, "the reopened flap-two bytes");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the atomic rewrite keeps 0600");

    // Second restart: the return confirms occurrence 4, and nothing replays.
    let mut tracker = restored(&read_file(&path));
    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 6_000, 6_500).expect("the return"));
    assert_eq!(back.occurrences, 4, "{back:?}");
}

/// The reachable third-distinct-bad state — the offline latch already set
/// with a pending first marker of `false` — round-trips exactly: the
/// restored tracker's full Debug equals the original's, and the very next
/// reached read confirms the return (no state was normalized away).
#[test]
fn the_latched_offline_with_pending_first_false_roundtrips_exactly() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the third distinct bad while already offline",
        observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
    );

    let bytes = tracker.checkpoint().expect("the latched export");
    write_first(&path, &bytes);
    let restored = restored(&read_file(&path));
    assert_eq!(
        debug_of(&restored),
        debug_of(&tracker),
        "every field crossed exactly"
    );

    // The latch survived the restore: the next reached read confirms at 2.
    let mut restored = restored;
    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut restored, &report, 4_000, 4_500).expect("the return"));
    assert_eq!(back.occurrences, 2, "{back:?}");
}

/// All eight reach classes round-trip with both `NoClusterWhy`s as distinct
/// safe keys: each restored tracker's full Debug and export bytes equal the
/// original's, the two whys produce different bytes, and one class's bytes
/// are refused on a tracker already holding the other (`InvalidState`).
#[test]
fn all_eight_classes_roundtrip_with_distinct_no_cluster_whys() {
    let mut report = fixture_report();
    let classes = [
        ClusterReach::Reached,
        no_cluster_reach(NoClusterWhy::NotProvisioned),
        no_cluster_reach(NoClusterWhy::NotCached),
        ClusterReach::StoreRefused {
            error: seeded_error(SEED),
        },
        ClusterReach::ToolMissing {
            error: seeded_error(SEED),
        },
        unreachable_reach(SEED),
        unauthorized_reach(SEED),
        ClusterReach::NotBootstrapped,
        ClusterReach::Failed {
            error: seeded_error(SEED),
        },
    ];
    // Nine scripted observations cover the eight [`ReachKind`] facts: the
    // two `NoCluster` whys ride as separate classes, exactly as core sends.
    let mut bytes = Vec::new();
    let mut trackers = Vec::new();
    for class in classes {
        let mut tracker = ReachTracker::new(TARGET);
        with_reach(&mut report, ClusterReach::Reached);
        expect_silent(
            "the reached baseline",
            observe(&mut tracker, &report, 500, 500).expect("a classified read"),
        );
        with_reach(&mut report, class.clone());
        expect_silent(
            "a class that never confirms by itself",
            observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
        );
        let own = tracker.checkpoint().expect("a per-class export");
        let restored = restored(&own);
        assert_eq!(
            debug_of(&restored),
            debug_of(&tracker),
            "{class:?} crossed exactly"
        );
        assert_eq!(
            restored.checkpoint().expect("the re-export"),
            own,
            "{class:?} re-exports stably"
        );
        for other in &bytes {
            assert_ne!(&own, other, "{class:?} shares another class's bytes");
        }
        bytes.push(own);
        trackers.push(tracker);
    }

    // Distinct classes are distinct states: cross-restore is refused.
    let not_provisioned = trackers[1].checkpoint().expect("the NotProvisioned keys");
    let not_cached = trackers[2].checkpoint().expect("the NotCached keys");
    assert_ne!(
        not_provisioned, not_cached,
        "the two whys are distinct keys"
    );
    let mut holding_not_provisioned = restored(&not_provisioned);
    assert_eq!(
        holding_not_provisioned.restore_checkpoint(&not_cached),
        Err(ReachCheckpointError::InvalidState),
        "NotCached keys on a NotProvisioned tracker"
    );
}

/// Every one of the five non-confirming classes observed while the offline
/// latch is set keeps the latch across the file: after the restore the next
/// reached read confirms the return immediately, with no fresh bad streak.
#[test]
fn unknown_interruptions_keep_the_offline_latch_across_the_file() {
    let classes = [
        no_cluster_reach(NoClusterWhy::NotProvisioned),
        no_cluster_reach(NoClusterWhy::NotCached),
        ClusterReach::StoreRefused {
            error: seeded_error(SEED),
        },
        ClusterReach::ToolMissing {
            error: seeded_error(SEED),
        },
        ClusterReach::NotBootstrapped,
        ClusterReach::Failed {
            error: seeded_error(SEED),
        },
    ];
    for class in classes {
        let dir = owned_dir();
        let path = fixture_path(&dir);
        let mut report = fixture_report();
        let mut tracker = ReachTracker::new(TARGET);
        with_reach(&mut report, unreachable_reach(SEED));
        expect_silent(
            "first bad",
            observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
        );
        with_reach(&mut report, unauthorized_reach(SEED));
        confirm_offline(&mut tracker, &report, 1, true);
        write_first(&path, &tracker.checkpoint().expect("the latched export"));

        let mut tracker = restored(&read_file(&path));
        with_reach(&mut report, class.clone());
        expect_silent(
            "a non-bad class while latched",
            observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
        );
        let unknown_state = debug_of(&tracker);
        rewrite(
            &path,
            &tracker.checkpoint().expect("the latched non-bad export"),
        );
        let mut tracker = restored(&read_file(&path));
        assert_eq!(
            debug_of(&tracker),
            unknown_state,
            "{class:?} crosses the file"
        );
        expect_silent(
            "the stored non-bad sample replayed after restart",
            observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
        );
        with_reach(&mut report, ClusterReach::Reached);
        let back =
            expect_back_online(observe(&mut tracker, &report, 4_000, 4_500).expect("the return"));
        assert_eq!(back.occurrences, 2, "latch lost after {class:?}");
    }
}

/// The observation pair crosses exactly at the clock's extremes: a first
/// bad stamped `0` restores and confirms initial; a pending bad stamped
/// [`u64::MAX`] restores and confirms even when the next stamp goes
/// backwards; and the same stamp with a changed kind is a different state
/// whose keys are refused on the other's tracker.
#[test]
fn pair_extremes_and_changed_kinds_roundtrip_exactly() {
    let mut report = fixture_report();

    // A first bad at stamp 0, restored from declared keys, confirms initial.
    let mut tracker = restored(&declared_keys(
        TARGET,
        "[0,\"unreachable\"]",
        "true",
        false,
        0,
    ));
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, true);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");

    // A pending bad at u64::MAX restores and confirms at a backwards stamp.
    let mut tracker = restored(&declared_keys(
        TARGET,
        "[18446744073709551615,\"unauthorized\"]",
        "false",
        false,
        0,
    ));
    with_reach(&mut report, unreachable_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, false);
    assert_eq!(fact.source, ReachKind::Unreachable, "{fact:?}");

    // Same stamp, changed kind: distinct keys, distinct states.
    let at_zero_unreachable = declared_keys(TARGET, "[5000,\"unreachable\"]", "false", false, 0);
    let at_zero_unauthorized = declared_keys(TARGET, "[5000,\"unauthorized\"]", "false", false, 0);
    assert_ne!(
        at_zero_unreachable, at_zero_unauthorized,
        "the kind is part of the keys"
    );
    let mut holding = restored(&at_zero_unreachable);
    assert_eq!(
        holding.restore_checkpoint(&at_zero_unauthorized),
        Err(ReachCheckpointError::InvalidState),
        "the changed kind is a different state at the same stamp"
    );
    assert_eq!(
        restored(&at_zero_unauthorized)
            .checkpoint()
            .expect("a re-export"),
        at_zero_unauthorized,
        "the changed kind's own keys restore exactly"
    );
}

/// A restore emits no fact and advances nothing: it returns `Ok(())` alone,
/// the export bytes are stable, and the restored last pair replays silently
/// — a restart never repeats a transition (B91's counter, never re-emitted).
#[test]
fn restore_emits_no_events_and_leaves_the_counter_untouched() {
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    let bytes = tracker.checkpoint().expect("the latched export");

    let mut tracker = restored(&bytes);
    assert_eq!(
        tracker.checkpoint().expect("the stable re-export"),
        bytes,
        "the restore moved no key"
    );
    expect_silent(
        "the restored last pair replayed",
        observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
    );
    assert_eq!(
        tracker.checkpoint().expect("the replay leaves no trace"),
        bytes,
        "a replay neither emits nor counts"
    );
}

/// V1 class keys are JSON strings, not serde's alternate externally tagged
/// enum-object representation. Wrong input shape must not create a baseline.
#[test]
fn safe_class_keys_must_be_json_strings_not_enum_objects() {
    let mut tracker = ReachTracker::new(TARGET);
    let before = debug_of(&tracker);
    let bytes = declared_keys(TARGET, "[1000,{\"unreachable\":null}]", "true", false, 0);
    assert_eq!(
        tracker.restore_checkpoint(&bytes),
        Err(ReachCheckpointError::InvalidEncoding),
        "a class key must be a string, not an enum object"
    );
    assert_eq!(debug_of(&tracker), before);
}

/// Malformed, mistyped, unknown-field, duplicate-field and missing-field
/// bytes — each of the six keys, `null` only where it is not allowed — are
/// structured errors that leave the holding tracker's full state and export
/// bytes exactly as they were; a foreign target is its own variant; and no
/// error debug output ever repeats the seeded words.
#[test]
fn malformed_and_strict_schema_bytes_fail_closed_and_change_nothing() {
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    let bytes = tracker.checkpoint().expect("the valid export");
    let state = debug_of(&tracker);

    // Every key dropped one at a time, each body spelled out in full: even
    // the nullable keys are required — `missing` is never `null`.
    let missing: &[(&str, &str)] = &[
        (
            "version",
            r#"{"target":"fixture-prod","lastObservation":[2000,"unauthorized"],"pendingInitial":null,"offlineEmitted":true,"occurrences":1}"#,
        ),
        (
            "target",
            r#"{"version":1,"lastObservation":[2000,"unauthorized"],"pendingInitial":null,"offlineEmitted":true,"occurrences":1}"#,
        ),
        (
            "lastObservation",
            r#"{"version":1,"target":"fixture-prod","pendingInitial":null,"offlineEmitted":true,"occurrences":1}"#,
        ),
        (
            "pendingInitial",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,"unauthorized"],"offlineEmitted":true,"occurrences":1}"#,
        ),
        (
            "offlineEmitted",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,"unauthorized"],"pendingInitial":null,"occurrences":1}"#,
        ),
        (
            "occurrences",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,"unauthorized"],"pendingInitial":null,"offlineEmitted":true}"#,
        ),
    ];
    let mut matrix: Vec<(String, Vec<u8>, ReachCheckpointError)> = Vec::new();
    for (key, raw) in missing {
        matrix.push((
            format!("missing {key}"),
            raw.as_bytes().to_vec(),
            ReachCheckpointError::InvalidEncoding,
        ));
    }
    // Simple malformed shapes.
    for (why, raw) in [
        ("empty", Vec::new()),
        ("not json", b"not json at all".to_vec()),
        ("bad utf8", vec![0xFF_u8, 0xFE, b'{', b'}']),
        (
            "truncated",
            br#"{"version":1,"target":"fixture-prod","lastObje"#.to_vec(),
        ),
        ("array body", b"[]".to_vec()),
        ("empty object", b"{}".to_vec()),
    ] {
        matrix.push((why.to_string(), raw, ReachCheckpointError::InvalidEncoding));
    }
    // Null where null is not allowed.
    let nulled: &[(&str, &str)] = &[
        (
            "version",
            r#"{"version":null,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
        ),
        (
            "target",
            r#"{"version":1,"target":null,"lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
        ),
        (
            "offlineEmitted",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":null,"occurrences":0}"#,
        ),
        (
            "occurrences",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":null}"#,
        ),
    ];
    for (key, raw) in nulled {
        matrix.push((
            format!("null {key}"),
            raw.as_bytes().to_vec(),
            ReachCheckpointError::InvalidEncoding,
        ));
    }
    // Wrong types and unknown tags.
    let typed: &[(&str, &str, ReachCheckpointError)] = &[
        (
            "version as string",
            r#"{"version":"1","target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "version negative",
            r#"{"version":-1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "target as number",
            r#"{"version":1,"target":7,"lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "offline as string",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":"true","occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "occurrences negative",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":-1}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "occurrences as string",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":"1"}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "pair one element",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000],"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "pair three elements",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,"unauthorized",9],"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "pair stamp as string",
            r#"{"version":1,"target":"fixture-prod","lastObservation":["2000","unauthorized"],"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "pair kind as bool",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,true],"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "pair as string",
            r#"{"version":1,"target":"fixture-prod","lastObservation":"unreachable","pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "unknown class tag",
            r#"{"version":1,"target":"fixture-prod","lastObservation":[2000,"mystery_class"],"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "extra field",
            r#"{"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0,"extra":1}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
        (
            "duplicate field",
            r#"{"version":1,"version":1,"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}"#,
            ReachCheckpointError::InvalidEncoding,
        ),
    ];
    for (why, raw, err) in typed {
        matrix.push(((*why).to_string(), raw.as_bytes().to_vec(), *err));
    }
    // Unknown versions.
    for version in ["2", "0", "255"] {
        matrix.push((
            format!("version {version}"),
            format!(r#"{{"version":{version},"target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}}"#).into_bytes(),
            ReachCheckpointError::UnsupportedVersion,
        ));
    }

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

    // A foreign target is its own structured error, fresh or not.
    let mut fresh = ReachTracker::new(TARGET);
    assert_eq!(
        fresh.restore_checkpoint(&fresh_keys("another-cluster")),
        Err(ReachCheckpointError::TargetMismatch),
        "foreign keys on a fresh tracker"
    );
    assert_eq!(
        tracker.restore_checkpoint(&fresh_keys("another-cluster")),
        Err(ReachCheckpointError::TargetMismatch),
        "foreign keys on a holding tracker"
    );
    assert_eq!(
        debug_of(&tracker),
        state,
        "the foreign refusal changed nothing"
    );

    // Seeded words ride in the malformed input, never in the error's debug.
    let seeded = format!(r#"{{"version":1,"note":"{SEED}","target":"fixture-prod","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}}"#).into_bytes();
    let err = tracker
        .restore_checkpoint(&seeded)
        .expect_err("the unknown field must fail");
    let shown = format!("{err:?} {err:#?}");
    assert!(
        !shown.contains(SEED),
        "the error echoed the seeded words: {shown}"
    );
    assert_eq!(
        debug_of(&tracker),
        state,
        "the seeded refusal changed nothing"
    );
    // Put sentinels where serde diagnostics normally name the rejected input,
    // not just in an ignored unknown-field value.
    let payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let mut unknown_field: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    unknown_field
        .as_object_mut()
        .unwrap()
        .insert(payload.clone(), serde_json::json!(0));
    let unknown_tag = serde_json::json!({
        "version": 1, "target": TARGET, "lastObservation": [1000, payload],
        "pendingInitial": true, "offlineEmitted": false, "occurrences": 0,
    });
    for input in [unknown_field, unknown_tag] {
        let err = tracker
            .restore_checkpoint(&serde_json::to_vec(&input).unwrap())
            .unwrap_err();
        assert_eq!(err, ReachCheckpointError::InvalidEncoding);
        let shown = format!("{err:?}");
        for seed in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
            assert!(!shown.contains(seed));
        }
        assert_eq!(debug_of(&tracker), state);
        assert_eq!(tracker.checkpoint().unwrap(), bytes);
    }
}

/// Invariant-breaking shapes — a state no real history could have produced —
/// decode but are refused as [`ReachCheckpointError::InvalidState`]: parity
/// mismatches, a pending marker on a class that cannot hold one, a pending
/// `true` off the very first bad, a reached read under a latch, and a
/// non-fresh shape behind a null last pair. Every refusal leaves the fresh
/// target untouched.
#[test]
fn impossible_state_shapes_are_refused_without_a_reset() {
    let fresh = ReachTracker::new(TARGET);
    let fresh_bytes = fresh.checkpoint().expect("the fresh export");
    let shapes: &[(&str, Vec<u8>)] = &[
        (
            "null pair with a latch",
            declared_keys(TARGET, "null", "null", true, 1),
        ),
        (
            "null pair with a count",
            declared_keys(TARGET, "null", "null", false, 2),
        ),
        (
            "null pair with a pending",
            declared_keys(TARGET, "null", "true", false, 0),
        ),
        (
            "bad without a pending",
            declared_keys(TARGET, "[1000,\"unreachable\"]", "null", false, 0),
        ),
        (
            "pending true with a count",
            declared_keys(TARGET, "[1000,\"unreachable\"]", "true", false, 2),
        ),
        (
            "pending true under the latch",
            declared_keys(TARGET, "[1000,\"unreachable\"]", "true", true, 1),
        ),
        (
            "reached under the latch",
            declared_keys(TARGET, "[1000,\"reached\"]", "null", true, 1),
        ),
        (
            "reached with a pending",
            declared_keys(TARGET, "[1000,\"reached\"]", "false", false, 0),
        ),
        (
            "no cluster with a pending",
            declared_keys(
                TARGET,
                "[1000,\"no_cluster_not_cached\"]",
                "false",
                false,
                0,
            ),
        ),
        (
            "failed with a pending",
            declared_keys(TARGET, "[1000,\"failed\"]", "true", false, 0),
        ),
        (
            "parity broken at an even latch",
            declared_keys(TARGET, "[1000,\"unauthorized\"]", "false", true, 2),
        ),
        (
            "parity broken at an odd clear",
            declared_keys(TARGET, "[1000,\"unauthorized\"]", "false", false, 3),
        ),
        (
            "parity broken at max",
            declared_keys(
                TARGET,
                "[18446744073709551615,\"unauthorized\"]",
                "false",
                false,
                18446744073709551615,
            ),
        ),
        (
            "non-confirming class with a pending under a valid latch",
            declared_keys(TARGET, "[1000,\"store_refused\"]", "false", true, 1),
        ),
    ];
    for (why, raw) in shapes {
        let mut tracker = ReachTracker::new(TARGET);
        assert_eq!(
            tracker.restore_checkpoint(raw),
            Err(ReachCheckpointError::InvalidState),
            "{why} must be refused"
        );
        assert_eq!(
            debug_of(&tracker),
            debug_of(&fresh),
            "{why} must leave the fresh target untouched"
        );
        assert_eq!(
            tracker.checkpoint().expect("the export after a refusal"),
            fresh_bytes,
            "{why} must leave the fresh bytes untouched"
        );
    }
}

/// Declared valid keys at the counter's boundary drive the real machine: a
/// full counter under the latch refuses the return with
/// [`reach::ReachError::CounterExhausted`] and rolls back atomically, while
/// `u64::MAX - 1` not offline confirms the actual next emission at
/// [`u64::MAX`] — whose own keys are valid and refuse the next return too.
#[test]
fn valid_max_counter_keys_drive_real_emissions_and_atomic_rollback() {
    let mut report = fixture_report();

    // Declared: the last representable offline fact, latched at u64::MAX.
    let mut tracker = restored(&declared_keys(
        TARGET,
        "[2000,\"unauthorized\"]",
        "null",
        true,
        18446744073709551615,
    ));
    let bytes = tracker.checkpoint().expect("the max-latched export");
    with_reach(&mut report, ClusterReach::Reached);
    assert_eq!(
        observe(&mut tracker, &report, 3_000, 3_500),
        Err(reach::ReachError::CounterExhausted),
        "the return must refuse to wrap"
    );
    assert_eq!(
        tracker.checkpoint().expect("the export after the overflow"),
        bytes,
        "the overflow rolled back to the exact keys"
    );

    // Declared: MAX-1, not offline, pending first false — a real history.
    let mut tracker = restored(&declared_keys(
        TARGET,
        "[1000,\"unreachable\"]",
        "false",
        false,
        18446744073709551614,
    ));
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 18446744073709551615, false);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
    let bytes = tracker.checkpoint().expect("the max-latched export");
    let mut tracker = restored(&bytes);
    with_reach(&mut report, ClusterReach::Reached);
    assert_eq!(
        observe(&mut tracker, &report, 4_000, 4_500),
        Err(reach::ReachError::CounterExhausted),
        "the restored full counter refuses to wrap too"
    );
}

/// A counter-only `cfg(test)` seed is an impossible history on purpose: the
/// codec refuses to export it (`InvalidState`) without changing the seed's
/// or the machine's own behavior — the seam refuses to persist invalid keys.
#[test]
fn a_seeded_counter_only_shape_fails_export() {
    let mut tracker = ReachTracker::seed_occurrences(TARGET, 5);
    assert_eq!(
        tracker.checkpoint(),
        Err(ReachCheckpointError::InvalidState),
        "a counter without history has no valid keys"
    );
    let mut report = fixture_report();
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the seeded tracker still observes",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
}

/// The bootstrap gate: after a live observation, rolling back to earlier
/// keys — lower counter included — is [`ReachCheckpointError::InvalidState`],
/// a same-counter state differing in the last pair or the pending marker is
/// refused too, while the identically decoded values are accepted
/// idempotently, however the JSON is spaced or reordered.
#[test]
fn nonfresh_rollback_and_different_keys_are_refused_but_identical_values_accepted() {
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent(
        "the baseline reached read",
        observe(&mut tracker, &report, 500, 500).expect("a classified read"),
    );
    let earlier = tracker.checkpoint().expect("the baseline export");

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the pending first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    let pending_keys = tracker.checkpoint().expect("the pending export");

    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, false);

    // Rollback refused: earlier keys on a live tracker, lower counter too.
    reject_unchanged(&mut tracker, &earlier, "a live tracker never rolls back");
    reject_unchanged(
        &mut tracker,
        &pending_keys,
        "the earlier pending keys are not current",
    );
    reject_unchanged(
        &mut tracker,
        &declared_keys(TARGET, "[9000,\"reached\"]", "null", false, 2),
        "a different larger-counter state is not a bootstrap either",
    );

    // Same counter, different last pair or pending: refused.
    let mut sibling = restored(&pending_keys);
    reject_unchanged(
        &mut sibling,
        &declared_keys(TARGET, "[1000,\"unauthorized\"]", "false", false, 0),
        "same counter, changed kind",
    );
    reject_unchanged(
        &mut sibling,
        &declared_keys(TARGET, "[1000,\"unreachable\"]", "true", false, 0),
        "same counter, changed pending marker",
    );

    // The identical values, however spaced or reordered, are idempotent.
    let mut holder = restored(&pending_keys);
    assert_eq!(
        holder.restore_checkpoint(&pending_keys),
        Ok(()),
        "the same bytes again"
    );
    let reordered = r#"
        { "occurrences" : 0 ,
          "offlineEmitted" : false ,
          "pendingInitial" : false ,
          "lastObservation" : [1000 , "unreachable"] ,
          "target" : "fixture-prod" ,
          "version" : 1 }
    "#
    .as_bytes()
    .to_vec();
    assert_eq!(
        holder.restore_checkpoint(&reordered),
        Ok(()),
        "the same decoded values, reordered and spaced"
    );
    assert_eq!(
        holder
            .checkpoint()
            .expect("the export after the idempotent restores"),
        pending_keys,
        "an idempotent restore moves no key"
    );
}

/// The saved keys stay finite and safe: the bytes of a tracker fed seeded
/// [`UiError`] diagnostics name the target and the safe class only — no
/// seed word, no diagnostic payload — and the source reports and trackers
/// stay immutable across every export and restore.
#[test]
fn saved_bytes_carry_classes_and_counts_never_seeded_words() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let diagnostic = serde_json::to_value(seeded_error(SEED)).unwrap();
    let fields = diagnostic["fields"].as_object().unwrap();
    let (field_key, field_value) = fields.iter().next().unwrap();
    for source in [
        diagnostic["code"].as_str().unwrap(),
        diagnostic["message"].as_str().unwrap(),
        diagnostic["help"].as_str().unwrap(),
        diagnostic["causes"][0].as_str().unwrap(),
        field_key.as_str(),
        field_value.as_str().unwrap(),
    ] {
        assert!(source.contains(TOKEN_SEED) && source.contains(KUBECONFIG_SEED));
    }
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    let pending = tracker.checkpoint().unwrap();
    write_first(&path, &pending);
    let mut tracker = restored(&read_file(&path));
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    let bytes = tracker.checkpoint().expect("the latched export");
    rewrite(&path, &bytes);
    let disk = read_file(&path);
    assert_eq!(disk, bytes, "the assertion uses reopened file bytes");
    let shown = String::from_utf8(disk.clone()).expect("the keys are UTF-8 JSON");
    for sentinel in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
        assert!(
            !shown.contains(sentinel),
            "saved keys leaked diagnostics: {shown}"
        );
    }
    let json: serde_json::Value = serde_json::from_slice(&disk).unwrap();
    no_seeded_json_strings(&json);
    let mut names: Vec<_> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "lastObservation",
            "occurrences",
            "offlineEmitted",
            "pendingInitial",
            "target",
            "version"
        ]
    );
    assert!(
        shown.contains("unauthorized"),
        "the safe class key is saved: {shown}"
    );

    // The source tracker and report are untouched by the export/restore.
    let state = debug_of(&tracker);
    let report_text = format!("{report:?}");
    let twin = restored(&disk);
    assert_eq!(debug_of(&tracker), state, "the exporting tracker moved");
    assert_eq!(format!("{report:?}"), report_text, "the report moved");
    assert_eq!(
        twin.checkpoint().expect("the restored tracker's export"),
        bytes,
        "the restored tracker agrees with the source"
    );
}

/// One export feeds many restores: every fresh instance restores to the
/// same full state and re-exports byte-identically, and none of them moves
/// the source — the checkpoint is a value, not a hand-off.
#[test]
fn export_is_byte_stable_across_restores_and_instances() {
    let mut report = fixture_report();
    let mut tracker = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    let bytes = tracker.checkpoint().expect("the source export");

    let first = restored(&bytes);
    let second = restored(&bytes);
    assert_eq!(debug_of(&first), debug_of(&second), "both instances agree");
    assert_eq!(
        first.checkpoint().expect("the first re-export"),
        bytes,
        "the first instance re-exports byte-identically"
    );
    assert_eq!(
        second.checkpoint().expect("the second re-export"),
        bytes,
        "the second instance re-exports byte-identically"
    );
}
