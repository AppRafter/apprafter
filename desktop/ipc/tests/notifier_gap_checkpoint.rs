// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The gap cursor checkpoint leaf (WI-732), pinned from outside the app
//! crate like [`notifier_gap_cursor`]: the private child codec of
//! [`gaps::GapCursor`] — auto-loaded through the same `#[path]` harness —
//! exports and restores the cursor's four state fields (five keys with the
//! format version) as a strict V1 format, and this file drives the real
//! cursor through actual owned fixture files under the git-ignored
//! `desktop/target`.
//!
//! Pinned rules: every key is required — `null` is a value for the nullable
//! pair (the last check stamp and the captured cause), never a stand-in for
//! a missing key — and unknown fields, duplicate fields, non-string causes
//! (the enum object form included) and unknown cause tags fail closed with
//! a coded error that leaves the old state and export bytes untouched. A
//! restore is bootstrap-only: a fresh cursor (no last check, no cause)
//! adopts the exact restored keys, whatever positive cadence they carry,
//! while a cursor already holding history accepts only its identically
//! decoded fields back — a held historical cause is never cleared or
//! replaced and no stamp ever rolls back. All four historical reasons
//! restart through the owned file, the first cause stays first, a consumed
//! cause leaves no stale gap duplicate, `0`/`u64::MAX` stamps are values,
//! the stored cadence survives exactly and every check is judged by its
//! incoming cadence.

use std::path::Path;

use apprafter_desktop_ipc::{GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;

use gaps::{CapturedCause, GapCheckpointError, GapCursor, GapCursorError, GapError, GapFact};

/// The checkpoint's own target: the caller identity key every cursor, fact
/// and byte set here agrees on.
const TARGET: &str = "wi732-target";
/// The standard effective own cadence: 60 s, pinning the strict 3× threshold
/// at 180 000 ms of silence.
const CADENCE: u64 = 60_000;
/// A slower stored cadence a fresh cursor may adopt from its keys.
const STORED_SLOW: u64 = 300_000;
/// Synthetic token-shaped and kubeconfig-shaped sentinels, not credentials.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTczMi1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
const KUBECONFIG_SEED: &str = "apiVersion: v1\nkind: Config\nusers:\n- name: wi732-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";

/// An owned scratch directory under the git-ignored `desktop/target` (built
/// from the compile-time manifest path; `/tmp` may not exist inside Nix).
fn owned_dir() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(1)
        .expect("desktop/ above the ipc crate")
        .join("target");
    tempfile::Builder::new()
        .prefix("wi732-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("gap-cursor-keys.json")
}

/// The first write of the fixture file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed.
fn write_first(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// A later write of the fixture file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi732-checkpoint", Some(0o600))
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

/// The locked token, which only a protected store pause captured at the
/// moment can mint; the factory trusts declared history, it does not verify
/// that a real capture hook ran.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
}

/// A fresh cursor for `target` at `cadence`.
fn fresh(target: &str, cadence: u64) -> GapCursor {
    GapCursor::new(target, cadence).expect("a positive cadence builds a cursor")
}

/// A brand-new cursor restored from `bytes` — the exact bootstrap path a
/// real startup takes with its checkpoint file.
fn restored(target: &str, cadence: u64, bytes: &[u8]) -> GapCursor {
    let mut cursor = fresh(target, cadence);
    cursor
        .restore_checkpoint(bytes)
        .expect("a valid restore into a fresh cursor");
    cursor
}

/// The cursor's full state as its Debug text, for unchanged-state asserts.
fn debug_of(cursor: &GapCursor) -> String {
    format!("{cursor:?}")
}

/// Declared checkpoint input, exactly as a caller would hand the codec any
/// byte slice: every key spelled out in the canonical order, no codec help.
/// `last` and `cause` are raw JSON (`"null"`, `"0"`, `"\"locked\""`).
fn declared_keys(target: &str, last: &str, cadence: u64, cause: &str) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{target}","lastCheckedAt":{last},"effectiveCadenceMs":{cadence},"capturedCause":{cause}}}"#
    )
    .into_bytes()
}

