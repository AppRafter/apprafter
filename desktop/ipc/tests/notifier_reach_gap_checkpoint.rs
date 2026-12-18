// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The joint reach-gap checkpoint frame leaf (WI-733), pinned from outside
//! the app crate like [`notifier_reach_checkpoint`]: the standalone pure
//! `frame` codec — loaded by path beside the `reach` and `gaps` siblings —
//! exports and restores one target-bound V1 envelope of exactly four keys
//! (`version`, `target` and the two components' own checkpoint texts as
//! opaque JSON strings), and this file drives the real pair through one
//! owned fixture file under the git-ignored `desktop/target`.
//!
//! Pinned rules: the pair is target-bound on export and restore (the header
//! may never bind two different component targets), both components are
//! cloned as local drafts and committed only after both strict child
//! restores succeed, and every refusal — root or child — is a coded unit
//! that leaves both states, both canonical byte sets and the file itself
//! untouched. The opaque child texts survive the outer decode whole, so raw
//! duplicate child fields stay visible to the strict child codecs. The
//! causal single-file scenario replays real flaps 1/2/3/4, the consumed
//! locked pause and the no-duplicate replay across restarts, with no checks
//! while the protected pause is declared and no clock sampled anywhere.

use std::collections::BTreeMap;
use std::path::Path;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::StatusReport;
use apprafter_core::UiError;
use apprafter_desktop_ipc::{GapReason, InboxKind};

#[path = "../../src-tauri/src/notifier/reach_gap_checkpoint.rs"]
pub mod frame;
#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;

use frame::FrameCheckpointError;
use gaps::{CapturedCause, GapCursor};
use inputs::{project_reading, ReachKind};
use reach::ReachTracker;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so both components, the reading and the frame header agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, pinning the strict 3× gap
/// threshold at 180 000 ms of silence.
const CADENCE: u64 = 60_000;
/// A different positive configured cadence a restarted cursor is built with:
/// the stored cadence must survive the file, not the new configuration.
const OTHER_CADENCE: u64 = 90_000;
/// A distinctive diagnostic seed a real [`UiError`] payload would carry;
/// the frame bytes and every refusal debug must never repeat it.
const SEED: &str = "confidential-seed-733-unreachable-words";
/// Synthetic token-shaped and kubeconfig-shaped sentinels, not credentials.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTczMy1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
const KUBECONFIG_SEED: &str = "apiVersion: v1\nkind: Config\nusers:\n- name: wi733-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";

/// The reach child's own known key set: the only keys its canonical export
/// and its strict decode ever carry.
const REACH_KEYS_ALLOWED: &[&str] = &[
    "version",
    "target",
    "lastObservation",
    "pendingInitial",
    "offlineEmitted",
    "occurrences",
];
/// The gap child's own known key set, likewise closed.
const GAP_KEYS_ALLOWED: &[&str] = &[
    "version",
    "target",
    "lastCheckedAt",
    "effectiveCadenceMs",
    "capturedCause",
];
/// The safe class tags a saved observation pair may name.
const CLASS_TAGS: &[&str] = &[
    "reached",
    "no_cluster_not_provisioned",
    "no_cluster_not_cached",
    "store_refused",
    "tool_missing",
    "unreachable",
    "unauthorized",
    "not_bootstrapped",
    "failed",
];
/// The safe cause tags a saved gap child may name.
const CAUSE_TAGS: &[&str] = &["locked", "not_running", "store_refused", "target_off"];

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
fn expect_offline(batch: Result<reach::ReachBatch, reach::ReachError>) -> reach::OfflineFact {
    let batch = batch.expect("a classified read");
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
fn expect_back_online(
    batch: Result<reach::ReachBatch, reach::ReachError>,
) -> reach::BackOnlineFact {
    let batch = batch.expect("a classified read");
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
fn expect_silent(why: &str, batch: Result<reach::ReachBatch, reach::ReachError>) {
    let batch = batch.expect("a classified read");
    assert!(
        batch.offline.is_none() && batch.back_online.is_none(),
        "{why} must stay silent: {batch:?}"
    );
}

/// Pins the full owned fact of a closed gap: the frozen kind, the exact
/// span bounds, the typed historical reason, the caller's exact `found_at`
/// and `read` fixed `true` (B39 — a gap row is never unread).
fn expect_gap_fact(
    why: &str,
    fact: gaps::GapFact,
    from: u64,
    to: u64,
    reason: GapReason,
    found_at: u64,
) {
    assert_eq!(fact.target(), TARGET, "{why}");
    assert_eq!(fact.kind(), InboxKind::Gap, "{why}");
    assert_eq!(fact.gap().from, from, "{why}");
    assert_eq!(fact.gap().to, to, "{why}");
    assert_eq!(fact.gap().reason, reason, "{why}");
    assert_eq!(fact.found_at(), found_at, "{why}");
    assert!(fact.read(), "{why}");
}

/// A fresh cursor for `target` at `cadence`.
fn fresh(target: &str, cadence: u64) -> GapCursor {
    GapCursor::new(target, cadence).expect("a positive cadence builds a cursor")
}

/// The locked token, which only a protected store pause captured at the
/// moment can mint; the factory trusts declared history, it does not verify
/// that a real capture hook ran.
fn locked() -> CapturedCause {
    CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token")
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
        .prefix("wi733-frame-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The fixture file's path inside `dir`.
fn fixture_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("reach-gap-frame.json")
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
    cli_core::fsutil::atomic_replace(path, bytes, "wi733-frame", Some(0o600))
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

/// Both components' full state as one Debug text, for immediate
/// unchanged-state asserts before any check can normalize loaded state.
fn debug_pair(reach: &ReachTracker, gap: &GapCursor) -> String {
    format!("{reach:?}|{gap:?}")
}

/// Both components' canonical child texts: the exact bytes their own codecs
/// export, as strings (they are always valid UTF-8 JSON).
fn canonical_texts(reach: &ReachTracker, gap: &GapCursor) -> (String, String) {
    let reach_text = String::from_utf8(reach.checkpoint().expect("a valid reach export"))
        .expect("utf-8 reach text");
    let gap_text =
        String::from_utf8(gap.checkpoint().expect("a valid gap export")).expect("utf-8 gap text");
    (reach_text, gap_text)
}

/// The envelope's exact shape around two child texts: four required keys,
/// the children embedded as escaped JSON strings, nothing else.
fn declared_frame(target: &str, reach_keys: &str, gap_keys: &str) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{target}","reachKeys":{},"gapKeys":{}}}"#,
        json_text(reach_keys),
        json_text(gap_keys)
    )
    .into_bytes()
}

/// A declared reach child text, every key spelled out, no codec help.
/// `last` and `pending` are raw JSON fragments.
fn reach_child(target: &str, last: &str, pending: &str, offline: bool, count: u64) -> String {
    format!(
        r#"{{"version":1,"target":"{target}","lastObservation":{last},"pendingInitial":{pending},"offlineEmitted":{offline},"occurrences":{count}}}"#
    )
}

/// A declared gap child text; `last` and `cause` are raw JSON fragments.
fn gap_child(target: &str, last: &str, cadence: u64, cause: &str) -> String {
    format!(
        r#"{{"version":1,"target":"{target}","lastCheckedAt":{last},"effectiveCadenceMs":{cadence},"capturedCause":{cause}}}"#
    )
}

/// Escapes a child text into the JSON string value that carries it opaquely.
fn json_text(inner: &str) -> String {
    // Serialize a STRING, never parse or normalize its JSON contents.
    serde_json::to_string(inner).expect("a JSON string value")
}

/// Duplicates a top-level key with its same value at the end of a flat child
/// text: corruption a `serde_json::Value` round-trip would silently hide,
/// present verbatim in the raw text (the precondition asserts count it).
fn with_duplicate_key(text: &str, key: &str) -> String {
    let trimmed = text.strip_suffix('}').expect("the closing brace");
    let needle = format!("\"{key}\":");
    let start = text.rfind(&needle).expect("the key is present") + needle.len();
    let value = text[start..].trim_end_matches('}');
    format!("{trimmed},\"{key}\":{value}}}")
}

/// Appends an unknown field carrying the seeded words to a child text.
fn with_unknown_child_field(text: &str) -> String {
    let trimmed = text.strip_suffix('}').expect("the closing brace");
    let note = json_text(&format!("note {SEED} {TOKEN_SEED} {KUBECONFIG_SEED}"));
    format!("{trimmed},\"uiNote\":{note}}}")
}

/// The same decoded keys in reverse order with extra whitespace: the texts
/// differ, the decoded state must not.
fn reordered(text: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(text).expect("a canonical child text");
    let map = value.as_object().expect("a flat child object");
    let mut parts = Vec::new();
    for (key, inner) in map.iter().rev() {
        let raw = serde_json::to_string(inner).expect("a compact value");
        parts.push(format!(" {key:?} : {raw} "));
    }
    format!("{{{}}}", parts.join(","))
}

/// A brand-new pair restored from the fixture file — the exact bootstrap
/// path a real startup takes with its one owned checkpoint file.
fn reopened(path: &Path, target: &str, cadence: u64) -> (ReachTracker, GapCursor) {
    let mut reach = ReachTracker::new(target);
    let mut gap = fresh(target, cadence);
    frame::restore_checkpoint(&mut reach, &mut gap, &read_file(path))
        .expect("the frame restores into the fresh pair");
    (reach, gap)
}

/// Every refused restore must keep both states and both canonical byte sets
/// exactly as they were.
fn reject_unchanged(
    reach: &mut ReachTracker,
    gap: &mut GapCursor,
    bytes: &[u8],
    expected: FrameCheckpointError,
    why: &str,
) {
    let state = debug_pair(reach, gap);
    let (reach_keys, gap_keys) = canonical_texts(reach, gap);
    assert_eq!(
        frame::restore_checkpoint(reach, gap, bytes),
        Err(expected),
        "{why}"
    );
    assert_eq!(debug_pair(reach, gap), state, "{why}");
    let (next_reach, next_gap) = canonical_texts(reach, gap);
    assert_eq!(next_reach, reach_keys, "{why}");
    assert_eq!(next_gap, gap_keys, "{why}");
}

/// No sentinel string or key appears anywhere in a decoded inner value, and
/// every object key is one of the codec's own known keys.
fn assert_clean(value: &serde_json::Value, allowed: &[&str], why: &str) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map {
                assert!(
                    allowed.contains(&key.as_str()),
                    "{why}: the key {key:?} is not one of the codec's own"
                );
                assert_no_seeds(key, why);
                assert_clean(inner, allowed, why);
            }
        }
        serde_json::Value::Array(values) => {
            values
                .iter()
                .for_each(|inner| assert_clean(inner, allowed, why));
        }
        serde_json::Value::String(text) => assert_no_seeds(text, why),
        _ => {}
    }
}

