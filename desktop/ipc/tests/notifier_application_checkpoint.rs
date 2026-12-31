// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application checkpoint leaf (WI-763), pinned from outside the app crate
//! like [`notifier_applications`]: the [`AppTracker`]'s private child codec —
//! auto-loaded through the same `#[path]` harness — exports and restores the
//! tracker's last-known row map (the CR identity and the three raw occurrence
//! marks per row) as a versioned, key-only V1 format, and this file drives the
//! real diff machine through actual owned fixture files under the git-ignored
//! `desktop/target`.
//!
//! Pinned rules: the capsule carries exactly three required root keys —
//! `version`, `target` and `lastKnown` (`null` is the never-comparable fresh
//! state, `[]` is the known-empty one, and the two are never the same
//! capsule) — and each row exactly five required camelCase keys, the
//! identity pair plus `heldSince`, `ledgerFirstSeen` and `ledgerLastSeen`,
//! all three marks required and nullable, nonempty and OPAQUE raw strings
//! (whitespace allowed, never trimmed, parsed or aged here). A row carries a
//! hold or a full ledger pair, a ledger pair is always both marks or
//! neither, and the same complete identity twice — even under different
//! marks — is no decodable map. `ledgerLastSeen` is essential persisted
//! context: it feeds Core's 24 h horizon after a restart, so it is never
//! dropped as a non-identity. Unknown fields (including a poisoned key in
//! otherwise valid JSON), duplicate keys, positional arrays and wrong types
//! fail closed; a restore is bootstrap-only (fresh adopts the exact decoded
//! map, a tracker holding any knowledge accepts only its identically decoded
//! map back, row order aside), the target gate stands between the full
//! validation and the one atomic commit, and every error leaves the whole
//! state and the export bytes untouched.
//!
//! The restart scenarios prove what the file is FOR, through REAL owned
//! 0600 files written from actual tracker exports and reopened into
//! brand-new trackers whose FULL state (derived Debug) and canonical keys
//! are inspected BEFORE any observation: the first-known-bad silent baseline
//! belongs to a null file only, never to a known-empty file; a ledger
//! occurrence whose FIRST identity changes under the same hold stays
//! absorbed across the file so the later clearance recovers alone; a partial
//! read's merged marks, retained channels and retained rows survive it so
//! the later `Reached` empty read recovers honestly, naming the PRIOR
//! channel; and a ledger-only row's `ledgerLastSeen` drives Core's strict
//! whole-second horizon boundary — exactly at, +999 ms inside (floored),
//! one second past and one second short — through a real reopened tracker,
//! with `found_at` a decoy. Unknown and unkeyable reads retain every known
//! key before and after the file, seeded diagnostics (reason and message
//! words, registrations, a full UI-error payload with ACTUAL map keys) never
//! reach the bytes — checked in the DECODED JSON, not only as raw
//! fragments — and `found_at` `0` and [`u64::MAX`] ride every fact.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, LedgerProblem, ProblemApp, PROBLEM_HORIZON_HOURS,
    PROBLEM_HORIZON_SECS,
};
use apprafter_core::status::{Section, StatusReport};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;
use jiff::Timestamp;

#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

use applications::{
    AppBatch, AppCheckpointError, AppTracker, Comparison, DegradedFact, OccurrenceSource,
    RecoveryReason, TargetMismatch, UncomparableReason,
};
use inputs::project_reading;

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker, a reading and a capsule agree without invention.
const TARGET: &str = "fixture-prod";
/// A second target for the mismatch proof.
const OTHER: &str = "fixture-dr";
/// The held row's raw `lastTransitionTime`.
const MARK_A: &str = "2026-10-16T10:00:00Z";
/// The same instant as mark A in another spelling: a different raw string,
/// and so a different mark for every purpose of this capsule.
const MARK_A_RESPELLED: &str = "2026-10-16T10:00:00+00:00";
/// The padded spelling of mark A: the whitespace is part of the identity.
const MARK_A_PADDED: &str = "  2026-10-16T10:00:00Z  ";
/// A pure-whitespace raw mark: three spaces, nonempty, never trimmed.
const MARK_SPACES: &str = "   ";
/// The ledger row's raw `firstSeen` (FIRST1 in the scenarios below).
const LEDGER_FIRST: &str = "2026-10-16T09:00:00Z";
/// The ledger row's raw `lastSeen` at the first keyed read (LAST1).
const MARK_L1: &str = "2026-10-16T09:30:00Z";
/// A genuinely different ledger occurrence identity (FIRST2), the one the
/// same hold must absorb.
const LEDGER_FIRST2: &str = "2026-10-16T09:35:00Z";
/// The matching raw `lastSeen` of the FIRST2 occurrence.
const MARK_L2: &str = "2026-10-16T09:45:00Z";
/// A third ledger identity for the mixed-facts control.
const LEDGER_FIRST3: &str = "2026-10-16T09:50:00Z";
/// The matching raw `lastSeen` of the FIRST3 occurrence.
const MARK_L3: &str = "2026-10-16T09:55:00Z";
/// The horizon row's raw `lastSeen`: the stamp Core's whole-second age is
/// measured against at exactly, +999 ms inside, one second past and one
/// second short of the 24 h horizon.
const HORIZON_LAST: &str = "2026-10-16T09:00:00Z";
/// A synthetic diagnostic seed a real [`UiError`] payload and the scripted
/// cause words carry; the saved capsule keys must never repeat it, and
/// neither may a schema error's debug output.
const SEED: &str = "confidential-seed-763-words";
/// Synthetic token-shaped sentinel, not a credential.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTc2My1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
/// Synthetic kubeconfig-shaped sentinel, not a credential.
const KUBECONFIG_SEED: &str =
    "apiVersion: v1\nkind: Config\nusers:\n- name: wi763-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";
/// Fragments of the sentinels without a JSON-escapable byte, so both a raw
/// byte scan and the DECODED key/value walk cannot miss a spelling ("no
/// escaped absence").
const PRIVACY_FRAGMENTS: [&str; 5] = [
    SEED,
    TOKEN_SEED,
    "wi763-synthetic",
    "NOT_A_REAL_TOKEN",
    "NOT_A_REAL_SIGNATURE",
];

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything known
/// and clean). Synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A known apps rollup carrying exactly the given rows.
fn rollup(problems: Vec<ProblemApp>) -> AppRollup {
    AppRollup {
        checked: problems.len() as u32,
        problems,
        pinned: Vec::new(),
        naming_failed: false,
        window_hours: PROBLEM_HORIZON_HOURS,
    }
}

/// Scripted input: overwrite the apps section with the given rollup.
fn with_apps(report: &mut StatusReport, apps: AppRollup) {
    report.apps = Section::Read { value: apps };
}

/// Scripted input: the apps section was asked for and refused — the WHOLE
/// [`UiError`] payload is seeded: code, message, help, causes AND actual
/// seeded map keys and values. The input preconditions are asserted here, so
/// every user of this fixture knows the payload was really there.
fn with_apps_not_read(report: &mut StatusReport) {
    let payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    report.apps = Section::NotRead {
        error: UiError {
            code: Some(payload.clone()),
            message: payload.clone(),
            help: Some(payload.clone()),
            causes: vec![payload.clone()],
            fields: std::collections::BTreeMap::from([
                (
                    format!("fields.{SEED}"),
                    serde_json::Value::String(TOKEN_SEED.to_string()),
                ),
                (
                    "fields.kubeconfig".to_string(),
                    serde_json::Value::String(KUBECONFIG_SEED.to_string()),
                ),
            ]),
        },
    };
    if let Section::NotRead { error } = &report.apps {
        assert!(
            error.fields.contains_key(&format!("fields.{SEED}"))
                && error.fields.contains_key("fields.kubeconfig"),
            "the seeded map keys are actual input: {:?}",
            error.fields.keys().collect::<Vec<_>>()
        );
        assert!(
            error.code.as_deref() == Some(payload.as_str())
                && error.message == payload
                && error.help.as_deref() == Some(payload.as_str())
                && error.causes == vec![payload.clone()],
            "every seeded error field rides the actual input"
        );
    }
}

/// Scripted input: the apps section was never asked.
fn with_apps_not_checked(report: &mut StatusReport) {
    report.apps = Section::NotChecked;
}