/// Pins the full owned fact of a closed gap: the frozen kind, the exact
/// span bounds (the previous persisted stamp to the closing check), the
/// typed historical reason, the caller's exact `found_at` and `read` fixed
/// `true` (B39).
fn expect_fact(why: &str, fact: GapFact, from: u64, to: u64, reason: GapReason, found_at: u64) {
    assert_eq!(fact.target(), TARGET, "{why}");
    assert_eq!(fact.kind(), InboxKind::Gap, "{why}");
    assert_eq!(fact.gap().from, from, "{why}");
    assert_eq!(fact.gap().to, to, "{why}");
    assert_eq!(fact.gap().reason, reason, "{why}");
    assert_eq!(fact.found_at(), found_at, "{why}");
    assert!(fact.read(), "{why}: a gap row is never unread");
}

/// The shared head of the restart proofs: the baseline actual check at `0`
/// — an initial baseline, never a gap — then the captured historical cause,
/// saved to the owned file; the answer is the reopened cursor.
fn baseline_then_cause_then_file(dir: &tempfile::TempDir, cause: CapturedCause) -> GapCursor {
    let path = fixture_path(dir);
    let mut cursor = fresh(TARGET, CADENCE);
    let baseline = cursor
        .record_check(TARGET, 0, CADENCE, 0)
        .expect("a first ever check is structured input");
    assert!(baseline.is_none(), "the check at 0 is the baseline");
    assert!(
        cursor.capture_cause(Some(cause)),
        "the first cause fills the slot"
    );
    let expected_state = debug_of(&cursor);
    let expected_keys = cursor.checkpoint().expect("the saved export");
    write_first(&path, &expected_keys);
    assert_eq!(
        cursor.checkpoint().unwrap(),
        read_file(&path),
        "the saved bytes are the export bytes"
    );
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");
    let loaded = restored(TARGET, STORED_SLOW, &read_file(&path));
    assert_eq!(
        debug_of(&loaded),
        expected_state,
        "inspect before any check can normalize state"
    );
    assert_eq!(loaded.checkpoint().unwrap(), expected_keys);
    loaded
}

/// A locked pause captured before the restart crosses the owned file whole:
/// the reopened cursor keeps the stamp and the historical cause, adopts the
/// stored cadence over its own configured one, and closes the qualified
/// span as the real gap fact — judged by the dynamic incoming cadence, with
/// the typed reason and the caller's exact extreme `found_at`.
#[test]
fn locked_pause_restarts_through_the_owned_file_and_closes_the_span() {
    let dir = owned_dir();
    let mut cursor = baseline_then_cause_then_file(&dir, locked());
    assert_eq!(cursor.target(), TARGET, "the target crosses the file");
    assert_eq!(cursor.last_checked_at(), Some(0), "the baseline stamp");
    assert_eq!(
        cursor.effective_cadence_ms(),
        CADENCE,
        "the stored cadence, not the configured one"
    );
    let fact = cursor
        .record_check(TARGET, 181_000, CADENCE, u64::MAX)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the locked span",
        fact,
        0,
        181_000,
        GapReason::Locked,
        u64::MAX,
    );
}

/// The not-running history restarts the same way and closes its own span —
/// here a full silent hour — with the typed reason and `found_at` exactly
/// as the caller passed it, `0` included.
#[test]
fn not_running_history_restarts_through_the_owned_file_and_closes_the_span() {
    let dir = owned_dir();
    let mut cursor = baseline_then_cause_then_file(&dir, CapturedCause::capture_not_running());
    let fact = cursor
        .record_check(TARGET, 3_600_000, CADENCE, 0)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the not-running hour",
        fact,
        0,
        3_600_000,
        GapReason::NotRunning,
        0,
    );
}

/// The store-refused history restarts through the owned file too and closes
/// its hour of silence, again at the caller's exact extreme `found_at`.
#[test]
fn store_refused_hour_restarts_through_the_owned_file_and_closes_the_span() {
    let dir = owned_dir();
    let mut cursor = baseline_then_cause_then_file(&dir, CapturedCause::capture_store_refused());
    let fact = cursor
        .record_check(TARGET, 3_600_000, CADENCE, u64::MAX)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the store-refused hour",
        fact,
        0,
        3_600_000,
        GapReason::StoreRefused,
        u64::MAX,
    );
}