/// Checks one decoded string for every sentinel, decoded form included.
fn assert_no_seeds(text: &str, why: &str) {
    for seed in [SEED, TOKEN_SEED, KUBECONFIG_SEED] {
        assert!(!text.contains(seed), "{why}: a sentinel rode {text:?}");
    }
}

/// The live pair every unchanged-state proof starts from: a reached
/// baseline, two distinct bads (offline fact 1), a third bad left pending,
/// and a gap cursor holding last check 130k, then the captured locked pause.
fn latched() -> (ReachTracker, GapCursor) {
    let mut report = fixture_report();
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh(TARGET, CADENCE);
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent("the baseline", observe(&mut reach, &report, 500, 500));
    assert!(gap
        .record_check(TARGET, 500, CADENCE, 500)
        .expect("a check")
        .is_none());
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut reach, &report, 60_000, 60_500),
    );
    assert!(gap
        .record_check(TARGET, 60_000, CADENCE, 60_500)
        .expect("a check")
        .is_none());
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = expect_offline(observe(&mut reach, &report, 120_000, 120_500));
    assert_eq!(fact.occurrences, 1, "offline fact 1");
    assert!(!fact.initial, "the baseline read went before the streak");
    assert!(gap
        .record_check(TARGET, 120_000, CADENCE, 120_500)
        .expect("a check")
        .is_none());
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the third bad stays pending",
        observe(&mut reach, &report, 130_000, 130_500),
    );
    assert!(gap
        .record_check(TARGET, 130_000, CADENCE, 130_500)
        .unwrap()
        .is_none());
    assert!(
        gap.capture_cause(Some(locked())),
        "pause begins AFTER all helper checks"
    );
    (reach, gap)
}