/// Scripted input: a 401 stopped the read early — a partial reach that still
/// carries known positive facts.
fn with_partial_reach(report: &mut StatusReport) {
    use apprafter_core::cluster::ClusterReach;
    report.reach = ClusterReach::Unauthorized {
        error: UiError {
            code: Some(SEED.to_string()),
            message: SEED.to_string(),
            help: None,
            causes: Vec::new(),
            fields: std::collections::BTreeMap::new(),
        },
    };
}

/// One actual [`HeldReconcile`] with a raw, nonempty `since` mark.
fn held(since: &str, reason: &str, message: &str) -> HeldReconcile {
    HeldReconcile {
        reason: reason.to_string(),
        message: message.to_string(),
        since: Some(since.to_string()),
    }
}

/// One actual [`HeldReconcile`] whose channel is present but carries no
/// mark: the row is unkeyable, a state no capsule may name.
fn held_without_mark() -> HeldReconcile {
    HeldReconcile {
        reason: SEED.to_string(),
        message: SEED.to_string(),
        since: None,
    }
}

/// One actual [`LedgerProblem`] with raw, nonempty occurrence marks.
fn ledger(first: &str, last: &str, reason: &str, message: &str) -> LedgerProblem {
    LedgerProblem {
        reason: reason.to_string(),
        message: message.to_string(),
        first_seen: Some(first.to_string()),
        last_seen: last.to_string(),
        count: 1,
    }
}

/// One actual [`ProblemApp`]: namespace and name always present here.
fn problem(
    namespace: &str,
    name: &str,
    held: Option<HeldReconcile>,
    newest: Option<LedgerProblem>,
) -> ProblemApp {
    let ledger_count = u32::from(newest.is_some());
    ProblemApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        registration: None,
        held,
        newest,
        ledger_count,
    }
}

/// The tests' held row (namespace `shop`, name `shop-1`).
fn held_row() -> ProblemApp {
    problem("shop", "shop-1", Some(held(MARK_A, SEED, SEED)), None)
}

/// The tests' ledger-only row (namespace `shop`, name `shop-2`).
fn ledger_row(first: &str, last: &str) -> ProblemApp {
    problem(
        "shop",
        "shop-2",
        None,
        Some(ledger(first, last, SEED, SEED)),
    )
}