/// The target-off history restarts through the owned file and closes its
/// qualified span, with `found_at` exactly `0`.
#[test]
fn target_off_history_restarts_through_the_owned_file_and_closes_the_span() {
    let dir = owned_dir();
    let mut cursor = baseline_then_cause_then_file(&dir, CapturedCause::capture_target_off());
    let fact = cursor
        .record_check(TARGET, 181_000, CADENCE, 0)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the target-off span",
        fact,
        0,
        181_000,
        GapReason::TargetOff,
        0,
    );
}

/// The restarted locked history cannot be rewritten by the present: the
/// pause factories that mint nothing (a files app lock, an unknown pause)
/// and fresh new-cause captures are all exact no-ops, and the held first
/// cause still closes the span as [`GapReason::Locked`].
#[test]
fn locked_history_survives_new_capture_attempts_after_the_restart() {
    let dir = owned_dir();
    let mut cursor = baseline_then_cause_then_file(&dir, locked());
    assert!(
        CapturedCause::capture_lock_pause(Some(false)).is_none(),
        "a files app lock is not a notifier pause"
    );
    assert!(
        CapturedCause::capture_lock_pause(None).is_none(),
        "an unknown pause mints nothing"
    );
    assert!(
        !cursor.capture_cause(None),
        "the unknown capture is a no-op"
    );
    assert!(
        !cursor.capture_cause(Some(CapturedCause::capture_not_running())),
        "a new cause never replaces the held one"
    );
    assert!(
        !cursor.capture_cause(Some(CapturedCause::capture_store_refused())),
        "a new cause never replaces the held one"
    );
    let fact = cursor
        .record_check(TARGET, 181_000, CADENCE, 0)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the historical locked span",
        fact,
        0,
        181_000,
        GapReason::Locked,
        0,
    );
}

/// The successful closing check consumes the cause and advances the stamp;
/// persisted through an atomic rewrite and reopened, the same actual check
/// answers no gap again (no stale duplicate), and the next qualified span
/// finds no cause and stays the structured unclassified error — never a
/// guessed reason.
#[test]
fn a_consumed_cause_persists_and_restarts_without_a_stale_gap() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = baseline_then_cause_then_file(&dir, locked());
    let fact = cursor
        .record_check(TARGET, 181_000, CADENCE, 7_000)
        .expect("a qualified long span with a held cause")
        .expect("the gap fact");
    expect_fact(
        "the closed locked span",
        fact,
        0,
        181_000,
        GapReason::Locked,
        7_000,
    );
    let consumed_state = debug_of(&cursor);
    let consumed_keys = cursor.checkpoint().expect("the success export");
    rewrite(&path, &consumed_keys);
    #[cfg(unix)]
    assert_eq!(
        file_mode(&path),
        0o600,
        "the atomic rewrite stays owner-only"
    );
    let mut cursor = restored(TARGET, CADENCE, &read_file(&path));
    assert_eq!(
        debug_of(&cursor),
        consumed_state,
        "no replay check may hide a stale restored cause"
    );
    assert_eq!(cursor.checkpoint().unwrap(), consumed_keys);
    assert_eq!(
        cursor.last_checked_at(),
        Some(181_000),
        "the advanced stamp"
    );
    let replayed = cursor
        .record_check(TARGET, 181_000, CADENCE, 7_500)
        .expect("the same actual check again");
    assert!(
        replayed.is_none(),
        "the same check after the restart is no gap: no stale duplicate"
    );
    let error = cursor
        .record_check(TARGET, 400_000, CADENCE, 8_000)
        .expect_err("a qualified span without a cause");
    match error {
        GapCursorError::Gap(GapError::UnclassifiedGap {
            from: 181_000,
            to: 400_000,
        }) => {}
        other => panic!("the unclassified error: {other:?}"),
    }
}