/// The mandatory causal scenario over ONE owned fixture file: the reached
/// baseline with its first actual gap check, the two real bad checks that
/// confirm offline fact 1 (every actual gap check honest no gap), the
/// declared protected pause captured and saved — with no checks while it
/// holds — the restart into a new pair with a different configured cadence,
/// the present-day no-op captures, the reached check that confirms
/// BackOnline 2 and closes the locked 120k..600k gap, the consumed frame's
/// second restart, the replay that duplicates nothing, and the second flap
/// to facts 3 and 4 — each boundary saved and reopened through the same
/// real file, owner-only the whole way.
#[test]
fn a_single_owned_file_carries_the_causal_flap_history_1234_across_restarts() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    // The co-targeted baseline: one actual reached read, one actual gap
    // check at 0 — the initial baseline, never a gap from epoch zero.
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh(TARGET, CADENCE);
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent(
        "the baseline reached read",
        observe(&mut reach, &report, 0, 0),
    );
    assert!(
        gap.record_check(TARGET, 0, CADENCE, 0)
            .expect("a structured check")
            .is_none(),
        "the first ever check is the baseline"
    );

    // First real bad check at 60k: pending, and an honest no gap.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut reach, &report, 60_000, 60_500),
    );
    assert!(
        gap.record_check(TARGET, 60_000, CADENCE, 60_500)
            .expect("a structured check")
            .is_none(),
        "a 60k span is no gap"
    );

    // Second real bad check at 120k: offline fact 1, and still no gap.
    with_reach(&mut report, unauthorized_reach(SEED));
    let offline1 = expect_offline(observe(&mut reach, &report, 120_000, 120_500));
    assert_eq!(offline1.occurrences, 1, "mark 1");
    assert!(!offline1.initial, "the reached baseline went before");
    assert_eq!(offline1.source, ReachKind::Unauthorized, "{offline1:?}");
    assert!(
        gap.record_check(TARGET, 120_000, CADENCE, 120_500)
            .expect("a structured check")
            .is_none(),
        "a 60k span is no gap"
    );

    // The protected pause is declared: the captured locked history fills the
    // empty cause slot, and no check of any kind runs while it holds.
    assert!(
        gap.capture_cause(Some(locked())),
        "the pause cause fills the slot"
    );

    // Save the frame: the offline latch with mark 1 and the gap cursor's
    // last check 120k with the held locked pause leave through one file.
    let saved_reach = reach.checkpoint().expect("the latched reach export");
    let saved_gap = gap.checkpoint().expect("the paused gap export");
    let saved_state = debug_pair(&reach, &gap);
    let frame_bytes = frame::checkpoint(&reach, &gap).expect("a co-targeted export");
    write_first(&path, &frame_bytes);
    assert_eq!(
        read_file(&path),
        frame_bytes,
        "the saved bytes are the frame"
    );
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the first write is owner-only");

    // Restart into a NEW pair configured with a DIFFERENT positive cadence:
    // the restored states are inspected immediately, before any check.
    let (mut reach2, mut gap2) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(
        debug_pair(&reach2, &gap2),
        saved_state,
        "exact states, immediately"
    );
    assert_eq!(
        reach2.checkpoint().unwrap(),
        saved_reach,
        "the latch crosses"
    );
    assert_eq!(gap2.checkpoint().unwrap(), saved_gap, "the pause crosses");
    assert_eq!(
        gap2.last_checked_at(),
        Some(120_000),
        "the last actual check"
    );
    assert_eq!(
        gap2.effective_cadence_ms(),
        CADENCE,
        "the stored cadence, not the configured one"
    );

    // Still inside the declared pause: the factories that mint nothing stay
    // silent, a fresh capture attempt is a no-op, and nothing is queried.
    assert!(CapturedCause::capture_lock_pause(Some(false)).is_none());
    assert!(CapturedCause::capture_lock_pause(None).is_none());
    assert!(
        !gap2.capture_cause(Some(CapturedCause::capture_not_running())),
        "a new capture cannot replace the held historical cause"
    );

    // The pause ends: one actual reached check at 600k confirms BackOnline 2
    // and closes the locked gap 120k..600k, found_at independent, read true.
    with_reach(&mut report, ClusterReach::Reached);
    let online2 = expect_back_online(observe(&mut reach2, &report, 600_000, 600_750));
    assert_eq!(online2.occurrences, 2, "mark 2");
    let fact = gap2
        .record_check(TARGET, 600_000, CADENCE, 600_999)
        .expect("a structured check")
        .expect("the locked pause closes a qualified span");
    expect_gap_fact(
        "the locked span",
        fact,
        120_000,
        600_000,
        GapReason::Locked,
        600_999,
    );

    // Save the consumed frame and restart into a NEW pair again.
    let consumed = frame::checkpoint(&reach2, &gap2).expect("the consumed frame");
    rewrite(&path, &consumed);
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "the rewrite stays owner-only");
    let (mut reach3, mut gap3) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(
        frame::checkpoint(&reach3, &gap3).unwrap(),
        consumed,
        "the consumed frame re-exports identically"
    );

    // The already-recorded completion replayed: no duplicate fact on either
    // side: this replays the already-recorded completion, not a new read or
    // a cached view claimed to be a new physical check.
    expect_silent(
        "the replayed reached sample",
        observe(&mut reach3, &report, 600_000, 600_750),
    );
    assert!(
        gap3.record_check(TARGET, 600_000, CADENCE, 600_999)
            .expect("a structured check")
            .is_none(),
        "the replayed check is no stale gap duplicate"
    );

    // Second flap, first bad at 660k: pending; save and reopen at the
    // boundary.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the second flap's first bad",
        observe(&mut reach3, &report, 660_000, 660_500),
    );
    assert!(
        gap3.record_check(TARGET, 660_000, CADENCE, 660_500)
            .expect("a structured check")
            .is_none(),
        "a 60k span is no gap"
    );
    let pending_frame = frame::checkpoint(&reach3, &gap3).expect("the pending frame");
    rewrite(&path, &pending_frame);
    let (mut reach4, mut gap4) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(
        debug_pair(&reach4, &gap4),
        debug_pair(&reach3, &gap3),
        "the pending boundary crosses whole"
    );

    // Second real bad at 720k: offline fact 3; save and reopen again.
    with_reach(&mut report, unauthorized_reach(SEED));
    let offline3 = expect_offline(observe(&mut reach4, &report, 720_000, 720_500));
    assert_eq!(offline3.occurrences, 3, "mark 3");
    assert!(!offline3.initial, "{offline3:?}");
    assert!(
        gap4.record_check(TARGET, 720_000, CADENCE, 720_500)
            .expect("a structured check")
            .is_none(),
        "a 60k span is no gap"
    );
    let latched_frame = frame::checkpoint(&reach4, &gap4).expect("the third latch frame");
    rewrite(&path, &latched_frame);
    let (mut reach5, mut gap5) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(
        debug_pair(&reach5, &gap5),
        debug_pair(&reach4, &gap4),
        "the third latch crosses whole"
    );

    // The reached check at 780k confirms BackOnline 4, and the final
    // boundary save/reopen proves the whole history sits in the one file.
    with_reach(&mut report, ClusterReach::Reached);
    let online4 = expect_back_online(observe(&mut reach5, &report, 780_000, 780_500));
    assert_eq!(online4.occurrences, 4, "mark 4");
    assert!(
        gap5.record_check(TARGET, 780_000, CADENCE, 780_500)
            .expect("a structured check")
            .is_none(),
        "a 60k span is no gap"
    );
    let final_frame = frame::checkpoint(&reach5, &gap5).expect("the final frame");
    rewrite(&path, &final_frame);
    let (reach6, gap6) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(debug_pair(&reach6, &gap6), debug_pair(&reach5, &gap5));
    assert_eq!(frame::checkpoint(&reach6, &gap6).unwrap(), final_frame);
}