/// One actual fixture reading — its apps section and reach whatever the
/// caller scripted — projected through the real projection helper, handed to
/// the tracker with the caller's exact `found_at`; the source report must
/// survive every observation byte for byte.
fn observe(
    tracker: &mut AppTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<AppBatch, TargetMismatch> {
    let source = report.clone();
    let reading = project_reading(report, checked_at);
    let outcome = tracker.observe(&reading, found_at);
    assert_eq!(
        report, &source,
        "every observation leaves its source report intact"
    );
    outcome
}

/// The batch is comparable with exactly the named flags, or the named panic.
fn expect_comparable(why: &str, batch: AppBatch, first: bool, reached: bool) -> AppBatch {
    match batch.comparison {
        Comparison::Comparable {
            first_comparable,
            reached: got,
        } => {
            assert_eq!(first_comparable, first, "{why}: {batch:?}");
            assert_eq!(got, reached, "{why}: {batch:?}");
        }
        Comparison::Uncomparable { reason } => panic!("{why}: uncomparable {reason:?}: {batch:?}"),
    }
    batch
}

/// The batch is uncomparable for exactly the named reason, or the named panic.
fn expect_uncomparable(why: &str, batch: AppBatch, reason: UncomparableReason) -> AppBatch {
    match batch.comparison {
        Comparison::Uncomparable { reason: got } => assert_eq!(got, reason, "{why}: {batch:?}"),
        Comparison::Comparable { .. } => panic!("{why}: unexpectedly comparable: {batch:?}"),
    }
    batch
}

/// The batch emitted no fact at all, with the reason named in the panic.
fn expect_silent(why: &str, batch: AppBatch) -> AppBatch {
    assert!(
        batch.degraded.is_empty() && batch.recovered.is_empty(),
        "{why} must stay silent: {batch:?}"
    );
    batch
}

/// The batch's single degraded fact, failing loudly on absence, multiplicity,
/// any kind but the frozen [`InboxKind::Degraded`], any target but its own —
/// and on any recovery riding along when none was intended.
fn expect_degraded(why: &str, batch: AppBatch) -> DegradedFact {
    assert_eq!(batch.degraded.len(), 1, "{why}: {batch:?}");
    assert!(
        batch.recovered.is_empty(),
        "{why} must carry no recovery: {batch:?}"
    );
    let fact = batch
        .degraded
        .into_iter()
        .next()
        .expect("one degraded fact");
    assert_eq!(fact.kind, InboxKind::Degraded, "{why}: {fact:?}");
    assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
    fact
}

/// The batch's recovery facts in order: exactly `expected_len` of them,
/// every kind the frozen [`InboxKind::Recovered`], every target its own —
/// and no degradation riding along when none was intended.
fn expect_recoveries(
    why: &str,
    batch: AppBatch,
    expected_len: usize,
) -> Vec<applications::RecoveredFact> {
    assert_eq!(batch.recovered.len(), expected_len, "{why}: {batch:?}");
    assert!(
        batch.degraded.is_empty(),
        "{why} must carry no degradation: {batch:?}"
    );
    for fact in &batch.recovered {
        assert_eq!(fact.kind, InboxKind::Recovered, "{why}: {fact:?}");
        assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
    }
    batch.recovered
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
        .prefix("wi763-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The capsule file's path inside `dir`.
fn capsule_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("application-keys.json")
}

/// The first write of the capsule file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed.
fn write_first(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// The first write of an owned file from an ACTUAL tracker export: the
/// canonical bytes leave the tracker only as `checkpoint()`'s return value
/// and go straight to the owner-only file.
fn write_actual_file(path: &Path, tracker: &AppTracker, why: &str) -> Vec<u8> {
    use std::io::Write;
    let bytes = tracker
        .checkpoint()
        .unwrap_or_else(|e| panic!("{why}: {e:?}"));
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(&bytes).expect("the actual bytes written");
    file.flush().expect("the actual bytes flushed");
    bytes
}

/// A later write of the capsule file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi763-checkpoint", Some(0o600))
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
fn restored_from(bytes: &[u8]) -> AppTracker {
    let mut tracker = AppTracker::new(TARGET);
    tracker
        .restore_checkpoint(bytes)
        .expect("the capsule restores into a fresh tracker");
    tracker
}

/// The capsule file reopened into a brand-new tracker — the restart path.
fn reopened(path: &Path) -> AppTracker {
    restored_from(&file_bytes(path))
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &AppTracker) -> String {
    format!("{tracker:?}")
}

/// Two trackers hold the exact same FULL state: derived Debug equality on
/// the actual target and row map — never a canonical-string stand-in.
fn assert_same_full_state(why: &str, left: &AppTracker, right: &AppTracker) {
    assert_eq!(debug_of(left), debug_of(right), "{why}");
}

/// The tracker's canonical capsule text, failing loudly on any export error.
fn canonical_text(tracker: &AppTracker) -> String {
    String::from_utf8(tracker.checkpoint().expect("a valid export")).expect("utf-8 capsule")
}

/// One crafted V1 row as raw JSON: every mark spelled explicitly, `null`
/// included — the exact key set, never a shorthand.
fn row_json(
    namespace: &str,
    name: &str,
    held_since: Option<&str>,
    ledger_first_seen: Option<&str>,
    ledger_last_seen: Option<&str>,
) -> String {
    let mark = |mark: Option<&str>| match mark {
        Some(mark) => format!("\"{mark}\""),
        None => "null".to_string(),
    };
    format!(
        r#"{{"namespace":{ns},"name":{nm},"heldSince":{h},"ledgerFirstSeen":{f},"ledgerLastSeen":{l}}}"#,
        ns = serde_json::to_string(namespace).expect("a json string"),
        nm = serde_json::to_string(name).expect("a json string"),
        h = mark(held_since),
        f = mark(ledger_first_seen),
        l = mark(ledger_last_seen),
    )
}

/// One crafted V1 capsule as raw JSON: the exact three root keys, `lastKnown`
/// `null` or the given rows in the given order.
fn capsule(target: &str, rows: Option<&[String]>) -> String {
    let rows = match rows {
        None => "null".to_string(),
        Some(rows) => format!("[{}]", rows.join(",")),
    };
    format!(r#"{{"version":1,"target":"{target}","lastKnown":{rows}}}"#)
}

/// Asserts the capsule text carries exactly the three root keys and, when
/// rows are present, exactly the five row keys per row with the named
/// identity pair — nothing else ever rides the bytes.
fn assert_keyset(why: &str, text: &str, expected_rows: Option<usize>) {
    let value: serde_json::Value =
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{why}: not json: {e}"));
    let root = value.as_object().unwrap_or_else(|| panic!("{why}: {text}"));
    let root_keys: BTreeSet<_> = root.keys().map(String::as_str).collect();
    assert_eq!(
        root_keys,
        BTreeSet::from(["version", "target", "lastKnown"]),
        "{why}: {root_keys:?}"
    );
    match expected_rows {
        None => assert_eq!(root["lastKnown"], serde_json::Value::Null, "{why}"),
        Some(len) => {
            let rows = root["lastKnown"]
                .as_array()
                .unwrap_or_else(|| panic!("{why}: lastKnown is no array: {text}"));
            assert_eq!(rows.len(), len, "{why}: {text}");
            for row in rows {
                let row = row
                    .as_object()
                    .unwrap_or_else(|| panic!("{why}: row is no object: {text}"));
                let row_keys: BTreeSet<_> = row.keys().map(String::as_str).collect();
                assert_eq!(
                    row_keys,
                    BTreeSet::from([
                        "namespace",
                        "name",
                        "heldSince",
                        "ledgerFirstSeen",
                        "ledgerLastSeen"
                    ]),
                    "{why}: {row_keys:?}"
                );
            }
        }
    }
}

/// Asserts none of the synthetic diagnostics reaches the raw bytes: every
/// privacy fragment is absent from the raw text, and no JSON escape can hide
/// one (the fragments carry no escapable byte).
fn assert_no_seeds(why: &str, text: &str) {
    for fragment in PRIVACY_FRAGMENTS {
        assert!(!text.contains(fragment), "{why} leaked {fragment}: {text}");
    }
}

/// Collects every KEY and every STRING of the decoded JSON, arrays included.
fn collect_json_strings(value: &serde_json::Value, into: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                into.push(key.clone());
                collect_json_strings(item, into);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_strings(item, into);
            }
        }
        serde_json::Value::String(text) => into.push(text.clone()),
        _ => {}
    }
}

/// Asserts none of the synthetic diagnostics appears anywhere in the
/// DECODED JSON — keys and string values alike — not only as a raw byte
/// scan, so an escaped spelling cannot hide either.
fn assert_no_seeds_decoded(why: &str, text: &str) {
    let value: serde_json::Value =
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{why}: not json: {e}"));
    let mut strings = Vec::new();
    collect_json_strings(&value, &mut strings);
    for fragment in PRIVACY_FRAGMENTS {
        for found in &strings {
            assert!(
                !found.contains(fragment),
                "{why} leaked {fragment} in a decoded key or value: {found}"
            );
        }
    }
}

/// Restores `bytes` into `tracker` and asserts the exact coded error, the
/// whole state and the export bytes untouched: one atomic refusal. The
/// error's Debug carries no seeded diagnostic.
fn assert_refused(why: &str, tracker: &mut AppTracker, bytes: &[u8], expected: AppCheckpointError) {
    let before_debug = debug_of(tracker);
    let before_export = tracker.checkpoint().expect("the held export is valid");
    let error = tracker
        .restore_checkpoint(bytes)
        .expect_err(&format!("{why} must be refused"));
    assert_eq!(error, expected, "{why}: {error:?}");
    assert_eq!(debug_of(tracker), before_debug, "{why}: state moved");
    assert_eq!(
        tracker.checkpoint().expect("the held export stays valid"),
        before_export,
        "{why}: export bytes moved"
    );
    let debug = format!("{error:?}");
    assert_no_seeds(&format!("{why} error debug"), &debug);
}

/// The held row's canonical V1 row for the tracker the real reads reach.
fn shop1_row(held: Option<&str>, first: Option<&str>, last: Option<&str>) -> String {
    row_json("shop", "shop-1", held, first, last)
}

/// The ledger row's canonical V1 row for the tracker the real reads reach.
fn shop2_row(first: Option<&str>, last: Option<&str>) -> String {
    row_json("shop", "shop-2", None, first, last)
}

#[test]
fn round_trip_carries_every_reachable_channel_combo_with_exact_keys() {
    // Fresh: `lastKnown` null is a value, the never-comparable state.
    let fresh = AppTracker::new(TARGET);
    let text = canonical_text(&fresh);
    assert_eq!(
        text,
        format!(r#"{{"version":1,"target":"{TARGET}","lastKnown":null}}"#),
        "the fresh capsule is exact"
    );
    assert_keyset("the fresh capsule", &text, None);

    // Known-empty: `lastKnown` [] is a DIFFERENT value, not fresh.
    let mut known_empty = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(&mut report, rollup(Vec::new()));
    let batch = observe(&mut known_empty, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the known-empty read", batch, true, true);
    expect_silent("the known-empty read is its own baseline", batch);
    let empty_text = canonical_text(&known_empty);
    assert_eq!(
        empty_text,
        format!(r#"{{"version":1,"target":"{TARGET}","lastKnown":[]}}"#),
        "the known-empty capsule is exact"
    );
    assert_keyset("the known-empty capsule", &empty_text, Some(0));

    // Held-only, ledger-only, held+ledger and all-marks-equal rows: every
    // reachable channel combo round-trips with the marks verbatim.
    let mut combos = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(
        &mut report,
        rollup(vec![
            problem("shop", "shop-1", Some(held(MARK_A, SEED, SEED)), None),
            problem(
                "shop",
                "shop-2",
                None,
                Some(ledger(LEDGER_FIRST, MARK_L1, SEED, SEED)),
            ),
            problem(
                "shop",
                "shop-3",
                Some(held(MARK_A, SEED, SEED)),
                Some(ledger(LEDGER_FIRST, MARK_L1, SEED, SEED)),
            ),
            problem(
                "shop",
                "shop-4",
                Some(held(LEDGER_FIRST, SEED, SEED)),
                Some(ledger(LEDGER_FIRST, LEDGER_FIRST, SEED, SEED)),
            ),
            problem("ops", "padded", Some(held(MARK_A_PADDED, SEED, SEED)), None),
            problem(
                "ops",
                "spaces",
                None,
                Some(ledger(MARK_SPACES, MARK_SPACES, SEED, SEED)),
            ),
        ]),
    );
    let batch = observe(&mut combos, &report, 1_000, u64::MAX).expect("the tracker's own target");
    let batch = expect_comparable("the combos read", batch, true, true);
    expect_silent("the combos read is its own baseline", batch);
    let text = canonical_text(&combos);
    assert_keyset("the combos capsule", &text, Some(6));
    assert_no_seeds("the combos capsule", &text);
    assert_no_seeds_decoded("the combos capsule", &text);
    let expected = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{r1},{r2},{r3},{r4},{r5},{r6}]}}"#,
        r1 = row_json("ops", "padded", Some(MARK_A_PADDED), None, None),
        r2 = row_json("ops", "spaces", None, Some(MARK_SPACES), Some(MARK_SPACES)),
        r3 = shop1_row(Some(MARK_A), None, None),
        r4 = shop2_row(Some(LEDGER_FIRST), Some(MARK_L1)),
        r5 = row_json(
            "shop",
            "shop-3",
            Some(MARK_A),
            Some(LEDGER_FIRST),
            Some(MARK_L1)
        ),
        r6 = row_json(
            "shop",
            "shop-4",
            Some(LEDGER_FIRST),
            Some(LEDGER_FIRST),
            Some(LEDGER_FIRST)
        ),
    );
    assert_eq!(text, expected, "the marks ride verbatim, keys sorted");

    // A fresh tracker adopts the exact decoded map; the re-export is the
    // same canonical bytes (idempotence).
    let mut adopted = AppTracker::new(TARGET);
    adopted
        .restore_checkpoint(text.as_bytes())
        .expect("the combos capsule restores into a fresh tracker");
    assert_eq!(canonical_text(&adopted), text, "the adoption is exact");

    // Row order in the JSON is irrelevant to the decoded map: the same rows
    // in reverse order restore into the same state and canonical bytes.
    let reversed = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{r6},{r5},{r4},{r3},{r2},{r1}]}}"#,
        r1 = shop1_row(Some(MARK_A), None, None),
        r2 = shop2_row(Some(LEDGER_FIRST), Some(MARK_L1)),
        r3 = row_json(
            "shop",
            "shop-3",
            Some(MARK_A),
            Some(LEDGER_FIRST),
            Some(MARK_L1)
        ),
        r4 = row_json(
            "shop",
            "shop-4",
            Some(LEDGER_FIRST),
            Some(LEDGER_FIRST),
            Some(LEDGER_FIRST)
        ),
        r5 = row_json("ops", "padded", Some(MARK_A_PADDED), None, None),
        r6 = row_json("ops", "spaces", None, Some(MARK_SPACES), Some(MARK_SPACES)),
    );
    let mut reordered = AppTracker::new(TARGET);
    reordered
        .restore_checkpoint(reversed.as_bytes())
        .expect("the reversed capsule decodes to the same map");
    assert_eq!(
        canonical_text(&reordered),
        text,
        "row order is irrelevant, the canonical export is not"
    );

    // A NONFRESH holder accepts the reordered map too: identical decoded
    // maps, row order aside, for adoption AND for re-restore.
    adopted
        .restore_checkpoint(reversed.as_bytes())
        .expect("the reordered map is the same decoded map for a holder too");
    assert_eq!(
        canonical_text(&adopted),
        text,
        "the holder keeps the canonical bytes"
    );

    // A respelled-but-distinct mark is a DIFFERENT raw string: a capsule
    // spelling mark A padded where the tracker holds it plain is a different
    // restore, and a holding tracker refuses it. Whitespace is never
    // trimmed away.
    let mut held_tracker =
        restored_from(capsule(TARGET, Some(&[shop1_row(Some(MARK_A), None, None)])).as_bytes());
    assert_refused(
        "a respelled mark",
        &mut held_tracker,
        capsule(
            TARGET,
            Some(&[shop1_row(Some(MARK_A_RESPELLED), None, None)]),
        )
        .as_bytes(),
        AppCheckpointError::InvalidState,
    );
    assert_refused(
        "a padded mark",
        &mut held_tracker,
        capsule(TARGET, Some(&[shop1_row(Some(MARK_A_PADDED), None, None)])).as_bytes(),
        AppCheckpointError::InvalidState,
    );

    // Bootstrap-only: a tracker holding knowledge accepts only its
    // identically decoded map back.
    assert_refused(
        "a null capsule into a holding tracker",
        &mut held_tracker,
        capsule(TARGET, None).as_bytes(),
        AppCheckpointError::InvalidState,
    );
    assert_refused(
        "an empty map into a holding tracker",
        &mut held_tracker,
        capsule(TARGET, Some(&[])).as_bytes(),
        AppCheckpointError::InvalidState,
    );
    held_tracker
        .restore_checkpoint(
            capsule(TARGET, Some(&[shop1_row(Some(MARK_A), None, None)])).as_bytes(),
        )
        .expect("the identically decoded map is accepted back");

    // And `null` never reads as known-empty anywhere: a tracker holding the
    // empty map refuses the null capsule AND any other nonempty valid map,
    // and a fresh tracker that adopts the empty map is no longer fresh for
    // the first-known-bad rule.
    assert_refused(
        "a null capsule into the known-empty tracker",
        &mut known_empty,
        capsule(TARGET, None).as_bytes(),
        AppCheckpointError::InvalidState,
    );
    assert_refused(
        "a different nonempty valid map into the known-empty tracker",
        &mut known_empty,
        capsule(TARGET, Some(&[shop1_row(Some(MARK_A), None, None)])).as_bytes(),
        AppCheckpointError::InvalidState,
    );
    let mut adopted_empty = AppTracker::new(TARGET);
    adopted_empty
        .restore_checkpoint(empty_text.as_bytes())
        .expect("the empty map adopts into a fresh tracker");
    assert_eq!(
        canonical_text(&adopted_empty),
        empty_text,
        "the known-empty adoption is exact"
    );
}