/// An honest no gap check persists too: the stamp advances, the incoming
/// cadence is stored and the cause clears — and after the restart the
/// cleared cause stays gone, so a later qualified span is unclassified. The
/// exact 3× boundary stays no gap (the frozen strict threshold).
#[test]
fn an_honest_no_gap_check_persists_stamp_cadence_and_the_cause_clear() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = fresh(TARGET, CADENCE);
    let baseline = cursor
        .record_check(TARGET, 0, CADENCE, 0)
        .expect("a first ever check is structured input");
    assert!(baseline.is_none(), "the check at 0 is the baseline");
    assert!(
        cursor.capture_cause(Some(locked())),
        "the cause fills the slot"
    );
    let no_gap = cursor
        .record_check(TARGET, 100_000, STORED_SLOW, 500)
        .expect("a judged check");
    assert!(
        no_gap.is_none(),
        "a span below the incoming threshold is no gap"
    );
    let cleared_state = debug_of(&cursor);
    let cleared_keys = cursor.checkpoint().expect("the no-gap export");
    write_first(&path, &cleared_keys);
    let mut cursor = restored(TARGET, CADENCE, &read_file(&path));
    assert_eq!(
        debug_of(&cursor),
        cleared_state,
        "inspect cause before boundary call clears it"
    );
    assert_eq!(cursor.checkpoint().unwrap(), cleared_keys);
    assert_eq!(cursor.last_checked_at(), Some(100_000), "the stamp moved");
    assert_eq!(
        cursor.effective_cadence_ms(),
        STORED_SLOW,
        "the incoming cadence was stored"
    );
    let boundary = cursor
        .record_check(TARGET, 1_000_000, STORED_SLOW, 600)
        .expect("a judged check");
    assert!(
        boundary.is_none(),
        "the exact 3× boundary is no gap: 900 000 = 3 × 300 000"
    );
    let error = cursor
        .record_check(TARGET, 1_900_001, STORED_SLOW, 700)
        .expect_err("a qualified span with the cause long gone");
    match error {
        GapCursorError::Gap(GapError::UnclassifiedGap {
            from: 1_000_000,
            to: 1_900_001,
        }) => {}
        other => panic!("the unclassified error: {other:?}"),
    }
}

/// A cause captured before the first ever check is legal saved history: it
/// restarts into a brand-new cursor, whose first actual check is still the
/// initial baseline — never a gap from epoch zero — and it consumes the
/// held cause like any successful check.
#[test]
fn a_cause_held_before_the_first_check_restarts_and_stays_baseline() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = fresh(TARGET, CADENCE);
    assert!(
        cursor.capture_cause(Some(locked())),
        "the cause fills the slot"
    );
    let held_state = debug_of(&cursor);
    let held_keys = cursor.checkpoint().expect("the pause export");
    write_first(&path, &held_keys);
    let mut cursor = restored(TARGET, STORED_SLOW, &read_file(&path));
    assert_eq!(
        debug_of(&cursor),
        held_state,
        "held cause must survive before the first check consumes it"
    );
    assert_eq!(cursor.checkpoint().unwrap(), held_keys);
    assert_eq!(
        cursor.restore_checkpoint(&declared_keys(TARGET, "null", CADENCE, "null")),
        Err(GapCheckpointError::InvalidState),
        "restored pre-first history is nonfresh and cannot be silently cleared"
    );
    assert!(!cursor.capture_cause(Some(CapturedCause::capture_not_running())));
    assert_eq!(debug_of(&cursor), held_state);
    assert_eq!(
        cursor.last_checked_at(),
        None,
        "no check has ever been recorded, never an invented epoch zero"
    );
    let first = cursor
        .record_check(TARGET, 5_000, CADENCE, 0)
        .expect("a first ever check is structured input");
    assert!(
        first.is_none(),
        "the first ever check after the restart is the baseline"
    );
    let error = cursor
        .record_check(TARGET, 200_000, CADENCE, 0)
        .expect_err("a qualified span with the cause consumed");
    match error {
        GapCursorError::Gap(GapError::UnclassifiedGap {
            from: 5_000,
            to: 200_000,
        }) => {}
        other => panic!("the unclassified error: {other:?}"),
    }
}