/// All four historical reasons restart through the owned frame and close
/// their own qualified spans with the typed reason, the exact bounds and
/// the caller's extreme `found_at`.
#[test]
fn all_four_historical_reasons_restart_through_the_owned_frame() {
    for (name, cause, reason, found_at) in [
        ("locked", locked(), GapReason::Locked, u64::MAX),
        (
            "not-running",
            CapturedCause::capture_not_running(),
            GapReason::NotRunning,
            0,
        ),
        (
            "store-refused",
            CapturedCause::capture_store_refused(),
            GapReason::StoreRefused,
            u64::MAX,
        ),
        (
            "target-off",
            CapturedCause::capture_target_off(),
            GapReason::TargetOff,
            0,
        ),
    ] {
        let dir = owned_dir();
        let path = fixture_path(&dir);
        let reach = ReachTracker::new(TARGET);
        let mut gap = fresh(TARGET, CADENCE);
        let baseline = gap
            .record_check(TARGET, 0, CADENCE, 0)
            .expect("a structured check");
        assert!(
            baseline.is_none(),
            "{name}: the first ever check is the baseline"
        );
        assert!(
            gap.capture_cause(Some(cause)),
            "{name}: the cause fills the slot"
        );
        let frame_bytes = frame::checkpoint(&reach, &gap).expect("a co-targeted export");
        write_first(&path, &frame_bytes);
        let (reach2, mut gap2) = reopened(&path, TARGET, CADENCE);
        assert_eq!(
            debug_pair(&reach2, &gap2),
            debug_pair(&reach, &gap),
            "{name}: the pair crosses the file whole"
        );
        let checked = if reason == GapReason::StoreRefused {
            3_600_000
        } else {
            181_000
        };
        let fact = gap2
            .record_check(TARGET, checked, CADENCE, found_at)
            .expect("a structured check")
            .unwrap_or_else(|| panic!("{name}: the held cause closes the qualified span"));
        expect_gap_fact(name, fact, 0, checked, reason, found_at);
    }
}

/// A cause captured before any actual check and a pending initial-TRUE
/// marker both cross the file: the reopened cursor's first ever check is
/// the honest None baseline (consuming the pre-first cause), and the
/// restored tracker's next distinct bad confirms occurrence 1 as initial.
#[test]
fn a_pre_first_cause_and_a_pending_initial_true_cross_the_file() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let mut report = fixture_report();

    // Reach: the very first accepted observation is bad → pending initial
    // TRUE. Gap: a locked cause captured before any actual check.
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh(TARGET, CADENCE);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent("the first ever bad", observe(&mut reach, &report, 0, 0));
    assert!(
        gap.capture_cause(Some(locked())),
        "the pre-first cause fills the slot"
    );
    let saved = debug_pair(&reach, &gap);
    write_first(
        &path,
        &frame::checkpoint(&reach, &gap).expect("a co-targeted export"),
    );

    // Restart: no check has ever been recorded, and the pending marker rode
    // the file whole.
    let (mut reach2, mut gap2) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(debug_pair(&reach2, &gap2), saved, "immediate exact states");
    assert_eq!(gap2.last_checked_at(), None, "no actual check yet");
    assert_eq!(
        gap2.effective_cadence_ms(),
        CADENCE,
        "the stored cadence over the configured one"
    );

    // The first ever actual check is the None baseline — never a gap from
    // epoch zero — and it consumes the pre-first cause.
    assert!(
        gap2.record_check(TARGET, 1_000, CADENCE, 1_000)
            .expect("a structured check")
            .is_none(),
        "the first ever check is the baseline"
    );

    // The replayed bad pair stays silent; the next distinct bad confirms
    // occurrence 1 as initial — the marker crossed the file.
    expect_silent("the replayed bad pair", observe(&mut reach2, &report, 0, 0));
    with_reach(&mut report, unauthorized_reach(SEED));
    let offline1 = expect_offline(observe(&mut reach2, &report, 2_000, 2_500));
    assert_eq!(offline1.occurrences, 1, "mark 1");
    assert!(
        offline1.initial,
        "the restored pending was the very first bad"
    );

    // The boundary saves and reopens: the replay states stay exact.
    rewrite(
        &path,
        &frame::checkpoint(&reach2, &gap2).expect("the boundary frame"),
    );
    let (mut reach3, mut gap3) = reopened(&path, TARGET, OTHER_CADENCE);
    expect_silent(
        "the replayed confirming pair",
        observe(&mut reach3, &report, 2_000, 2_500),
    );
    assert!(
        gap3.record_check(TARGET, 2_000, CADENCE, 2_500)
            .expect("a structured check")
            .is_none(),
        "a 1k span is no gap"
    );
}

/// Opaque clock extremes and the counter boundary restart without
/// trillions: a `u64::MAX` stamp and counter on the reach side, `0`/MAX
/// stamps and a `u64::MAX` cadence on the cursor side, all declared, all
/// exported, all restored exactly.
#[test]
fn opaque_extremes_and_the_max_counter_restart_without_trillions() {
    let dir = owned_dir();
    let path = fixture_path(&dir);

    // The maximum counter rides an odd-parity latch with a bad last pair;
    // the cursor holds a MAX stamp and a MAX cadence with a held cause.
    let reach_keys = reach_child(
        TARGET,
        "[18446744073709551615,\"unauthorized\"]",
        "false",
        true,
        u64::MAX,
    );
    let gap_keys = gap_child(TARGET, "18446744073709551615", u64::MAX, "\"locked\"");
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh(TARGET, CADENCE);
    reach
        .restore_checkpoint(reach_keys.as_bytes())
        .expect("a reachable state");
    gap.restore_checkpoint(gap_keys.as_bytes())
        .expect("a reachable state");
    write_first(
        &path,
        &frame::checkpoint(&reach, &gap).expect("a co-targeted export"),
    );
    let (reach2, gap2) = reopened(&path, TARGET, CADENCE);
    assert_eq!(
        debug_pair(&reach2, &gap2),
        debug_pair(&reach, &gap),
        "the extremes cross whole"
    );
    assert_eq!(reach2.checkpoint().unwrap(), reach_keys.as_bytes());
    assert_eq!(gap2.checkpoint().unwrap(), gap_keys.as_bytes());

    // The zero extremes: a reached pair at stamp 0 and a cursor stamped 0
    // with the smallest positive cadence and no cause.
    let reach_keys0 = reach_child(TARGET, "[0,\"reached\"]", "null", false, 2);
    let gap_keys0 = gap_child(TARGET, "0", 1, "null");
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh(TARGET, CADENCE);
    reach
        .restore_checkpoint(reach_keys0.as_bytes())
        .expect("a reachable state");
    gap.restore_checkpoint(gap_keys0.as_bytes())
        .expect("a reachable state");
    rewrite(
        &path,
        &frame::checkpoint(&reach, &gap).expect("a co-targeted export"),
    );
    let (reach2, gap2) = reopened(&path, TARGET, CADENCE);
    assert_eq!(
        debug_pair(&reach2, &gap2),
        debug_pair(&reach, &gap),
        "the zero extremes cross whole"
    );
    assert_eq!(reach2.checkpoint().unwrap(), reach_keys0.as_bytes());
    assert_eq!(gap2.checkpoint().unwrap(), gap_keys0.as_bytes());
}