#[test]
fn first_known_bad_is_baseline_only_for_a_null_history_not_for_an_empty_file() {
    let mut report = fixture_report();
    with_apps(&mut report, rollup(vec![held_row()]));

    // A tracker that only ever saw Unknown holds no comparable history: its
    // state stays the fresh `None` through the refused read.
    let mut unknown_first = AppTracker::new(TARGET);
    let mut refused = fixture_report();
    with_apps_not_read(&mut refused);
    expect_uncomparable(
        "the refused read",
        observe(&mut unknown_first, &refused, 1_000, 0).expect("the tracker's own target"),
        UncomparableReason::NotRead,
    );

    // The NULL file is the ACTUAL export of that tracker, written to an
    // owned 0600 file; a brand-new tracker reopens it and shows its FULL
    // state — immediate derived Debug and canonical keys — before any
    // observation touches it.
    let dir = owned_dir();
    let null_path = dir.path().join("null-history.json");
    let null_bytes = write_actual_file(&null_path, &unknown_first, "the null export");
    assert_owner_only(&null_path, "after the first owned null write");
    assert_eq!(
        file_bytes(&null_path),
        null_bytes,
        "the file holds the actual export"
    );
    let mut from_null_file = reopened(&null_path);
    assert_same_full_state(
        "the reopened null history is the writer's exact state",
        &from_null_file,
        &unknown_first,
    );
    assert_eq!(
        canonical_text(&from_null_file),
        String::from_utf8(null_bytes.clone()).expect("utf-8 null capsule"),
        "the reopened null keys are canonical before any observe"
    );

    // The known-EMPTY file comes from an ACTUAL known-empty tracker: a real
    // reached read of an empty apps section, exported and written.
    let mut known_empty = AppTracker::new(TARGET);
    let mut empty_report = fixture_report();
    with_apps(&mut empty_report, rollup(Vec::new()));
    let batch =
        observe(&mut known_empty, &empty_report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the known-empty read", batch, true, true);
    expect_silent("the known-empty read is its own baseline", batch);
    let empty_path = dir.path().join("empty-history.json");
    let empty_bytes = write_actual_file(&empty_path, &known_empty, "the empty export");
    assert_owner_only(&empty_path, "after the first owned empty write");
    let mut from_empty_file = reopened(&empty_path);
    assert_same_full_state(
        "the reopened empty history is the writer's exact state",
        &from_empty_file,
        &known_empty,
    );
    assert_eq!(
        canonical_text(&from_empty_file),
        String::from_utf8(empty_bytes.clone()).expect("utf-8 empty capsule"),
        "the reopened empty keys are canonical before any observe"
    );

    // The two histories are different capsule values, and both reopened
    // trackers differ from each other BEFORE any observe.
    let null_file = capsule(TARGET, None);
    assert_eq!(
        String::from_utf8(null_bytes).expect("utf-8 null capsule"),
        null_file,
        "the actual null export is the null capsule"
    );
    let empty_file = capsule(TARGET, Some(&[]));
    assert_eq!(
        String::from_utf8(empty_bytes).expect("utf-8 empty capsule"),
        empty_file,
        "the actual empty export is the known-empty capsule"
    );
    assert_ne!(
        null_file, empty_file,
        "null history and empty history are different capsules"
    );
    assert_ne!(
        debug_of(&from_null_file),
        debug_of(&from_empty_file),
        "the two files carry different full states"
    );

    // So the null-history tracker's first known read is the baseline and
    // stays silent: BOTH fact vectors empty.
    let batch = observe(&mut from_null_file, &report, 2_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the first known read", batch, true, true);
    assert!(
        batch.degraded.is_empty() && batch.recovered.is_empty(),
        "the baseline read emits nothing: {batch:?}"
    );

    // The very same bad read after the EMPTY file is NOT a baseline: it
    // degrades, with the recovery vector empty.
    let batch = observe(&mut from_empty_file, &report, 2_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the same read after the empty file", batch, false, true);
    let fact = expect_degraded("the same read after the empty file", batch);
    assert_eq!(fact.namespace, "shop");
    assert_eq!(fact.name, "shop-1");
    assert_eq!(fact.source, OccurrenceSource::Held);
    assert_eq!(fact.occurrence, MARK_A);
    assert_eq!(
        fact.found_at, 0,
        "found_at rides exactly as the caller sent it"
    );

    // The FILE is what carried the difference: after the same read both
    // trackers converge on the same committed map — the empty file never
    // reads as the fresh null state.
    assert_same_full_state(
        "both histories converge on the same committed map",
        &from_null_file,
        &from_empty_file,
    );
}

#[test]
fn held_absorption_survives_the_file_and_the_clearance_recovers_alone() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();

    // Known-empty baseline: a real reached read of an empty apps section.
    with_apps(&mut report, rollup(Vec::new()));
    let batch = observe(&mut tracker, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the known-empty baseline", batch, true, true);
    expect_silent("the known-empty baseline is silent", batch);

    // Then the held row with ledger FIRST1/LAST1 appears: the new hold
    // degrades with the held channel and mark A.
    with_apps(
        &mut report,
        rollup(vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, SEED, SEED)),
            Some(ledger(LEDGER_FIRST, MARK_L1, SEED, SEED)),
        )]),
    );
    let batch = observe(&mut tracker, &report, 2_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the held read", batch, false, true);
    let fact = expect_degraded("the held read", batch);
    assert_eq!(fact.source, OccurrenceSource::Held);
    assert_eq!(fact.occurrence, MARK_A);

    // Under the SAME hold A, the ledger's FIRST identity changes to a
    // genuinely different occurrence (FIRST2, with LAST2): the hold
    // dominates and the NEW ledger occurrence is absorbed silently — no
    // degradation of a ledger occurrence the hold covered.
    with_apps(
        &mut report,
        rollup(vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, SEED, SEED)),
            Some(ledger(LEDGER_FIRST2, MARK_L2, SEED, SEED)),
        )]),
    );
    let batch = observe(&mut tracker, &report, 3_000, u64::MAX).expect("the tracker's own target");
    let batch = expect_comparable("the absorbing read", batch, false, true);
    expect_silent("the held read absorbs the new ledger identity", batch);

    // Save AFTER the read: FIRST2, LAST2 and the held A live only in the
    // persisted state now. The file is written from the actual export.
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let bytes = write_actual_file(&path, &tracker, "the absorbed export");
    assert_owner_only(&path, "after the first owned write");
    let saved = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert!(
        saved.contains(LEDGER_FIRST2) && saved.contains(MARK_L2) && saved.contains(MARK_A),
        "the capsule carries the absorbed FIRST2/LAST2 and the held A: {saved}"
    );
    assert_no_seeds("the absorbed capsule", &saved);
    assert_no_seeds_decoded("the absorbed capsule", &saved);
    assert_keyset("the absorbed capsule", &saved, Some(1));

    // The restart: a brand-new tracker from the file, inspected IMMEDIATELY
    // — full derived Debug state and canonical keys — before the clearance.
    let mut restarted = reopened(&path);
    assert_same_full_state(
        "the reopened tracker holds the writer's exact state",
        &restarted,
        &tracker,
    );
    assert_eq!(
        canonical_text(&restarted),
        saved,
        "the reopened keys are canonical before any observe"
    );

    // The hold clears, the changed ledger stays at FIRST2/LAST2: the
    // clearance recovers ALONE — exactly one recovery naming the PRIOR held
    // channel and mark, with the still-present ledger as remaining_problem
    // — and the degraded vector stays EMPTY: the absorbed FIRST2 never
    // fires, not even after the file.
    with_apps(
        &mut report,
        rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(LEDGER_FIRST2, MARK_L2, SEED, SEED)),
        )]),
    );
    let restarted_batch =
        observe(&mut restarted, &report, 4_000, 0).expect("the tracker's own target");
    let continued_batch =
        observe(&mut tracker, &report, 4_000, 0).expect("the tracker's own target");
    assert_eq!(
        restarted_batch, continued_batch,
        "the reopened tracker observes exactly what the original would"
    );
    let batch = expect_comparable("the clearance", restarted_batch, false, true);
    let recoveries = expect_recoveries("the clearance", batch, 1);
    assert_eq!(recoveries[0].reason, RecoveryReason::HeldCleared);
    assert_eq!(recoveries[0].source, OccurrenceSource::Held);
    assert_eq!(recoveries[0].occurrence, MARK_A);
    assert!(
        recoveries[0].remaining_problem,
        "the ledger is still present: {recoveries:?}"
    );

    // New-occurrence control on the same source rules: a LATER new ledger
    // identity (FIRST3) on the now-unheld row legitimately degrades — no
    // recovery this time.
    with_apps(
        &mut report,
        rollup(vec![problem(
            "shop",
            "shop-1",
            None,
            Some(ledger(LEDGER_FIRST3, MARK_L3, SEED, SEED)),
        )]),
    );
    let restarted_batch =
        observe(&mut restarted, &report, 5_000, 0).expect("the tracker's own target");
    let continued_batch =
        observe(&mut tracker, &report, 5_000, 0).expect("the tracker's own target");
    assert_eq!(
        restarted_batch, continued_batch,
        "the restart and the continue-in-place history report the same facts"
    );
    let batch = expect_comparable("the later identity", continued_batch, false, true);
    let fact = expect_degraded("the later identity", batch);
    assert_eq!(fact.source, OccurrenceSource::Ledger);
    assert_eq!(fact.occurrence, LEDGER_FIRST3);
    assert_eq!(
        canonical_text(&restarted),
        canonical_text(&tracker),
        "the restart converges with the continue-in-place history"
    );
}