/// `null` and `Some(0)` are distinct values, the epoch maximum is a stamp
/// like any other and round-trips through the owned file exactly, and a
/// backwards clock is the frozen structured error that keeps every field
/// and canonical byte untouched.
#[test]
fn epoch_bounds_roundtrip_and_a_backwards_clock_change_nothing() {
    let cursor = restored(
        TARGET,
        CADENCE,
        &declared_keys(TARGET, "null", CADENCE, "null"),
    );
    assert_eq!(cursor.last_checked_at(), None, "`null` is no stamp");
    let mut zero = restored(
        TARGET,
        CADENCE,
        &declared_keys(TARGET, "0", CADENCE, "null"),
    );
    assert_eq!(
        zero.last_checked_at(),
        Some(0),
        "a stored zero stamp is `Some(0)`, a real value"
    );
    let first = zero
        .record_check(TARGET, 0, CADENCE, 0)
        .expect("a judged check");
    assert!(first.is_none(), "the same-stamp check is the baseline span");

    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = fresh(TARGET, CADENCE);
    let at_max = cursor
        .record_check(TARGET, u64::MAX, CADENCE, u64::MAX)
        .expect("a first ever check is structured input");
    assert!(
        at_max.is_none(),
        "a first ever check at the epoch maximum is the baseline"
    );
    write_first(&path, &cursor.checkpoint().expect("the maximum export"));
    let mut cursor = restored(TARGET, CADENCE, &read_file(&path));
    assert_eq!(cursor.last_checked_at(), Some(u64::MAX));
    let state = debug_of(&cursor);
    let keys = cursor.checkpoint().expect("the valid export");
    let error = cursor
        .record_check(TARGET, 1_000, CADENCE, 0)
        .expect_err("a backwards clock");
    match error {
        GapCursorError::Gap(GapError::ClockWentBack {
            previous_checked_at: u64::MAX,
            checked_at: 1_000,
        }) => {}
        other => panic!("the backwards-clock error: {other:?}"),
    }
    assert_eq!(debug_of(&cursor), state, "the error changed nothing");
    assert_eq!(
        cursor.checkpoint().unwrap(),
        keys,
        "the canonical bytes are unchanged"
    );
}

#[test]
fn max_effective_cadence_with_captured_history_roundtrips_through_file() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = fresh(TARGET, u64::MAX);
    assert!(cursor
        .record_check(TARGET, 0, u64::MAX, 0)
        .unwrap()
        .is_none());
    assert!(cursor.capture_cause(Some(CapturedCause::capture_target_off())));
    let state = debug_of(&cursor);
    let keys = cursor.checkpoint().unwrap();
    write_first(&path, &keys);
    let mut loaded = restored(TARGET, CADENCE, &read_file(&path));
    assert_eq!(debug_of(&loaded), state);
    assert_eq!(loaded.checkpoint().unwrap(), keys);
    assert_eq!(loaded.effective_cadence_ms(), u64::MAX);
    assert!(loaded
        .record_check(TARGET, u64::MAX, u64::MAX, 0)
        .unwrap()
        .is_none());
    assert_eq!(loaded.last_checked_at(), Some(u64::MAX));
    assert!(loaded.capture_cause(Some(CapturedCause::capture_target_off())));
}