/// Both `NoClusterWhy`s restart through the owned frame as distinct safe
/// keys — never collapsed into one class, never a diagnostic payload.
#[test]
fn both_no_cluster_whys_restart_as_distinct_safe_keys() {
    let mut texts = Vec::new();
    for why in [NoClusterWhy::NotProvisioned, NoClusterWhy::NotCached] {
        let dir = owned_dir();
        let path = fixture_path(&dir);
        let mut report = fixture_report();
        let mut reach = ReachTracker::new(TARGET);
        let gap = fresh(TARGET, CADENCE);
        with_reach(&mut report, no_cluster_reach(why));
        expect_silent(
            "a no-cluster read confirms nothing",
            observe(&mut reach, &report, 5_000, 5_000),
        );
        let frame_bytes = frame::checkpoint(&reach, &gap).expect("a co-targeted export");
        write_first(&path, &frame_bytes);
        let (reach2, gap2) = reopened(&path, TARGET, CADENCE);
        assert_eq!(
            debug_pair(&reach2, &gap2),
            debug_pair(&reach, &gap),
            "{why:?} crosses the file whole"
        );
        assert_eq!(frame::checkpoint(&reach2, &gap2).unwrap(), frame_bytes);
        texts.push(canonical_texts(&reach, &gap).0);
    }
    assert_ne!(texts[0], texts[1], "the two whys stay distinct safe keys");
    assert!(
        texts[0].contains("no_cluster_not_provisioned")
            && texts[1].contains("no_cluster_not_cached"),
        "each why rides its own flattened tag"
    );
}