#[test]
fn partial_reads_retain_missing_channels_and_rows_then_recover_after_the_file() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();

    // Baseline: the held+ledger row and the ledger-only row.
    with_apps(
        &mut report,
        rollup(vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_A, SEED, SEED)),
                Some(ledger(LEDGER_FIRST, MARK_L1, SEED, SEED)),
            ),
            ledger_row(LEDGER_FIRST, MARK_L1),
        ]),
    );
    let batch = observe(&mut tracker, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the baseline", batch, true, true);
    expect_silent("the baseline is silent", batch);

    let before_partial = debug_of(&tracker);
    let keys_before_partial = tracker.checkpoint().expect("the baseline keys");

    // A partial read (the apps section answered, the reach did not) shows
    // shop-1 HELD-ONLY: its ledger channel is missing from the source. The
    // ledger pair must be RETAINED in the state, the absent second row too
    // — and nothing recovers or removes on a partial read.
    with_apps(
        &mut report,
        rollup(vec![problem(
            "shop",
            "shop-1",
            Some(held(MARK_A, SEED, SEED)),
            None,
        )]),
    );
    with_partial_reach(&mut report);
    let batch = observe(&mut tracker, &report, 2_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the held-only partial", batch, false, false);
    expect_silent("the held-only partial neither degrades nor recovers", batch);
    assert_eq!(
        debug_of(&tracker),
        before_partial,
        "inspect before the next partial can re-supply the ledger"
    );
    assert_eq!(tracker.checkpoint().unwrap(), keys_before_partial);

    // The next partial read merges PRESENT marks and adds a NEW row with a
    // new ledger identity: the new occurrence is a positive fact ON the
    // partial read; the held row's advanced last-seen is absorbed under its
    // hold; still no recovery.
    with_apps(
        &mut report,
        rollup(vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_A, SEED, SEED)),
                Some(ledger(LEDGER_FIRST, MARK_L2, SEED, SEED)),
            ),
            problem(
                "ops",
                "z-9",
                None,
                Some(ledger(LEDGER_FIRST3, MARK_L3, SEED, SEED)),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &report, 3_000, u64::MAX).expect("the tracker's own target");
    let batch = expect_comparable("the merging partial", batch, false, false);
    let fact = expect_degraded("the merging partial", batch);
    assert_eq!(fact.namespace, "ops");
    assert_eq!(fact.name, "z-9");
    assert_eq!(fact.source, OccurrenceSource::Ledger);
    assert_eq!(fact.occurrence, LEDGER_FIRST3);

    // Save the merged, retained map — ALL marks, the missing channel and
    // the missing row included — through BOTH write paths, and restart from
    // the actual file; the reopened tracker shows the exact full state.
    let dir = owned_dir();
    let path = capsule_path(&dir);
    write_first(
        &path,
        &tracker.checkpoint().expect("the merged export is valid"),
    );
    rewrite(&path, &tracker.checkpoint().expect("the export again"));
    assert_owner_only(&path, "after the atomic rewrite");
    let bytes = file_bytes(&path);
    let mut restarted = reopened(&path);
    assert_same_full_state(
        "the file carries the merged and retained map",
        &restarted,
        &tracker,
    );
    assert_eq!(
        canonical_text(&restarted),
        String::from_utf8(bytes).expect("utf-8 capsule"),
        "the reopened keys are canonical before any observe"
    );

    // Later, a reached read reports the section known and empty: ALL THREE
    // prior rows recover honestly, each naming its PRIOR channel — the
    // retained held channel included — and the degraded vector stays empty.
    // Key order: z-9, shop-1, shop-2.
    let mut empty = fixture_report();
    with_apps(&mut empty, rollup(Vec::new()));
    let batch = observe(&mut restarted, &empty, 4_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the reached empty read", batch, false, true);
    let recoveries = expect_recoveries("the reached empty read", batch, 3);
    assert_eq!(recoveries[0].namespace, "ops");
    assert_eq!(recoveries[0].name, "z-9");
    assert_eq!(recoveries[0].source, OccurrenceSource::Ledger);
    assert_eq!(recoveries[0].occurrence, LEDGER_FIRST3);
    assert_eq!(recoveries[1].namespace, "shop");
    assert_eq!(recoveries[1].name, "shop-1");
    assert_eq!(recoveries[1].source, OccurrenceSource::Held);
    assert_eq!(recoveries[1].occurrence, MARK_A);
    assert_eq!(recoveries[2].namespace, "shop");
    assert_eq!(recoveries[2].name, "shop-2");
    assert_eq!(recoveries[2].source, OccurrenceSource::Ledger);
    assert_eq!(recoveries[2].occurrence, LEDGER_FIRST);
    for fact in &recoveries {
        assert_eq!(fact.reason, RecoveryReason::NoLongerReported, "{fact:?}");
        assert!(!fact.remaining_problem, "{fact:?}");
    }
    assert_eq!(
        canonical_text(&restarted),
        format!(r#"{{"version":1,"target":"{TARGET}","lastKnown":[]}}"#),
        "the reached empty read commits the empty map, not null"
    );
}

#[test]
fn ledger_last_seen_from_the_file_feeds_core_whole_second_horizon_boundary() {
    // The raw stamp Core ages: a ledger-only row, its lastSeen persisted.
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(
        &mut report,
        rollup(vec![ledger_row(HORIZON_LAST, HORIZON_LAST)]),
    );
    let batch = observe(&mut tracker, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the baseline", batch, true, true);
    expect_silent("the baseline is silent", batch);
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let bytes = write_actual_file(&path, &tracker, "the horizon export");
    assert_owner_only(&path, "after the first owned write");
    assert_eq!(
        file_bytes(&path),
        bytes,
        "the file holds the actual horizon export"
    );

    // Core's own horizon arithmetic: the stamp's instant plus the pinned
    // PROBLEM_HORIZON_SECS, in whole seconds, at THIS reading's checked_at.
    let stamp = HORIZON_LAST
        .parse::<Timestamp>()
        .expect("a parseable raw mark");
    let base_ms = stamp.as_millisecond();
    let horizon_ms = base_ms + PROBLEM_HORIZON_SECS * 1_000;

    // Core's OWN whole-second helper pins the floor: at the boundary second
    // plus 999 ms the age is still EXACTLY the horizon (floored, not
    // rounded up), and one whole second later it is one past — the rule
    // distinguishes floor from any millisecond arithmetic.
    assert_eq!(
        time::age_secs_at(HORIZON_LAST, (horizon_ms + 999) as u64),
        Some(PROBLEM_HORIZON_SECS),
        "Core's own helper floors +999 ms to the exact whole-second horizon"
    );
    assert_eq!(
        time::age_secs_at(HORIZON_LAST, (horizon_ms + 1_000) as u64),
        Some(PROBLEM_HORIZON_SECS + 1),
        "Core's own helper counts one whole second past the horizon"
    );

    let mut empty = fixture_report();
    with_apps(&mut empty, rollup(Vec::new()));

    // +999 ms INTO the boundary second: still not past — the removal is
    // honest NoLongerReported, never a horizon claim.
    let mut in_second = reopened(&path);
    assert_same_full_state(
        "the reopened floor tracker holds the writer's exact state",
        &in_second,
        &tracker,
    );
    let batch = observe(&mut in_second, &empty, (horizon_ms + 999) as u64, 0)
        .expect("the tracker's own target");
    let batch = expect_comparable("the in-second read", batch, false, true);
    let recoveries = expect_recoveries("the in-second read", batch, 1);
    assert_eq!(
        recoveries[0].reason,
        RecoveryReason::NoLongerReported,
        "{recoveries:?}"
    );

    // Exactly at the horizon: the whole-second age equals 24 h, and the
    // rule is STRICTLY past — honest removal only.
    let mut at_boundary = reopened(&path);
    let batch =
        observe(&mut at_boundary, &empty, horizon_ms as u64, 0).expect("the tracker's own target");
    let batch = expect_comparable("the boundary read", batch, false, true);
    let recoveries = expect_recoveries("the boundary read", batch, 1);
    assert_eq!(
        recoveries[0].reason,
        RecoveryReason::NoLongerReported,
        "{recoveries:?}"
    );

    // One whole second past: the strict > fires and the recovery names the
    // horizon — with found_at a decoy the rule must ignore.
    let mut past_boundary = reopened(&path);
    let batch = observe(
        &mut past_boundary,
        &empty,
        (horizon_ms + 1_000) as u64,
        u64::MAX,
    )
    .expect("the tracker's own target");
    let batch = expect_comparable("the past read", batch, false, true);
    let recoveries = expect_recoveries("the past read", batch, 1);
    assert_eq!(
        recoveries[0].reason,
        RecoveryReason::HorizonElapsed,
        "{recoveries:?}"
    );
    assert_eq!(recoveries[0].source, OccurrenceSource::Ledger);
    assert_eq!(recoveries[0].occurrence, HORIZON_LAST);
    assert_eq!(
        recoveries[0].found_at,
        u64::MAX,
        "found_at rides exactly, never governs the horizon"
    );

    // One second short: not past, honest removal only.
    let mut short_boundary = reopened(&path);
    let batch = observe(&mut short_boundary, &empty, (horizon_ms - 1_000) as u64, 0)
        .expect("the tracker's own target");
    let batch = expect_comparable("the not-past read", batch, false, true);
    let recoveries = expect_recoveries("the not-past read", batch, 1);
    assert_eq!(
        recoveries[0].reason,
        RecoveryReason::NoLongerReported,
        "{recoveries:?}"
    );

    // A held row never ages out, whatever the clock says — through an
    // ACTUAL owned file, not an in-memory capsule: the held-only map is a
    // real tracker's export written to disk and reopened.
    let mut held_writer = AppTracker::new(TARGET);
    let mut held_report = fixture_report();
    with_apps(&mut held_report, rollup(vec![held_row()]));
    let batch =
        observe(&mut held_writer, &held_report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the held baseline", batch, true, true);
    expect_silent("the held baseline is silent", batch);
    let held_path = dir.path().join("held-history.json");
    write_actual_file(&held_path, &held_writer, "the held export");
    assert_owner_only(&held_path, "after the first owned held write");
    let mut held_file = reopened(&held_path);
    assert_same_full_state(
        "the reopened held history is the writer's exact state",
        &held_file,
        &held_writer,
    );
    let batch = observe(&mut held_file, &empty, u64::MAX, 0).expect("the tracker's own target");
    let batch = expect_comparable("the held read", batch, false, true);
    let recoveries = expect_recoveries("the held read", batch, 1);
    assert_eq!(recoveries[0].source, OccurrenceSource::Held);
    assert_eq!(
        recoveries[0].reason,
        RecoveryReason::NoLongerReported,
        "{recoveries:?}"
    );
}

#[test]
fn unknown_and_unkeyable_reads_retain_full_keys_before_and_after_the_file() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();
    with_apps(
        &mut report,
        rollup(vec![
            problem(
                "shop",
                "shop-1",
                Some(held(MARK_A, SEED, SEED)),
                Some(ledger(LEDGER_FIRST, MARK_L1, SEED, SEED)),
            ),
            ledger_row(LEDGER_FIRST, MARK_L1),
        ]),
    );
    let batch = observe(&mut tracker, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the baseline", batch, true, true);
    expect_silent("the baseline is silent", batch);
    let bytes = tracker.checkpoint().expect("the full export is valid");

    // Every unknown or unkeyable reading is uncomparable and keeps the
    // whole known map: nothing resets, nothing empties, nothing recovers.
    let mut refused = fixture_report();
    with_apps_not_read(&mut refused);
    let batch = observe(&mut tracker, &refused, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable("the refused read", batch, UncomparableReason::NotRead);
    let mut unchecked = fixture_report();
    with_apps_not_checked(&mut unchecked);
    let batch = observe(&mut tracker, &unchecked, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable("the unchecked read", batch, UncomparableReason::NotChecked);
    let mut no_name = fixture_report();
    with_apps(
        &mut no_name,
        rollup(vec![problem(
            "shop",
            "",
            Some(held(MARK_A, SEED, SEED)),
            None,
        )]),
    );
    let batch = observe(&mut tracker, &no_name, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable("the empty name", batch, UncomparableReason::MissingIdentity);
    let mut mark_less = fixture_report();
    with_apps(
        &mut mark_less,
        rollup(vec![problem(
            "shop",
            "shop-9",
            Some(held_without_mark()),
            None,
        )]),
    );
    let batch = observe(&mut tracker, &mark_less, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable(
        "the mark-less channel",
        batch,
        UncomparableReason::MissingOccurrence,
    );
    let mut channel_less = fixture_report();
    with_apps(
        &mut channel_less,
        rollup(vec![problem("shop", "shop-9", None, None)]),
    );
    let batch = observe(&mut tracker, &channel_less, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable(
        "the channel-less row",
        batch,
        UncomparableReason::MissingOccurrence,
    );
    let mut duplicate = fixture_report();
    with_apps(&mut duplicate, rollup(vec![held_row(), held_row()]));
    let batch = observe(&mut tracker, &duplicate, 2_000, 0).expect("the tracker's own target");
    expect_uncomparable(
        "the duplicated identity",
        batch,
        UncomparableReason::AmbiguousIdentity,
    );

    // The whole time, the state and its export bytes never moved.
    assert_eq!(
        tracker.checkpoint().expect("the export stays valid"),
        bytes,
        "unknown and unkeyable reads retain the full known keys"
    );

    // The same unknowns after the file: the reopened tracker keeps its map,
    // and its next known read is NOT a baseline reset.
    let dir = owned_dir();
    let path = capsule_path(&dir);
    write_first(&path, &bytes);
    let mut restarted = reopened(&path);
    assert_same_full_state(
        "the reopened tracker holds the writer's exact state",
        &restarted,
        &tracker,
    );
    let batch = observe(&mut restarted, &refused, 3_000, 0).expect("the tracker's own target");
    expect_uncomparable(
        "the refused read after the file",
        batch,
        UncomparableReason::NotRead,
    );
    assert_eq!(
        canonical_text(&restarted),
        String::from_utf8(bytes).expect("utf-8 capsule"),
        "the unknown after the file retains the full map"
    );
    let batch = observe(&mut restarted, &report, 4_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the known read after the file", batch, false, true);
    expect_silent("no baseline reset after the file", batch);
}

#[test]
fn schema_rejections_fail_closed_and_atomically() {
    let mut tracker = restored_from(
        capsule(
            TARGET,
            Some(&[shop1_row(Some(MARK_A), Some(LEDGER_FIRST), Some(MARK_L1))]),
        )
        .as_bytes(),
    );
    let held_state = debug_of(&tracker);

    // Decode refusals: not JSON, wrong types, missing, duplicated or
    // unknown keys, positional arrays — the whole candidate refused. The
    // positional counterfactuals carry the FULLY VALID values, so only the
    // map shape can be the reason.
    let decode_refusals: Vec<(&str, String)> = vec![
        ("not json", "not json at all".to_string()),
        ("root array", "[1,2]".to_string()),
        (
            "root positional full sequence",
            format!("[1,\"{TARGET}\",null]"),
        ),
        ("root null", "null".to_string()),
        (
            "missing version",
            r#"{"target":"fixture-prod","lastKnown":null}"#.to_string(),
        ),
        (
            "missing target",
            r#"{"version":1,"lastKnown":null}"#.to_string(),
        ),
        (
            "missing lastKnown",
            r#"{"version":1,"target":"fixture-prod"}"#.to_string(),
        ),
        (
            "duplicate root key",
            r#"{"version":1,"target":"fixture-prod","target":"fixture-prod","lastKnown":null}"#
                .to_string(),
        ),
        (
            "version string",
            r#"{"version":"1","target":"fixture-prod","lastKnown":null}"#.to_string(),
        ),
        (
            "target number",
            r#"{"version":1,"target":7,"lastKnown":null}"#.to_string(),
        ),
        (
            "lastKnown object",
            r#"{"version":1,"target":"fixture-prod","lastKnown":{}}"#.to_string(),
        ),
        (
            "row positional valid values",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[["shop","shop-1","{MARK_A}","{LEDGER_FIRST}","{MARK_L1}"]]}}"#
            ),
        ),
        (
            "row null element",
            r#"{"version":1,"target":"fixture-prod","lastKnown":[null]}"#.to_string(),
        ),
        (
            "row missing namespace",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"name":"shop-1","heldSince":"{MARK_A}","ledgerFirstSeen":"{LEDGER_FIRST}","ledgerLastSeen":"{MARK_L1}"}}]}}"#
            ),
        ),
        (
            "row missing name",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","heldSince":"{MARK_A}","ledgerFirstSeen":"{LEDGER_FIRST}","ledgerLastSeen":"{MARK_L1}"}}]}}"#
            ),
        ),
        (
            "row missing heldSince",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","name":"shop-1","ledgerFirstSeen":"{LEDGER_FIRST}","ledgerLastSeen":"{MARK_L1}"}}]}}"#
            ),
        ),
        (
            "row missing ledgerFirstSeen",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","name":"shop-1","heldSince":"{MARK_A}","ledgerLastSeen":"{MARK_L1}"}}]}}"#
            ),
        ),
        (
            "row missing ledgerLastSeen",
            format!(
                r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","name":"shop-1","heldSince":"{MARK_A}","ledgerFirstSeen":"{LEDGER_FIRST}"}}]}}"#
            ),
        ),
        (
            "row duplicate key",
            r#"{"version":1,"target":"fixture-prod","lastKnown":[{"namespace":"shop","name":"shop-1","heldSince":null,"heldSince":null,"ledgerFirstSeen":null,"ledgerLastSeen":null}]}"#.to_string(),
        ),
        (
            "row unknown key",
            r#"{"version":1,"target":"fixture-prod","lastKnown":[{"namespace":"shop","name":"shop-1","heldSince":null,"ledgerFirstSeen":null,"ledgerLastSeen":null,"count":3}]}"#.to_string(),
        ),
        (
            "row namespace number",
            r#"{"version":1,"target":"fixture-prod","lastKnown":[{"namespace":1,"name":"shop-1","heldSince":null,"ledgerFirstSeen":null,"ledgerLastSeen":null}]}"#.to_string(),
        ),
        (
            "row mark number",
            r#"{"version":1,"target":"fixture-prod","lastKnown":[{"namespace":"shop","name":"shop-1","heldSince":7,"ledgerFirstSeen":null,"ledgerLastSeen":null}]}"#.to_string(),
        ),
        (
            "duplicate identity different marks",
            capsule(
                TARGET,
                Some(&[
                    shop1_row(Some(MARK_A), None, None),
                    shop1_row(None, Some(LEDGER_FIRST), Some(MARK_L1)),
                ]),
            ),
        ),
    ];
    for (why, bytes) in decode_refusals {
        assert_refused(
            why,
            &mut tracker,
            bytes.as_bytes(),
            AppCheckpointError::InvalidEncoding,
        );
    }
    assert_eq!(debug_of(&tracker), held_state, "no refusal moved the state");

    // Bytes that are not even UTF-8 are no decodable checkpoint either.
    assert_refused(
        "not utf-8",
        &mut tracker,
        &[0xFF, 0xFE, 0x7B],
        AppCheckpointError::InvalidEncoding,
    );

    // A poisoned UNKNOWN key with a TYPED payload, in otherwise valid JSON:
    // the positive precondition is an explicit successful JSON parse — the
    // bytes ARE valid — and the payload is seeded, so the coded error's
    // Debug no-echo assert is not vacuous.
    let poisoned = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":null,"poisoned":{{"token":"{TOKEN_SEED}","nested":{{"kind":7,"words":"{SEED}"}}}}}}"#
    );
    serde_json::from_str::<serde_json::Value>(&poisoned)
        .expect("the poisoned fixture IS valid JSON (positive precondition)");
    assert_refused(
        "poisoned key with typed payload",
        &mut tracker,
        poisoned.as_bytes(),
        AppCheckpointError::InvalidEncoding,
    );

    // The version gate: a well-formed capsule for another format version.
    let mut wrong_version = capsule(
        TARGET,
        Some(&[shop1_row(Some(MARK_A), Some(LEDGER_FIRST), Some(MARK_L1))]),
    );
    wrong_version = wrong_version.replace(r#""version":1"#, r#""version":2"#);
    assert_refused(
        "version 2",
        &mut tracker,
        wrong_version.as_bytes(),
        AppCheckpointError::UnsupportedVersion,
    );

    // The target gate stands AFTER the full validation: a fully valid
    // capsule for another target names the mismatch, never the schema.
    assert_refused(
        "other target",
        &mut tracker,
        capsule(OTHER, Some(&[shop1_row(Some(MARK_A), None, None)])).as_bytes(),
        AppCheckpointError::TargetMismatch,
    );

    // State refusals: values the tracker cannot reach — an empty identity
    // part, an empty mark, a half ledger pair, a channel-less row.
    let state_refusals: Vec<(&str, String)> = vec![
        (
            "empty namespace",
            capsule(
                TARGET,
                Some(&[row_json("", "shop-1", Some(MARK_A), None, None)]),
            ),
        ),
        (
            "empty name",
            capsule(
                TARGET,
                Some(&[row_json("shop", "", Some(MARK_A), None, None)]),
            ),
        ),
        (
            "empty held mark",
            capsule(TARGET, Some(&[shop1_row(Some(""), None, None)])),
        ),
        (
            "empty ledger first",
            capsule(TARGET, Some(&[shop1_row(None, Some(""), Some(MARK_L1))])),
        ),
        (
            "empty ledger last",
            capsule(
                TARGET,
                Some(&[shop1_row(None, Some(LEDGER_FIRST), Some(""))]),
            ),
        ),
        (
            "half ledger first only",
            capsule(TARGET, Some(&[shop1_row(None, Some(LEDGER_FIRST), None)])),
        ),
        (
            "half ledger last only",
            capsule(TARGET, Some(&[shop1_row(None, None, Some(MARK_L1))])),
        ),
        (
            "no channel at all",
            capsule(TARGET, Some(&[shop1_row(None, None, None)])),
        ),
    ];
    for (why, bytes) in state_refusals {
        assert_refused(
            why,
            &mut tracker,
            bytes.as_bytes(),
            AppCheckpointError::InvalidState,
        );
    }

    // A holding tracker with the full row refuses any restore that changed
    // EXACTLY ONE mark: the held mark, the ledger first or the ledger last
    // — each is a different map, never adopted, never a rollback.
    for (why, held, first, last) in [
        (
            "held mark changed",
            Some(MARK_A_RESPELLED),
            Some(LEDGER_FIRST),
            Some(MARK_L1),
        ),
        (
            "ledger first changed",
            Some(MARK_A),
            Some(MARK_A_RESPELLED),
            Some(MARK_L1),
        ),
        (
            "ledger last changed",
            Some(MARK_A),
            Some(LEDGER_FIRST),
            Some(MARK_A_RESPELLED),
        ),
    ] {
        assert_refused(
            why,
            &mut tracker,
            capsule(TARGET, Some(&[shop1_row(held, first, last)])).as_bytes(),
            AppCheckpointError::InvalidState,
        );
    }
    assert_eq!(debug_of(&tracker), held_state, "no refusal moved the state");

    // Spacing and JSON escapes aside, the same map is the same capsule: a
    // freshly spaced spelling of the held map is accepted back, and an
    // escaped mark decodes to its real characters and re-exports canonically.
    tracker
        .restore_checkpoint(
            format!(
                r#"{{ "version" : 1 , "target" : "{TARGET}" , "lastKnown" : [ {row} ] }}"#,
                row = shop1_row(Some(MARK_A), Some(LEDGER_FIRST), Some(MARK_L1)),
            )
            .as_bytes(),
        )
        .expect("spacing is not a difference");
    let escaped = restored_from(
        capsule(
            TARGET,
            Some(&[row_json("op\"s", "quo\\te", Some(MARK_A), None, None)]),
        )
        .as_bytes(),
    );
    assert_eq!(
        canonical_text(&escaped),
        format!(
            r#"{{"version":1,"target":"{TARGET}","lastKnown":[{}]}}"#,
            row_json("op\"s", "quo\\te", Some(MARK_A), None, None)
        ),
        "escapes decode and re-export canonically"
    );
}