/// The stored cadence is the caller's own number and survives the file
/// exactly, a fresh cursor adopts a different stored positive cadence
/// wholesale, and every check is still judged by its incoming cadence —
/// the stored one just becomes the incoming one after the check (the
/// frozen 730 rule; no policy is computed anywhere).
#[test]
fn the_stored_cadence_is_exact_and_the_incoming_cadence_is_judged() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut cursor = restored(
        TARGET,
        CADENCE,
        &declared_keys(TARGET, "null", STORED_SLOW, "null"),
    );
    assert_eq!(
        cursor.effective_cadence_ms(),
        STORED_SLOW,
        "a fresh cursor adopts the stored positive cadence"
    );
    let first = cursor
        .record_check(TARGET, 1_000, STORED_SLOW, 0)
        .expect("a judged check");
    assert!(first.is_none(), "the first ever check is the baseline");
    write_first(&path, &cursor.checkpoint().expect("the cadence export"));
    let mut cursor = restored(TARGET, CADENCE, &read_file(&path));
    assert_eq!(cursor.last_checked_at(), Some(1_000));
    assert_eq!(
        cursor.effective_cadence_ms(),
        STORED_SLOW,
        "the stored cadence survives exactly"
    );
    assert!(
        cursor.capture_cause(Some(CapturedCause::capture_not_running())),
        "the empty slot takes the declared history"
    );
    let fact = cursor
        .record_check(TARGET, 181_500, CADENCE, 0)
        .expect("a judged check")
        .expect("the gap fact");
    expect_fact(
        "the incoming-cadence span",
        fact,
        1_000,
        181_500,
        GapReason::NotRunning,
        0,
    );
    assert_eq!(
        cursor.effective_cadence_ms(),
        CADENCE,
        "the check stored the incoming cadence"
    );
    // The opposite contrast also crosses the file: stored fast, incoming slow.
    assert!(cursor.capture_cause(Some(locked())));
    rewrite(&path, &cursor.checkpoint().unwrap());
    let mut cursor = restored(TARGET, STORED_SLOW, &read_file(&path));
    assert_eq!(cursor.effective_cadence_ms(), CADENCE);
    let next = 181_500 + 301_000;
    assert!(cursor
        .record_check(TARGET, next, STORED_SLOW, 0)
        .unwrap()
        .is_none());
    assert_eq!(cursor.last_checked_at(), Some(next));
    assert_eq!(cursor.effective_cadence_ms(), STORED_SLOW);
    assert!(
        cursor.capture_cause(Some(locked())),
        "the no-gap consumed the restored cause"
    );
}

/// Bootstrap is fresh-or-identical: a live cursor refuses every other valid
/// candidate — an older or newer stamp, the same stamp at another cadence,
/// the same stamp with the cause dropped or replaced — and a held history
/// with no check yet is never silently cleared, while the exact same
/// decoded keys (reordered, padded) are an accepted idempotent no-op with
/// canonical bytes unchanged.
#[test]
fn bootstrap_is_fresh_or_identical_and_never_rolls_history_back() {
    let fresh_keys = fresh(TARGET, CADENCE)
        .checkpoint()
        .expect("the fresh export");
    assert_eq!(
        fresh_keys,
        declared_keys(TARGET, "null", CADENCE, "null"),
        "the fresh bytes are the exact five declared keys"
    );

    let mut cursor = fresh(TARGET, CADENCE);
    let baseline = cursor
        .record_check(TARGET, 1_000, CADENCE, 0)
        .expect("a judged check");
    assert!(baseline.is_none(), "the first ever check is the baseline");
    assert!(
        cursor.capture_cause(Some(locked())),
        "the cause fills the slot"
    );
    let live_state = debug_of(&cursor);
    let live_keys = cursor.checkpoint().expect("the live export");
    assert_eq!(
        live_keys,
        declared_keys(TARGET, "1000", CADENCE, "\"locked\""),
        "the live bytes are the exact five declared keys"
    );

    let others: &[(&str, Vec<u8>)] = &[
        (
            "an older last check",
            declared_keys(TARGET, "500", CADENCE, "\"locked\""),
        ),
        (
            "a newer last check",
            declared_keys(TARGET, "2000", CADENCE, "\"locked\""),
        ),
        (
            "the same check at another cadence",
            declared_keys(TARGET, "1000", STORED_SLOW, "\"locked\""),
        ),
        (
            "the same check with the cause dropped",
            declared_keys(TARGET, "1000", CADENCE, "null"),
        ),
        (
            "the same check with another cause",
            declared_keys(TARGET, "1000", CADENCE, "\"not_running\""),
        ),
    ];
    for (why, raw) in others {
        assert_eq!(
            cursor.restore_checkpoint(raw),
            Err(GapCheckpointError::InvalidState),
            "{why}"
        );
        assert_eq!(debug_of(&cursor), live_state, "{why}");
        assert_eq!(cursor.checkpoint().unwrap(), live_keys, "{why}");
    }

    let mut held = fresh(TARGET, CADENCE);
    assert!(
        held.capture_cause(Some(locked())),
        "the cause fills the slot"
    );
    let held_state = debug_of(&held);
    let held_keys = held.checkpoint().expect("the held export");
    assert_eq!(
        held.restore_checkpoint(&declared_keys(TARGET, "null", CADENCE, "null")),
        Err(GapCheckpointError::InvalidState),
        "the held history is never silently cleared"
    );
    assert_eq!(debug_of(&held), held_state);
    assert_eq!(held.checkpoint().unwrap(), held_keys);

    let reordered: Vec<u8> = r#"  { "capturedCause" : "locked" , "effectiveCadenceMs" : 60000 ,
             "lastCheckedAt" : 1000 , "target" : "wi732-target" , "version" : 1 }  "#
        .to_string()
        .into_bytes();
    cursor
        .restore_checkpoint(&reordered)
        .expect("the identically decoded keys restore");
    assert_eq!(
        debug_of(&cursor),
        live_state,
        "an identical restore is a no-op"
    );
    assert_eq!(
        cursor.checkpoint().unwrap(),
        live_keys,
        "the canonical bytes are unchanged by the no-op"
    );
}