/// Every strict-root refusal is a coded unit that changes nothing: each key
/// missing, null, mistyped, duplicated or unknown, non-JSON, truncated,
/// invalid UTF-8 and both out-of-band versions — with the corrupt file
/// itself never rewritten by a failed load.
#[test]
fn strict_root_bytes_fail_coded_and_change_nothing() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let (mut reach, mut gap) = latched();
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    let good = declared_frame(TARGET, &reach_text, &gap_text);
    assert_eq!(
        frame::checkpoint(&reach, &gap).unwrap(),
        good,
        "the canonical frame is the declared shape"
    );
    write_first(&path, &good);
    let reach_json = json_text(&reach_text);
    let gap_json = json_text(&gap_text);
    let versioned = |version: u32, reach: &str, gap: &str| {
        format!(
            r#"{{"version":{version},"target":"{TARGET}","reachKeys":{reach},"gapKeys":{gap}}}"#
        )
        .into_bytes()
    };
    let seeded_note = json_text(&format!("note {SEED}"));
    let mut cases: Vec<(&str, Vec<u8>, FrameCheckpointError)> = vec![
        (
            "missing version",
            format!(r#"{{"target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json}}}"#)
                .into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "missing target",
            format!(r#"{{"version":1,"reachKeys":{reach_json},"gapKeys":{gap_json}}}"#).into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "missing reachKeys",
            format!(r#"{{"version":1,"target":"{TARGET}","gapKeys":{gap_json}}}"#).into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "missing gapKeys",
            format!(r#"{{"version":1,"target":"{TARGET}","reachKeys":{reach_json}}}"#).into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "null version",
            format!(r#"{{"version":null,"target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json}}}"#)
                .into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "null target",
            format!(
                r#"{{"version":1,"target":null,"reachKeys":{reach_json},"gapKeys":{gap_json}}}"#
            )
            .into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "null reachKeys",
            versioned(1, "null", &gap_json),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "null gapKeys",
            versioned(1, &reach_json, "null"),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "string version",
            format!(
                r#"{{"version":"1","target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json}}}"#
            )
            .into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "numeric reachKeys",
            versioned(1, "5", &gap_json),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "numeric gapKeys",
            versioned(1, &reach_json, "7"),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "boolean gapKeys",
            versioned(1, &reach_json, "true"),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "unknown root field",
            format!(
                r#"{{"version":1,"target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json},"operatorNote":{seeded_note}}}"#
            )
            .into_bytes(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "version two",
            versioned(2, &reach_json, &gap_json),
            FrameCheckpointError::UnsupportedVersion,
        ),
        (
            "version beyond the u8 range",
            versioned(300, &reach_json, &gap_json),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "non-JSON bytes",
            b"clearly not json".to_vec(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "truncated frame",
            good[..good.len() - 1].to_vec(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "invalid UTF-8",
            vec![0x7b, 0xff, 0x7d],
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "empty bytes",
            Vec::new(),
            FrameCheckpointError::InvalidEncoding,
        ),
    ];
    // Duplicate root keys with their SAME values: the raw text carries both
    // occurrences, which a Value round-trip would hide.
    let duplicate_version = format!(
        r#"{{"version":1,"version":1,"target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json}}}"#
    );
    assert_eq!(
        duplicate_version.matches(r#""version""#).count(),
        2,
        "precondition: both version occurrences are present raw"
    );
    cases.push((
        "duplicate version key",
        duplicate_version.into_bytes(),
        FrameCheckpointError::InvalidEncoding,
    ));
    let duplicate_gap = format!(
        r#"{{"version":1,"target":"{TARGET}","reachKeys":{reach_json},"gapKeys":{gap_json},"gapKeys":{gap_json}}}"#
    );
    assert_eq!(
        duplicate_gap.matches(r#""gapKeys""#).count(),
        2,
        "precondition: both gapKeys occurrences are present raw"
    );
    cases.push((
        "duplicate gapKeys key",
        duplicate_gap.into_bytes(),
        FrameCheckpointError::InvalidEncoding,
    ));
    for (why, bytes, expected) in cases {
        reject_unchanged(&mut reach, &mut gap, &bytes, expected, why);
    }

    // A corrupt file load rewrites nothing: the bytes stay corrupt on disk,
    // no fresh default is written over them.
    let corrupt = b"{not json";
    rewrite(&path, corrupt);
    reject_unchanged(
        &mut reach,
        &mut gap,
        &read_file(&path),
        FrameCheckpointError::InvalidEncoding,
        "the corrupt file bytes",
    );
    assert_eq!(
        read_file(&path),
        corrupt.to_vec(),
        "the failed load rewrote nothing"
    );
}

/// The pair is target-bound in both directions: a mismatched current pair
/// refuses export and restore, a foreign header never binds the frame to
/// two different component targets, and an individually foreign child is
/// refused by its own strict codec.
#[test]
fn the_pair_is_target_bound_on_export_and_restore() {
    // Export refuses a tracker and cursor that do not currently co-target.
    let reach = ReachTracker::new(TARGET);
    let gap = fresh("wi733-elsewhere", CADENCE);
    assert_eq!(
        frame::checkpoint(&reach, &gap),
        Err(FrameCheckpointError::TargetMismatch),
        "the export binds the pair"
    );

    // Restore refuses a mismatched current pair even with its own valid
    // frame, and changes nothing.
    let matched = ReachTracker::new(TARGET);
    let matched_gap = fresh(TARGET, CADENCE);
    let own_frame = frame::checkpoint(&matched, &matched_gap).expect("a co-targeted export");
    let mut reach = ReachTracker::new(TARGET);
    let mut gap = fresh("wi733-elsewhere", CADENCE);
    reject_unchanged(
        &mut reach,
        &mut gap,
        &own_frame,
        FrameCheckpointError::TargetMismatch,
        "the mismatched current pair",
    );
    // Each child matches its OWN current target, so child target guards alone
    // cannot prove the current pair co-targets. Either header must be refused.
    let (own_a, own_b) = canonical_texts(&reach, &gap);
    for header in [TARGET, "wi733-elsewhere"] {
        reject_unchanged(
            &mut reach,
            &mut gap,
            &declared_frame(header, &own_a, &own_b),
            FrameCheckpointError::TargetMismatch,
            "two individually matching different targets",
        );
    }

    // A fresh pair, for the child-level cases.
    let (mut reach, mut gap) = (ReachTracker::new(TARGET), fresh(TARGET, CADENCE));
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);

    // A foreign header is refused before any child is touched.
    let foreign_header = declared_frame("wi733-elsewhere", &reach_text, &gap_text);
    reject_unchanged(
        &mut reach,
        &mut gap,
        &foreign_header,
        FrameCheckpointError::TargetMismatch,
        "the foreign header",
    );

    // An individually foreign reach child: the header agrees, the child
    // does not — its own strict codec refuses it.
    let foreign_reach = declared_frame(
        TARGET,
        &reach_child("wi733-elsewhere", "null", "null", false, 0),
        &gap_text,
    );
    reject_unchanged(
        &mut reach,
        &mut gap,
        &foreign_reach,
        FrameCheckpointError::TargetMismatch,
        "the foreign reach child",
    );

    // An individually foreign gap child, likewise.
    let foreign_gap = declared_frame(
        TARGET,
        &reach_text,
        &gap_child("wi733-elsewhere", "null", CADENCE, "null"),
    );
    reject_unchanged(
        &mut reach,
        &mut gap,
        &foreign_gap,
        FrameCheckpointError::TargetMismatch,
        "the foreign gap child",
    );
    assert_eq!(
        frame::checkpoint(&reach, &gap).unwrap(),
        declared_frame(TARGET, &reach_text, &gap_text),
        "nothing changed: the canonical frame"
    );
}

/// Corrupt children fail coded inside the frame — duplicated same-value
/// fields (present verbatim in the raw texts, which a Value round-trip
/// would hide), malformed and missing-key texts, enum-object class and
/// cause forms, unknown tags, a zero cadence and an impossible parity —
/// and the valid-reach/bad-gap and bad-reach/valid-gap draft orders both
/// leave the live caller pair untouched.
#[test]
fn corrupt_children_fail_coded_inside_the_frame_and_advance_nothing() {
    // Against a fresh pair, where every valid child would be adopted: only
    // genuinely corrupt children can fail.
    let (mut reach, mut gap) = (ReachTracker::new(TARGET), fresh(TARGET, CADENCE));
    let fresh_reach = reach_child(TARGET, "null", "null", false, 0);
    let fresh_gap = gap_child(TARGET, "null", CADENCE, "null");
    let duplicate_reach = with_duplicate_key(&fresh_reach, "occurrences");
    assert_eq!(
        duplicate_reach.matches(r#""occurrences""#).count(),
        2,
        "precondition: both reach occurrences are present raw"
    );
    let duplicate_gap = with_duplicate_key(&fresh_gap, "capturedCause");
    assert_eq!(
        duplicate_gap.matches(r#""capturedCause""#).count(),
        2,
        "precondition: both gap capturedCause occurrences are present raw"
    );
    let missing_pending = format!(
        r#"{{"version":1,"target":"{TARGET}","lastObservation":null,"offlineEmitted":false,"occurrences":0}}"#
    );
    let missing_cause = format!(
        r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":{CADENCE}}}"#
    );
    let cases: Vec<(&str, String, String, FrameCheckpointError)> = vec![
        (
            "a duplicated same-value reach key",
            duplicate_reach,
            fresh_gap.clone(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "malformed reach text",
            "not json".to_string(),
            fresh_gap.clone(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "a missing nullable reach key",
            missing_pending,
            fresh_gap.clone(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "an enum-object reach class",
            reach_child(TARGET, r#"[1000,{"unreachable":null}]"#, "false", false, 0),
            fresh_gap.clone(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "an unknown reach class tag",
            reach_child(TARGET, r#"[1000,"out_of_office"]"#, "false", false, 0),
            fresh_gap.clone(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "an impossible reach parity",
            reach_child(TARGET, "null", "null", true, 1),
            fresh_gap.clone(),
            FrameCheckpointError::InvalidState,
        ),
        (
            "a duplicated same-value gap key",
            fresh_reach.clone(),
            duplicate_gap,
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "malformed gap text",
            fresh_reach.clone(),
            "not json".to_string(),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "a missing nullable gap key",
            fresh_reach.clone(),
            missing_cause,
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "an enum-object gap cause",
            fresh_reach.clone(),
            gap_child(TARGET, "null", CADENCE, r#"{"locked":null}"#),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "an unknown gap cause tag",
            fresh_reach.clone(),
            gap_child(TARGET, "null", CADENCE, r#""vacation""#),
            FrameCheckpointError::InvalidEncoding,
        ),
        (
            "a zero cadence",
            fresh_reach.clone(),
            gap_child(TARGET, "null", 0, r#""locked""#),
            FrameCheckpointError::InvalidState,
        ),
    ];
    for (why, reach_keys, gap_keys, expected) in cases {
        reject_unchanged(
            &mut reach,
            &mut gap,
            &declared_frame(TARGET, &reach_keys, &gap_keys),
            expected,
            why,
        );
    }

    // Against the live pair: a valid reach draft restores locally, the bad
    // gap refuses, and the caller still advances nothing — and the inverse
    // order refuses before the gap draft is touched.
    let (mut live_reach, mut live_gap) = latched();
    let (reach_text, gap_text) = canonical_texts(&live_reach, &live_gap);
    reject_unchanged(
        &mut live_reach,
        &mut live_gap,
        &declared_frame(
            TARGET,
            &reach_text,
            &with_duplicate_key(&gap_text, "capturedCause"),
        ),
        FrameCheckpointError::InvalidEncoding,
        "a valid reach draft then a bad gap",
    );
    reject_unchanged(
        &mut live_reach,
        &mut live_gap,
        &declared_frame(
            TARGET,
            &with_duplicate_key(&reach_text, "occurrences"),
            &gap_text,
        ),
        FrameCheckpointError::InvalidEncoding,
        "a bad reach draft first",
    );
    // A valid first component must actually CHANGE a fresh draft, otherwise
    // an incorrect early commit would be invisible to reject_unchanged.
    let mut probe_reach = ReachTracker::new(TARGET);
    let fresh_reach_state = format!("{probe_reach:?}");
    probe_reach
        .restore_checkpoint(reach_text.as_bytes())
        .unwrap();
    assert_ne!(format!("{probe_reach:?}"), fresh_reach_state);
    let mut probe_gap = fresh(TARGET, CADENCE);
    let fresh_gap_state = format!("{probe_gap:?}");
    probe_gap.restore_checkpoint(gap_text.as_bytes()).unwrap();
    assert_ne!(format!("{probe_gap:?}"), fresh_gap_state);
    for (r, g) in [
        (
            reach_text.clone(),
            with_duplicate_key(&gap_text, "capturedCause"),
        ),
        (
            with_duplicate_key(&reach_text, "occurrences"),
            gap_text.clone(),
        ),
    ] {
        let mut receiver_reach = ReachTracker::new(TARGET);
        let mut receiver_gap = fresh(TARGET, CADENCE);
        reject_unchanged(
            &mut receiver_reach,
            &mut receiver_gap,
            &declared_frame(TARGET, &r, &g),
            FrameCheckpointError::InvalidEncoding,
            "changing local component then paired failure",
        );
    }
}

/// A live pair never rolls back: every different valid state — older,
/// newer, the same counter with moved stamps, a dropped pending marker, a
/// different held cause, a different cadence — is refused wholesale, while
/// the same decoded values in reordered, whitespace-different texts are the
/// accepted idempotent re-restore.
#[test]
fn a_live_pair_never_rolls_back_and_identical_values_stay_idempotent() {
    let (mut reach, mut gap) = latched();
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    let canonical = frame::checkpoint(&reach, &gap).expect("the live frame");
    let cases: Vec<(&str, String, String)> = vec![
        (
            "an older fresh pair",
            reach_child(TARGET, "null", "null", false, 0),
            gap_child(TARGET, "null", CADENCE, "null"),
        ),
        (
            "a newer counter",
            reach_child(TARGET, "[140000,\"unauthorized\"]", "false", true, 3),
            gap_child(TARGET, "140000", CADENCE, "null"),
        ),
        (
            "the same counter with moved stamps",
            reach_child(TARGET, "[131000,\"unreachable\"]", "false", true, 1),
            gap_child(TARGET, "130000", CADENCE, "null"),
        ),
        (
            "the pending marker dropped",
            reach_child(TARGET, "[130000,\"unreachable\"]", "null", true, 1),
            gap_child(TARGET, "130000", CADENCE, "\"locked\""),
        ),
        (
            "a different held cause",
            reach_child(TARGET, "[130000,\"unreachable\"]", "false", true, 1),
            gap_child(TARGET, "130000", CADENCE, "\"not_running\""),
        ),
        (
            "a different cadence",
            reach_child(TARGET, "[130000,\"unreachable\"]", "false", true, 1),
            gap_child(TARGET, "130000", 90_000, "\"locked\""),
        ),
    ];
    for (why, reach_keys, gap_keys) in cases {
        reject_unchanged(
            &mut reach,
            &mut gap,
            &declared_frame(TARGET, &reach_keys, &gap_keys),
            FrameCheckpointError::InvalidState,
            why,
        );
    }

    // The same decoded values, reordered and padded: accepted, state
    // identical, canonical bytes stable — the opaque text is not identity.
    let reordered_reach = reordered(&reach_text);
    let reordered_gap = reordered(&gap_text);
    assert_ne!(reordered_reach, reach_text, "the texts genuinely differ");
    frame::restore_checkpoint(
        &mut reach,
        &mut gap,
        &declared_frame(TARGET, &reordered_reach, &reordered_gap),
    )
    .expect("identical decoded values");
    assert_eq!(
        frame::checkpoint(&reach, &gap).unwrap(),
        canonical,
        "the canonical bytes are unchanged"
    );
}

#[test]
fn an_unused_component_can_bootstrap_while_the_live_component_stays_identical() {
    let mut report = fixture_report();
    let mut reach = ReachTracker::new(TARGET);
    expect_silent(
        "a live reached baseline",
        observe(&mut reach, &report, 0, 0),
    );
    let reach_state = format!("{reach:?}");
    let mut gap = fresh(TARGET, OTHER_CADENCE);
    let mut saved_gap = fresh(TARGET, CADENCE);
    assert!(saved_gap.capture_cause(Some(CapturedCause::capture_target_off())));
    let (r, g) = canonical_texts(&reach, &saved_gap);
    frame::restore_checkpoint(&mut reach, &mut gap, &declared_frame(TARGET, &r, &g)).unwrap();
    assert_eq!(format!("{reach:?}"), reach_state);
    assert_eq!(format!("{gap:?}"), format!("{saved_gap:?}"));

    let mut fresh_reach = ReachTracker::new(TARGET);
    let mut live_gap = fresh(TARGET, CADENCE);
    assert!(live_gap
        .record_check(TARGET, 0, CADENCE, 0)
        .unwrap()
        .is_none());
    let gap_state = format!("{live_gap:?}");
    let mut saved_reach = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "a saved initial pending",
        observe(&mut saved_reach, &report, 0, 0),
    );
    let (r, g) = canonical_texts(&saved_reach, &live_gap);
    frame::restore_checkpoint(
        &mut fresh_reach,
        &mut live_gap,
        &declared_frame(TARGET, &r, &g),
    )
    .unwrap();
    assert_eq!(format!("{fresh_reach:?}"), format!("{saved_reach:?}"));
    assert_eq!(format!("{live_gap:?}"), gap_state);
}

/// Seeded words never reach the frame or a refusal debug: the real FSM runs
/// with sentinels in every [`UiError`] field and map key, the frame's four
/// root keys are checked by name, the opaque child texts are decoded (raw
/// double-escaped absence is no proof) and recursed over strings AND keys
/// against the codecs' own known key sets, and every malicious frame
/// refuses with a coded debug that echoes nothing.
#[test]
fn seeded_words_never_reach_the_frame_or_a_refusal_debug() {
    let dir = owned_dir();
    let path = fixture_path(&dir);
    let diagnostic = serde_json::to_value(seeded_error(SEED)).unwrap();
    let (field_key, field_value) = diagnostic["fields"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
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
    let (reach, gap) = latched();
    let frame_bytes = frame::checkpoint(&reach, &gap).expect("a co-targeted export");
    write_first(&path, &frame_bytes);
    let disk = read_file(&path);
    assert_eq!(
        disk, frame_bytes,
        "privacy checks inspect reopened FILE bytes"
    );
    let (loaded_reach, loaded_gap) = reopened(&path, TARGET, OTHER_CADENCE);
    assert_eq!(
        debug_pair(&loaded_reach, &loaded_gap),
        debug_pair(&reach, &gap)
    );
    assert_eq!(
        canonical_texts(&loaded_reach, &loaded_gap),
        canonical_texts(&reach, &gap)
    );
    let root: serde_json::Value =
        serde_json::from_slice(&disk).expect("the reopened frame decodes");
    let map = root.as_object().expect("a JSON object");
    let keys: Vec<&str> = map.keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 4, "no extra root key: {keys:?}");
    for key in ["version", "target", "reachKeys", "gapKeys"] {
        assert!(
            keys.contains(&key),
            "the root key {key} is present: {keys:?}"
        );
    }
    assert_no_seeds(
        map["target"].as_str().expect("the header target"),
        "the header target",
    );

    // Decode the opaque texts, then recurse over the inner values.
    let reach_inner: serde_json::Value =
        serde_json::from_str(map["reachKeys"].as_str().expect("the reach text"))
            .expect("the reach child decodes");
    let gap_inner: serde_json::Value =
        serde_json::from_str(map["gapKeys"].as_str().expect("the gap text"))
            .expect("the gap child decodes");
    assert_clean(&reach_inner, REACH_KEYS_ALLOWED, "the reach child");
    assert_clean(&gap_inner, GAP_KEYS_ALLOWED, "the gap child");
    let tag = reach_inner["lastObservation"]
        .as_array()
        .expect("an observation pair")[1]
        .as_str()
        .expect("a string class tag");
    assert!(
        CLASS_TAGS.contains(&tag),
        "a known safe class tag, got {tag:?}"
    );
    let cause = gap_inner["capturedCause"].as_str().expect("the cause tag");
    assert!(
        CAUSE_TAGS.contains(&cause),
        "a known cause tag, got {cause:?}"
    );

    // Malicious frames refuse with coded debug only: an unknown root field,
    // unknown child fields, and unknown class and cause tags carrying the
    // seeded words where a serde echo would repeat them.
    let (mut live_reach, mut live_gap) = latched();
    let before_state = debug_pair(&live_reach, &live_gap);
    let before_keys = canonical_texts(&live_reach, &live_gap);
    let (reach_text, gap_text) = canonical_texts(&live_reach, &live_gap);
    let seeded_note = json_text(&format!("note {SEED} {TOKEN_SEED} {KUBECONFIG_SEED}"));
    let malicious: Vec<(&str, Vec<u8>)> = vec![
        (
            "an unknown root field",
            format!(
                r#"{{"version":1,"target":"{TARGET}","reachKeys":{},"gapKeys":{},"operatorNote":{seeded_note}}}"#,
                json_text(&reach_text),
                json_text(&gap_text)
            )
            .into_bytes(),
        ),
        (
            "an unknown reach field",
            declared_frame(
                TARGET,
                &with_unknown_child_field(&reach_text),
                &gap_text,
            ),
        ),
        (
            "an unknown gap field",
            declared_frame(
                TARGET,
                &reach_text,
                &with_unknown_child_field(&gap_text),
            ),
        ),
        (
            "an unknown class tag",
            declared_frame(
                TARGET,
                &reach_child(TARGET, &format!("[1000,\"{SEED}\"]"), "false", false, 0),
                &gap_text,
            ),
        ),
        (
            "an unknown cause tag",
            declared_frame(
                TARGET,
                &reach_text,
                &gap_child(TARGET, "null", CADENCE, &format!("\"{SEED}\"")),
            ),
        ),
    ];
    for (why, bytes) in malicious {
        let error =
            frame::restore_checkpoint(&mut live_reach, &mut live_gap, &bytes).expect_err(why);
        let debug = format!("{error:?}");
        assert_no_seeds(&debug, why);
        assert_eq!(debug_pair(&live_reach, &live_gap), before_state);
        assert_eq!(canonical_texts(&live_reach, &live_gap), before_keys);
    }
    // Put both shapes at rejected NAMES and TAGS, where a serde error could
    // echo the input rather than merely the fixed name of an ignored value.
    let payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let root_named = format!(
        r#"{{"version":1,"target":"{TARGET}","reachKeys":{},"gapKeys":{},{}:0}}"#,
        json_text(&reach_text),
        json_text(&gap_text),
        json_text(&payload),
    )
    .into_bytes();
    let bad_reach_tag = reach_child(
        TARGET,
        &format!("[1000,{}]", json_text(&payload)),
        "false",
        false,
        0,
    );
    let bad_gap_tag = gap_child(TARGET, "null", CADENCE, &json_text(&payload));
    for input in [
        root_named,
        declared_frame(TARGET, &bad_reach_tag, &gap_text),
        declared_frame(TARGET, &reach_text, &bad_gap_tag),
    ] {
        let err = frame::restore_checkpoint(&mut live_reach, &mut live_gap, &input).unwrap_err();
        assert_eq!(err, FrameCheckpointError::InvalidEncoding);
        assert_no_seeds(&format!("{err:?}"), "rejected seeded name/tag");
        assert_eq!(debug_pair(&live_reach, &live_gap), before_state);
        assert_eq!(canonical_texts(&live_reach, &live_gap), before_keys);
    }
}

/// The export is byte-stable, touches no source state, carries exactly the
/// four-key envelope shape with the children's texts embedded, and an
/// idempotent restore of a live pair records and emits nothing.
#[test]
fn export_is_byte_stable_and_touches_no_source() {
    let (mut reach, mut gap) = latched();
    let state = debug_pair(&reach, &gap);
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    let first = frame::checkpoint(&reach, &gap).expect("the live frame");
    let second = frame::checkpoint(&reach, &gap).expect("the live frame again");
    assert_eq!(first, second, "the export is byte-stable");
    assert_eq!(debug_pair(&reach, &gap), state, "an export mutates nothing");
    assert_eq!(
        String::from_utf8(first.clone()).unwrap(),
        format!(
            r#"{{"version":1,"target":"{TARGET}","reachKeys":{},"gapKeys":{}}}"#,
            json_text(&reach_text),
            json_text(&gap_text)
        ),
        "exactly the four-key envelope, children embedded as texts"
    );

    // The fresh pair's export is the same declared shape with fresh texts.
    let fresh_reach = ReachTracker::new(TARGET);
    let fresh_gap = fresh(TARGET, CADENCE);
    let (fresh_reach_text, fresh_gap_text) = canonical_texts(&fresh_reach, &fresh_gap);
    assert_eq!(
        frame::checkpoint(&fresh_reach, &fresh_gap).unwrap(),
        declared_frame(TARGET, &fresh_reach_text, &fresh_gap_text),
        "the fresh frame is the declared shape"
    );

    // An idempotent restore of the live pair: nothing recorded, nothing
    // emitted, every field and byte unchanged.
    frame::restore_checkpoint(&mut reach, &mut gap, &first).expect("identical values");
    assert_eq!(
        debug_pair(&reach, &gap),
        state,
        "the restore changes nothing"
    );
    assert_eq!(frame::checkpoint(&reach, &gap).unwrap(), first);
}