#[test]
fn seeded_diagnostics_stay_out_of_the_bytes_across_a_real_restart() {
    let mut tracker = AppTracker::new(TARGET);
    let mut report = fixture_report();

    // The baseline row carries a claiming registration whose payload is the
    // token-shaped sentinel — silent, but real input.
    let mut claimed_row = held_row();
    claimed_row.registration = Some(AppRegistration {
        application: Some(TOKEN_SEED.to_string()),
        environment: None,
    });
    with_apps(
        &mut report,
        rollup(vec![claimed_row, ledger_row(LEDGER_FIRST, MARK_L1)]),
    );
    let batch = observe(&mut tracker, &report, 1_000, 0).expect("the tracker's own target");
    let batch = expect_comparable("the baseline", batch, true, true);
    expect_silent("the baseline is silent", batch);

    // The hold advances: the ACTUALLY EMITTING row carries the seeded
    // registration AND the seeded reason/message context — the words are
    // real input here, and must stay out of the capsule.
    let registration = AppRegistration {
        application: Some(TOKEN_SEED.to_string()),
        environment: Some(SEED.to_string()),
    };
    let message = format!("{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let mut advanced_row = problem(
        "shop",
        "shop-1",
        Some(held(MARK_A_PADDED, SEED, &message)),
        None,
    );
    advanced_row.registration = Some(registration.clone());
    with_apps(
        &mut report,
        rollup(vec![advanced_row, ledger_row(LEDGER_FIRST, MARK_L1)]),
    );
    let batch = observe(&mut tracker, &report, 2_000, u64::MAX).expect("the tracker's own target");
    let batch = expect_comparable("the advance", batch, false, true);
    let fact = expect_degraded("the advance", batch);
    assert_eq!(fact.occurrence, MARK_A_PADDED);
    assert_eq!(fact.reason, SEED, "the seeded reason is the actual input");
    assert_eq!(fact.message, message, "the seeded message rides verbatim");
    assert_eq!(
        fact.registration,
        Some(registration.clone()),
        "the seeded registration rides the emitting fact verbatim"
    );
    assert_eq!(fact.found_at, u64::MAX, "found_at rides exactly");

    // An unknown read whose FULL UiError payload — every field AND actual
    // seeded map keys — rides the refused section: also never the bytes.
    let mut refused = fixture_report();
    with_apps_not_read(&mut refused);
    let batch = observe(&mut tracker, &refused, 3_000, 0).expect("the tracker's own target");
    expect_uncomparable("the refused read", batch, UncomparableReason::NotRead);

    // The file is saved AFTER the reads: the persisted keys are identity
    // and marks only, and no diagnostic ever joined them — checked in the
    // raw bytes AND in the DECODED JSON keys and values.
    let bytes = tracker.checkpoint().expect("the export after the seeds");
    let text = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert_no_seeds("the canonical capsule", &text);
    assert_no_seeds_decoded("the canonical capsule", &text);
    assert_keyset("the canonical capsule", &text, Some(2));
    let dir = owned_dir();
    let path = capsule_path(&dir);
    write_first(&path, &bytes);
    let file_text = String::from_utf8(file_bytes(&path)).expect("utf-8 file");
    assert_no_seeds("the file bytes", &file_text);
    assert_no_seeds_decoded("the file bytes", &file_text);
    assert_owner_only(&path, "after the first owned write");

    // The restart replays no fact and no diagnostic: every subsequent
    // observe on the reopened tracker reports exactly what the original
    // reports — repeats silent, the clearance honest, found_at 0 riding.
    let mut restarted = reopened(&path);
    assert_same_full_state(
        "the reopened tracker holds the writer's exact state",
        &restarted,
        &tracker,
    );
    let continued = observe(&mut tracker, &report, 4_000, 0).expect("the tracker's own target");
    let replayed = observe(&mut restarted, &report, 4_000, 0).expect("the tracker's own target");
    assert_eq!(
        continued, replayed,
        "the restarted tracker observes exactly what the original does"
    );
    assert_no_seeds("the replayed batch debug", &format!("{replayed:?}"));
    assert_eq!(
        canonical_text(&restarted),
        canonical_text(&tracker),
        "the restart converges on the same map"
    );

    // Identity marks are identity, not a secret admission: a capsule whose
    // mark merely looks token-shaped still restores — the codec refuses
    // diagnostics, never identities.
    let mut token_shaped =
        restored_from(capsule(TARGET, Some(&[shop1_row(Some(TOKEN_SEED), None, None)])).as_bytes());
    let text = canonical_text(&token_shaped);
    assert!(
        text.contains(TOKEN_SEED),
        "an identity mark rides by design: {text}"
    );
    let _ = &mut token_shaped;
}