/// Malformed, mistyped, unknown-field, duplicate-field, unknown-cause and
/// missing-field bytes — each of the five keys, `null` only where it is a
/// value — plus a zero cadence and an unknown version are structured errors
/// that leave the holding cursor's full state and export bytes exactly as
/// they were; a foreign target is its own variant.
#[test]
fn strict_schema_bytes_fail_closed_and_change_nothing() {
    let mut cursor = fresh(TARGET, CADENCE);
    let baseline = cursor
        .record_check(TARGET, 2_000, CADENCE, 0)
        .expect("a judged check");
    assert!(baseline.is_none(), "the first ever check is the baseline");
    assert!(
        cursor.capture_cause(Some(locked())),
        "the cause fills the slot"
    );
    let state = debug_of(&cursor);
    let keys = cursor.checkpoint().expect("the valid export");

    // Each of the five keys dropped one at a time, each body spelled out in
    // full: even the nullable keys are required — `missing` is never `null`.
    let missing: &[(&str, &str)] = &[
        (
            "version",
            r#"{"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "target",
            r#"{"version":1,"lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "lastCheckedAt",
            r#"{"version":1,"target":"wi732-target","effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "effectiveCadenceMs",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"capturedCause":"locked"}"#,
        ),
        (
            "capturedCause",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000}"#,
        ),
    ];
    let mut matrix: Vec<(String, Vec<u8>, GapCheckpointError)> = Vec::new();
    for (key, raw) in missing {
        matrix.push((
            format!("missing {key}"),
            raw.as_bytes().to_vec(),
            GapCheckpointError::InvalidEncoding,
        ));
    }
    // Simple malformed shapes.
    for (why, raw) in [
        ("empty", Vec::new()),
        ("not json", b"not json at all".to_vec()),
        ("bad utf8", vec![0xFF_u8, 0xFE, b'{', b'}']),
        (
            "truncated",
            br#"{"version":1,"target":"wi732-target","lastChe"#.to_vec(),
        ),
        ("array body", b"[]".to_vec()),
        ("empty object", b"{}".to_vec()),
    ] {
        matrix.push((why.to_string(), raw, GapCheckpointError::InvalidEncoding));
    }
    // Null where null is not a value.
    let nulled: &[(&str, &str)] = &[
        (
            "version",
            r#"{"version":null,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "target",
            r#"{"version":1,"target":null,"lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "effectiveCadenceMs",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":null,"capturedCause":"locked"}"#,
        ),
    ];
    for (key, raw) in nulled {
        matrix.push((
            format!("null {key}"),
            raw.as_bytes().to_vec(),
            GapCheckpointError::InvalidEncoding,
        ));
    }
    // Wrong types and wrong cause shapes: the string tag is the only cause
    // form, so the enum object and every other primitive are refused.
    let typed: &[(&str, &str)] = &[
        (
            "version as string",
            r#"{"version":"1","target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "target as number",
            r#"{"version":1,"target":7,"lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "last check as string",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":"2000","effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
        (
            "cadence as bool",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":true,"capturedCause":"locked"}"#,
        ),
        (
            "cause as enum object",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":{"locked":null}}"#,
        ),
        (
            "cause as number",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":7}"#,
        ),
        (
            "cause as bool",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":true}"#,
        ),
        (
            "cause as array",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":[]}"#,
        ),
        (
            "unknown cause tag",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"kubernetes_down"}"#,
        ),
        (
            "unknown field",
            r#"{"version":1,"target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked","reasonPriority":"high"}"#,
        ),
        (
            "duplicate field",
            r#"{"version":1,"target":"wi732-target","target":"wi732-target","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}"#,
        ),
    ];
    for (why, raw) in typed {
        matrix.push((
            why.to_string(),
            raw.as_bytes().to_vec(),
            GapCheckpointError::InvalidEncoding,
        ));
    }
    // A zero cadence is a state the machine cannot reach.
    matrix.push((
        "zero cadence".to_string(),
        declared_keys(TARGET, "2000", 0, "\"locked\""),
        GapCheckpointError::InvalidState,
    ));
    // An unknown format version names a codec this is not.
    let unknown_version: Vec<u8> = format!(
        r#"{{"version":2,"target":"{TARGET}","lastCheckedAt":2000,"effectiveCadenceMs":60000,"capturedCause":"locked"}}"#
    )
    .into_bytes();
    matrix.push((
        "unknown version".to_string(),
        unknown_version,
        GapCheckpointError::UnsupportedVersion,
    ));
    for (why, raw, error) in matrix {
        assert_eq!(cursor.restore_checkpoint(&raw), Err(error), "{why}");
        assert_eq!(debug_of(&cursor), state, "{why}");
        assert_eq!(cursor.checkpoint().unwrap(), keys, "{why}");
    }
    // A foreign target is refused as its own variant.
    let foreign = declared_keys("other-target", "2000", CADENCE, "\"locked\"");
    assert_eq!(
        cursor.restore_checkpoint(&foreign),
        Err(GapCheckpointError::TargetMismatch),
        "a foreign target is its own variant"
    );
    assert_eq!(debug_of(&cursor), state);
    assert_eq!(cursor.checkpoint().unwrap(), keys);
}

/// Seed-shaped words never ride a refused restore's coded error out: an
/// unknown field name and unknown cause tags carrying the synthetic token
/// and kubeconfig words — JSON escaping included — are plain
/// [`GapCheckpointError::InvalidEncoding`] with no echo in the error debug.
/// (The typed cause API takes no diagnostic input at all; this pins the
/// echo rule, not a full payload scan.)
#[test]
fn seed_shaped_words_are_never_echoed_by_refused_restores() {
    let mut cursor = fresh(TARGET, CADENCE);
    let state = debug_of(&cursor);
    let keys = cursor.checkpoint().unwrap();
    let escaped_token = TOKEN_SEED.replace('\\', "\\\\").replace('"', "\\\"");
    let escaped_kube = KUBECONFIG_SEED
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    let attempts: [(&str, Vec<u8>); 3] = [
        (
            "an unknown field name carrying the token",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":60000,"capturedCause":null,"{TOKEN_SEED}":0}}"#
            )
            .into_bytes(),
        ),
        (
            "an unknown cause tag carrying the kubeconfig",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":60000,"capturedCause":"{escaped_kube}"}}"#
            )
            .into_bytes(),
        ),
        (
            "an unknown cause tag carrying the escaped token",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":60000,"capturedCause":"{escaped_token}"}}"#
            )
            .into_bytes(),
        ),
    ];
    for (why, raw) in attempts {
        let error = cursor.restore_checkpoint(&raw).expect_err(why);
        assert_eq!(error, GapCheckpointError::InvalidEncoding, "{why}");
        let debug = format!("{error:?}");
        for seed in [TOKEN_SEED, KUBECONFIG_SEED] {
            assert!(
                !debug.contains(seed),
                "{why}: the error debug echoed a seed word"
            );
        }
        assert_eq!(debug_of(&cursor), state, "{why}");
        assert_eq!(cursor.checkpoint().unwrap(), keys, "{why}");
    }
}
