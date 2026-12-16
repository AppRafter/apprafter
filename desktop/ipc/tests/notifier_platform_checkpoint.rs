// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The platform checkpoint leaf (WI-764), pinned from outside the app crate
//! like [`notifier_platform`]: the [`PlatformTracker`]'s private child codec —
//! auto-loaded through the same `#[path]` harness — exports and restores the
//! tracker's two INDEPENDENT pieces of knowledge as a versioned, key-only V1
//! format, and this file drives the real diff machine through actual owned
//! fixture files under the git-ignored `desktop/target`.
//!
//! Pinned rules: the capsule carries exactly FOUR required root keys —
//! `version` (1), `target`, `conditions` and `candidate` — where `conditions`
//! is `null` (the never-comparable fresh conditions key) or an array of row
//! objects (possibly empty, the known state), each row exactly the three
//! required keys `type` (nonempty raw), `kind` (`healthy` | `attention`) and
//! `lastTransition` (required, `null` exactly for `healthy`), and `candidate`
//! is an object with exactly the two required keys `kind`
//! (`unknown` | `none` | `candidate`) and `value` (`null` exactly for
//! `unknown`/`none`, a NONEMPTY raw string for `candidate`). The tags are
//! closed private spellings, not serde on the business enums; marks and
//! candidate values are OPAQUE raw strings — whitespace is legitimate
//! source, never trimmed, parsed as semver, DNS, a date or anything else;
//! no status, polarity, reason, message, currentness or report word exists
//! in the capsule, and `candidate: none` vs `unknown` are different values
//! of one key, never collapsed.
//!
//! Independence is the point, never conflation: the two keys ride apart, so
//! `conditions: null` with a known `candidate` (a first invalid map still
//! diffs the candidate) and a known conditions map with `candidate: unknown`
//! (a valid map under an empty current candidate) are both reachable, both
//! representable and both restorable. Freshness is the tracker's TOGETHER
//! state — no conditions map AND an unknown candidate — and only such a
//! tracker adopts an arbitrary decoded pair; a tracker holding knowledge of
//! EITHER key accepts only its identically decoded FULL state back (JSON row
//! order and spacing aside), so no restore ever hot-loads one key alone,
//! resets the other, rolls back or wipes a baseline.
//!
//! Strict, fail-closed decode: every required key is required even where
//! nullable — a missing key is an error, `null` is a value — and unknown
//! fields, duplicate keys (raw, never value-normalized), positional arrays
//! at root/row/candidate, unknown tags and wrong types are refused through
//! the shared map-only guard. Rows decode as an ordered sequence FIRST and
//! only then fold into the keyed map, so one condition type twice — even
//! under DIFFERENT marks — is refused instead of silently lost. The whole
//! candidate is fully decoded and validated (schema, cross-invariants and
//! target) before the ONE atomic commit; every refusal — fresh or non-fresh
//! — leaves the whole state and the export bytes untouched.
//!
//! The restart scenarios prove what the file is FOR, through REAL owned
//! 0600 files written from actual tracker exports and reopened into
//! brand-new trackers whose FULL state (derived Debug) and canonical keys
//! are inspected BEFORE any observation: the unknown-first-bad silent
//! baseline and the known-absent `Read(None)` stack produce DIFFERENT
//! capsules and answer differently later (`unknown` → first candidate
//! string is a silent baseline, `none` → the same string is one Update
//! fact); an invalid conditions map holds its EXACT known conditions while
//! the candidate still advances, and an empty candidate holds its EXACT old
//! candidate while valid marks update — both across a real save/reopen;
//! repeats replay nothing, a healthy turn or removal recovers nothing,
//! `NotRead`/`NotChecked` retain both keys, `Read(None)` clears them
//! state-only — and every restart keeps Platform/Pressure/Update facts
//! typed with the caller's exact `found_at` (`0` and [`u64::MAX`]).
//!
//! Privacy is finite and proven on real payloads: a whole seeded
//! [`UiError`] (code, message, help, causes AND actual seeded `fields` map
//! keys and values) rides a `NotRead` input, seeded reason/message words
//! ride the ACTUAL emitting [`ConditionFact`]s, and none of it — checked in
//! the DECODED JSON, not only as raw fragments — ever reaches the saved
//! capsule; the candidate string alone rides by design as the benign
//! update identity. Every observation leaves its source report byte-equal.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::status::{Health, Section, StatusReport, StatusSummary, TargetHeader};
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;

use inputs::project_reading;
use platform::{
    Batch, ConditionFact, PlatformCheckpointError, PlatformFact, PlatformTracker, UpdateFact,
};

/// The fixture header's own target name, so a tracker, a reading and a
/// capsule agree without invention.
const TARGET: &str = "syn-prod";
/// A second target for the mismatch proof.
const OTHER: &str = "syn-dr";
/// The `Ready` row's raw `lastTransitionTime` (first occurrence).
const MARK_A: &str = "2026-01-02T00:00:00Z";
/// A genuinely different raw occurrence mark (never parsed, never equal).
const MARK_B: &str = "2026-01-03T00:00:00Z";
/// The same instant as mark A in another spelling: a different raw string,
/// and so a different mark for every purpose of this capsule.
const MARK_A_RESPELLED: &str = "2026-01-02T00:00:00+00:00";
/// A pure-whitespace raw mark: three spaces, nonempty, never trimmed.
const MARK_SPACES: &str = "   ";
/// The first update candidate: Core's already-computed answer, verbatim.
const CAND_V1: &str = "1.5.0";
/// A genuinely different update candidate.
const CAND_V2: &str = "1.6.0";
/// The padded spelling of candidate V1: the whitespace is part of the
/// identity, and no semver/DNS/date rule ever trims it.
const CAND_SPACES: &str = "  1.5.0  ";
/// A synthetic diagnostic seed a real [`UiError`] payload and the scripted
/// condition words carry; the saved capsule keys must never repeat it, and
/// neither may a schema error's debug output.
const SEED: &str = "confidential-seed-764-words";
/// Synthetic token-shaped sentinel, not a credential.
const TOKEN_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ3aTc2NC1maXh0dXJlIn0.NOT_A_REAL_SIGNATURE";
/// Synthetic kubeconfig-shaped sentinel, not a credential.
const KUBECONFIG_SEED: &str =
    "apiVersion: v1\nkind: Config\nusers:\n- name: wi764-synthetic\n  user:\n    token: NOT_A_REAL_TOKEN\n";
/// Fragments of the sentinels without a JSON-escapable byte, so both a raw
/// byte scan and the DECODED key/value walk cannot miss a spelling ("no
/// escaped absence").
const PRIVACY_FRAGMENTS: [&str; 5] = [
    SEED,
    TOKEN_SEED,
    "wi764-synthetic",
    "NOT_A_REAL_TOKEN",
    "NOT_A_REAL_SIGNATURE",
];

/// A synthetic summary: Core's verdicts and counts as a read would carry
/// them, with the update candidate supplied exactly as Core computed it.
fn summary(upgrade_available: Option<&str>) -> StatusSummary {
    StatusSummary {
        health: Health::Ok,
        approvals: Some(0),
        problem_apps: Some(0),
        platform_version: Some("1.4.2".to_string()),
        upgrade_available: upgrade_available.map(str::to_string),
        node_disk_pressure: false,
    }
}

/// A synthetic target header: the name every tracker below is built for.
fn header() -> TargetHeader {
    TargetHeader {
        name: TARGET.to_string(),
        cluster_name: Some("syn-cluster".to_string()),
        tier: Some("tier-1".to_string()),
        provider: None,
    }
}

/// A report with nothing read yet: every section `NotChecked`, reached, so
/// the platform section and the summary candidate are the only things a
/// test has to overwrite.
fn bare(upgrade_available: Option<&str>) -> StatusReport {
    StatusReport {
        target: header(),
        reach: ClusterReach::Reached,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: summary(upgrade_available),
    }
}

/// A stack view with the given conditions and an unpinned 1.4.2
/// installation: versions ride along but only Core's summary candidate
/// drives updates.
fn view(conditions: Vec<ConditionView>) -> PlatformStackView {
    PlatformStackView {
        versions: Versions {
            current: Some("1.4.2".to_string()),
            target: Some("1.4.2".to_string()),
            available: Some("1.4.2".to_string()),
            last_upstream_check: None,
        },
        conditions,
        backups: BackupFacts {
            enabled: false,
            operator_reports: true,
            last_prune: None,
        },
    }
}

/// One condition exactly as the operator wrote it: raw strings throughout,
/// the polarity exactly as Core's own view carried it (`None` is an
/// unclassified type), and the raw mark supplied opaque or absent. The
/// reason and message are the caller's raw words — a fact's payload later,
/// never capsule state.
fn condition(
    type_: &str,
    status: &str,
    polarity: Option<ConditionPolarity>,
    last_transition: Option<&str>,
    reason: &str,
    message: &str,
) -> ConditionView {
    ConditionView {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: reason.to_string(),
        message: message.to_string(),
        polarity,
        not_current: false,
        last_transition: last_transition.map(str::to_string),
    }
}

/// The report with its platform section read: `Read(Some(view))`, a known
/// stack.
fn with_platform(report: StatusReport, stack: PlatformStackView) -> StatusReport {
    let mut report = report;
    report.platform = Section::Read { value: Some(stack) };
    report
}

/// Scripted input: the platform section answered and holds NO stack — the
/// known absent state, never an unknown class.
fn with_platform_absent(report: StatusReport) -> StatusReport {
    let mut report = report;
    report.platform = Section::Read { value: None };
    report
}

/// Scripted input: the platform section was asked for and refused — the
/// WHOLE [`UiError`] payload is seeded: code, message, help, causes AND
/// actual seeded map keys and values. The input preconditions are asserted
/// here, so every user of this fixture knows the payload was really there.
fn with_platform_not_read(report: StatusReport) -> StatusReport {
    let mut report = report;
    let payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    report.platform = Section::NotRead {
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
    if let Section::NotRead { error } = &report.platform {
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
        assert_eq!(
            error.fields.get(&format!("fields.{SEED}")),
            Some(&serde_json::Value::String(TOKEN_SEED.to_string()))
        );
        assert_eq!(
            error.fields.get("fields.kubeconfig"),
            Some(&serde_json::Value::String(KUBECONFIG_SEED.to_string()))
        );
    } else {
        panic!("the fixture must carry the actual NotRead error payload");
    }
    report
}

/// Scripted input: the platform section was never asked.
fn with_platform_not_checked(report: StatusReport) -> StatusReport {
    let mut report = report;
    report.platform = Section::NotChecked;
    report
}

/// A first bad stack: `Ready=False` (positive → attention, mark A) and
/// `NodeDiskPressure=True` (the pressure kind, mark B).
fn bad_view() -> PlatformStackView {
    view(vec![
        condition(
            "Ready",
            "False",
            Some(ConditionPolarity::Positive),
            Some(MARK_A),
            SEED,
            SEED,
        ),
        condition(
            "NodeDiskPressure",
            "True",
            Some(ConditionPolarity::Negative),
            Some(MARK_B),
            SEED,
            SEED,
        ),
    ])
}

/// An INVALID stack for the tracker's own rules: the same condition type
/// twice, its explicit ambiguous map — never decodable, never state.
fn duplicate_type_view() -> PlatformStackView {
    view(vec![
        condition(
            "Ready",
            "False",
            Some(ConditionPolarity::Positive),
            Some(MARK_A),
            SEED,
            SEED,
        ),
        condition(
            "Ready",
            "False",
            Some(ConditionPolarity::Positive),
            Some(MARK_B),
            SEED,
            SEED,
        ),
    ])
}

/// A healthy stack: `Ready=True` (positive → healthy, no mark needed).
fn healthy_view() -> PlatformStackView {
    view(vec![condition(
        "Ready",
        "True",
        Some(ConditionPolarity::Positive),
        Some(MARK_A),
        SEED,
        SEED,
    )])
}

/// The tracker's observation seam: the report projected at a fixed
/// `checked_at`, observed with the caller's exact `found_at`; the source
/// report must survive every observation byte for byte.
fn observe(tracker: &mut PlatformTracker, report: &StatusReport, found_at: u64) -> Batch {
    let source = report.clone();
    let reading = project_reading(report, 1_000);
    let batch = tracker
        .observe(&reading, found_at)
        .expect("the reading belongs to this tracker's target");
    assert_eq!(
        report, &source,
        "every observation leaves its source report intact"
    );
    batch
}

/// The condition facts of a batch, in batch order.
fn conditions(batch: &Batch) -> Vec<&ConditionFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Condition(condition) => Some(condition),
            PlatformFact::Update(_) => None,
        })
        .collect()
}

/// The update facts of a batch, in batch order.
fn updates(batch: &Batch) -> Vec<&UpdateFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Update(update) => Some(update),
            PlatformFact::Condition(_) => None,
        })
        .collect()
}

/// The batch emitted no fact at all, with the reason named in the panic.
fn expect_silent(why: &str, batch: &Batch) {
    assert!(
        batch.facts.is_empty(),
        "{why} must stay silent: {:?}",
        batch.facts
    );
}

/// The batch's exact condition facts: `expected_len` of them, every target
/// its own, every `found_at` exactly the caller's, every kind one of the
/// frozen `Platform`/`Pressure`.
fn expect_conditions(why: &str, batch: &Batch, expected_len: usize, found_at: u64) {
    let got = conditions(batch);
    assert_eq!(got.len(), expected_len, "{why}: {:?}", batch.facts);
    for fact in got {
        assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
        assert_eq!(fact.found_at, found_at, "{why}: {fact:?}");
        assert!(
            fact.kind == InboxKind::Platform || fact.kind == InboxKind::Pressure,
            "{why}: {fact:?}"
        );
    }
}

/// The batch's exact update facts: `expected_len` of them, every kind the
/// frozen [`InboxKind::Update`], every target its own, every candidate the
/// named raw string, every instant exactly the caller's.
fn expect_updates(why: &str, batch: &Batch, expected_len: usize, candidate: &str, found_at: u64) {
    let got = updates(batch);
    assert_eq!(got.len(), expected_len, "{why}: {:?}", batch.facts);
    for fact in got {
        assert_eq!(fact.kind, InboxKind::Update, "{why}: {fact:?}");
        assert_eq!(fact.target, TARGET, "{why}: {fact:?}");
        assert_eq!(fact.candidate, candidate, "{why}: {fact:?}");
        assert_eq!(fact.found_at, found_at, "{why}: {fact:?}");
    }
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
        .prefix("wi764-checkpoint-")
        .tempdir_in(target)
        .expect("an owned temp dir under the ignored desktop/target")
}

/// The capsule file's path inside `dir`.
fn capsule_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("platform-keys.json")
}

/// The first write of the capsule file: `cli_core::owner_only::create_new`,
/// owner-only before its first byte, bytes flushed.
fn write_first(path: &Path, bytes: &[u8]) {
    let mut file = cli_core::owner_only::create_new(path).expect("the first owned write");
    file.write_all(bytes).expect("the first bytes written");
    file.flush().expect("the first bytes flushed");
}

/// The first write of an owned file from an ACTUAL tracker export: the
/// canonical bytes leave the tracker only as `checkpoint()`'s return value
/// and go straight to the owner-only file.
fn write_actual_file(path: &Path, tracker: &PlatformTracker, why: &str) -> Vec<u8> {
    let bytes = tracker
        .checkpoint()
        .unwrap_or_else(|e| panic!("{why}: {e:?}"));
    write_first(path, &bytes);
    bytes
}

/// A later write of the capsule file: `cli_core::fsutil::atomic_replace`
/// with the owner-only mode, never a truncate-in-place.
fn rewrite(path: &Path, bytes: &[u8]) {
    cli_core::fsutil::atomic_replace(path, bytes, "wi764-checkpoint", Some(0o600))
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
fn restored_from(bytes: &[u8]) -> PlatformTracker {
    let mut tracker = PlatformTracker::new(TARGET);
    tracker
        .restore_checkpoint(bytes)
        .expect("the capsule restores into a fresh tracker");
    tracker
}

/// The capsule file reopened into a brand-new tracker — the restart path.
fn reopened(path: &Path) -> PlatformTracker {
    restored_from(&file_bytes(path))
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &PlatformTracker) -> String {
    format!("{tracker:?}")
}

/// Two trackers hold the exact same FULL state: derived Debug equality on
/// the actual target, condition marks and candidate — never a canonical
/// string stand-in.
fn assert_same_full_state(why: &str, left: &PlatformTracker, right: &PlatformTracker) {
    assert_eq!(debug_of(left), debug_of(right), "{why}");
}

/// The canonical capsule text, failing loudly on any export error.
fn canonical_text(tracker: &PlatformTracker) -> String {
    String::from_utf8(tracker.checkpoint().expect("a valid export")).expect("utf-8 capsule")
}

/// The tracker's canonical bytes, failing loudly on any export error.
fn canonical_bytes(tracker: &PlatformTracker) -> Vec<u8> {
    tracker.checkpoint().expect("a valid export")
}

/// One crafted V1 row as raw JSON: every key spelled explicitly, `null`
/// included — the exact key set, never a shorthand.
fn row_json(type_: &str, kind: &str, last_transition: Option<&str>) -> String {
    let mark = match last_transition {
        Some(mark) => serde_json::to_string(mark).expect("a json string"),
        None => "null".to_string(),
    };
    let spelled_type = serde_json::to_string(type_).expect("a json string");
    format!(r#"{{"type":{spelled_type},"kind":"{kind}","lastTransition":{mark}}}"#)
}

/// The canonical healthy row.
fn healthy_row(type_: &str) -> String {
    row_json(type_, "healthy", None)
}

/// The canonical attention row with the given raw mark.
fn attention_row(type_: &str, mark: &str) -> String {
    row_json(type_, "attention", Some(mark))
}

/// One crafted V1 candidate object as raw JSON: both keys explicit, `null`
/// included — the exact key set, never a shorthand.
fn candidate_json(kind: &str, value: Option<&str>) -> String {
    let value = match value {
        Some(value) => serde_json::to_string(value).expect("a json string"),
        None => "null".to_string(),
    };
    format!(r#"{{"kind":"{kind}","value":{value}}}"#)
}

/// One crafted V1 capsule as raw JSON: the exact four root keys,
/// `conditions` `null` or the given rows in the given order, and the given
/// candidate object.
fn capsule(target: &str, rows: Option<&[String]>, candidate: &str) -> String {
    let rows = match rows {
        None => "null".to_string(),
        Some(rows) => format!("[{}]", rows.join(",")),
    };
    let spelled_target = serde_json::to_string(target).expect("a json string");
    format!(
        r#"{{"version":1,"target":{spelled_target},"conditions":{rows},"candidate":{candidate}}}"#
    )
}

/// The canonical fresh candidate spelling.
fn candidate_unknown() -> String {
    candidate_json("unknown", None)
}

/// The canonical known-absent candidate spelling.
fn candidate_none() -> String {
    candidate_json("none", None)
}

/// The canonical known candidate spelling with the given raw value.
fn candidate_value(value: &str) -> String {
    candidate_json("candidate", Some(value))
}

/// Asserts the capsule text carries exactly the four root keys and, when
/// rows are present, exactly the three row keys per row and exactly the two
/// candidate keys — nothing else ever rides the bytes.
fn assert_keyset(why: &str, text: &str, expected_rows: Option<usize>) {
    let value: serde_json::Value =
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{why}: not json: {e}"));
    let root = value
        .as_object()
        .unwrap_or_else(|| panic!("{why}: no root object: {text}"));
    let root_keys: BTreeSet<_> = root.keys().map(String::as_str).collect();
    assert_eq!(
        root_keys,
        BTreeSet::from(["version", "target", "conditions", "candidate"]),
        "{why}: {root_keys:?}"
    );
    assert_eq!(root["version"], 1, "{why}: {text}");
    let candidate = root["candidate"]
        .as_object()
        .unwrap_or_else(|| panic!("{why}: candidate is no object: {text}"));
    let candidate_keys: BTreeSet<_> = candidate.keys().map(String::as_str).collect();
    assert_eq!(
        candidate_keys,
        BTreeSet::from(["kind", "value"]),
        "{why}: {candidate_keys:?}"
    );
    match expected_rows {
        None => assert_eq!(root["conditions"], serde_json::Value::Null, "{why}"),
        Some(len) => {
            let rows = root["conditions"]
                .as_array()
                .unwrap_or_else(|| panic!("{why}: conditions is no array: {text}"));
            assert_eq!(rows.len(), len, "{why}: {text}");
            for row in rows {
                let row = row
                    .as_object()
                    .unwrap_or_else(|| panic!("{why}: row is no object: {text}"));
                let row_keys: BTreeSet<_> = row.keys().map(String::as_str).collect();
                assert_eq!(
                    row_keys,
                    BTreeSet::from(["type", "kind", "lastTransition"]),
                    "{why}: {row_keys:?}"
                );
            }
        }
    }
}

/// Asserts none of the synthetic diagnostics reaches the raw bytes: every
/// privacy fragment is absent from the raw text, and no JSON escape can
/// hide one (the fragments carry no escapable byte).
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
fn assert_refused(
    why: &str,
    tracker: &mut PlatformTracker,
    bytes: &[u8],
    expected: PlatformCheckpointError,
) {
    let before_debug = debug_of(tracker);
    let before_export = canonical_bytes(tracker);
    let error = tracker
        .restore_checkpoint(bytes)
        .expect_err(&format!("{why} must be refused"));
    assert_eq!(error, expected, "{why}: {error:?}");
    assert_eq!(debug_of(tracker), before_debug, "{why}: state moved");
    assert_eq!(
        canonical_bytes(tracker),
        before_export,
        "{why}: export bytes moved"
    );
    let debug = format!("{error:?}");
    assert_no_seeds(&format!("{why} error debug"), &debug);
}

/// Restores `bytes` into a FRESH tracker and asserts the exact coded error:
/// a refused fresh tracker must still be exactly fresh — the FULL derived
/// Debug is identical to a never-fed tracker's, not only the canonical
/// capsule shape — proving nothing was adopted into any field.
fn assert_refused_fresh(why: &str, bytes: &[u8], expected: PlatformCheckpointError) {
    let untouched = PlatformTracker::new(TARGET);
    let mut tracker = PlatformTracker::new(TARGET);
    let error = tracker
        .restore_checkpoint(bytes)
        .expect_err(&format!("{why} must be refused"));
    assert_eq!(error, expected, "{why}: {error:?}");
    assert_eq!(
        debug_of(&tracker),
        debug_of(&untouched),
        "{why}: a refused restore must leave the FULL fresh state untouched"
    );
    assert_eq!(
        canonical_text(&tracker),
        fresh_capsule(TARGET),
        "{why}: a refused restore must leave the tracker fresh"
    );
}

/// A tracker at the first bad baseline (marks A/B, candidate V1): the
/// standard known state, reached through real reads, silently.
fn baselined_bad_tracker() -> PlatformTracker {
    let mut tracker = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        0,
    );
    expect_silent("the first known bad map is a baseline, not a burst", &batch);
    tracker
}

/// A tracker at the known-absent state (`Read(None)`): the other known
/// baseline, reached through a real read, silently.
fn known_absent_tracker() -> PlatformTracker {
    let mut tracker = PlatformTracker::new(TARGET);
    let batch = observe(&mut tracker, &with_platform_absent(bare(None)), 0);
    expect_silent("the known absent stack commits silently", &batch);
    tracker
}

/// The fresh capsule's exact canonical spelling: `null` conditions, an
/// `unknown` candidate, nothing else.
fn fresh_capsule(target: &str) -> String {
    capsule(target, None, &candidate_unknown())
}

#[test]
fn fresh_tracker_exports_the_exact_fresh_capsule() {
    let tracker = PlatformTracker::new(TARGET);
    let text = canonical_text(&tracker);
    assert_eq!(
        text,
        fresh_capsule(TARGET),
        "the fresh capsule is exactly the fresh spelling: {text}"
    );
    assert_keyset("the fresh capsule", &text, None);
    assert_eq!(
        canonical_bytes(&tracker),
        canonical_bytes(&PlatformTracker::new(TARGET)),
        "two fresh trackers export identical bytes"
    );
    let restored = restored_from(text.as_bytes());
    assert_same_full_state(
        "the fresh capsule restores into an identical fresh tracker",
        &restored,
        &PlatformTracker::new(TARGET),
    );
    let mut other = PlatformTracker::new(OTHER);
    let error = other
        .restore_checkpoint(text.as_bytes())
        .expect_err("a foreign fresh capsule must not adopt its target");
    assert_eq!(
        error,
        PlatformCheckpointError::TargetMismatch,
        "the fresh capsule still names its target: {error:?}"
    );
}

#[test]
fn every_reachable_combo_round_trips_with_exact_keys() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // The first write creates the owned file; later writes replace it
    // atomically — one owned file per test, never a second create_new.
    let written = std::cell::Cell::new(false);
    let check = |tracker: &PlatformTracker, rows: Option<usize>, why: &str| {
        let text = canonical_text(tracker);
        assert_keyset(&format!("{why} keyset"), &text, rows);
        let bytes = tracker
            .checkpoint()
            .unwrap_or_else(|e| panic!("{why}: {e:?}"));
        if written.get() {
            rewrite(&path, &bytes);
        } else {
            write_first(&path, &bytes);
            written.set(true);
        }
        assert_owner_only(&path, why);
        let reopened = reopened(&path);
        assert_same_full_state(&format!("{why} file round trip"), &reopened, tracker);
        assert_eq!(
            canonical_text(&reopened),
            text,
            "{why}: a reopened tracker re-exports identical bytes"
        );
    };
    // Fresh: no conditions map AND an unknown candidate — one capsule.
    check(&PlatformTracker::new(TARGET), None, "fresh");
    // Known absent: `Read(None)` commits the known-empty map and `none`.
    check(&known_absent_tracker(), Some(0), "known absent");
    // First bad map + candidate: marks and candidate knowledge together.
    check(&baselined_bad_tracker(), Some(2), "first bad baseline");
    // A first INVALID map still diffs the candidate: null conditions with a
    // known candidate — reachable, representable, never conflated.
    let mut invalid_map_tracker = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut invalid_map_tracker,
        &with_platform(bare(Some(CAND_V1)), duplicate_type_view()),
        0,
    );
    expect_silent("an invalid map and a first candidate both baseline", &batch);
    check(&invalid_map_tracker, None, "invalid map, known candidate");
    // The same with a known-absent candidate: null conditions, `none`.
    let mut invalid_absent = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut invalid_absent,
        &with_platform(bare(None), duplicate_type_view()),
        0,
    );
    expect_silent(
        "an invalid map and an absent candidate both baseline",
        &batch,
    );
    check(&invalid_absent, None, "invalid map, absent candidate");
    // A valid map under an EMPTY current candidate: known conditions with an
    // unknown candidate — reachable, representable, never conflated.
    let mut empty_candidate = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut empty_candidate,
        &with_platform(bare(Some("")), healthy_view()),
        0,
    );
    expect_silent("a valid map baselines under an empty candidate", &batch);
    check(&empty_candidate, Some(1), "known map, unknown candidate");
}

#[test]
fn known_bad_and_known_absent_files_answer_differently_later() {
    let dir = owned_dir();
    let bad_path = capsule_path(&dir).with_extension("unknown.json");
    let absent_path = capsule_path(&dir).with_extension("absent.json");

    // The KNOWN-BAD baseline: first bad map + candidate, silent, then FILE.
    // (This holder already holds knowledge: it is NOT the fresh capsule.)
    let bad_tracker = baselined_bad_tracker();
    let bad_bytes = write_actual_file(&bad_path, &bad_tracker, "known-bad baseline");
    assert_owner_only(&bad_path, "known-bad baseline file");
    let bad_text = String::from_utf8(bad_bytes.clone()).expect("utf-8 capsule");
    assert_keyset("the known-bad baseline capsule", &bad_text, Some(2));
    let bad_canonical = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[{},{}],"candidate":{}}}"#,
        attention_row("NodeDiskPressure", MARK_B),
        attention_row("Ready", MARK_A),
        candidate_value(CAND_V1),
    );
    assert_eq!(
        bad_text, bad_canonical,
        "the known-bad baseline capsule names its exact marks and candidate"
    );

    // The KNOWN-ABSENT baseline: `Read(None)`, silent, then FILE.
    let absent_tracker = known_absent_tracker();
    let absent_bytes = write_actual_file(&absent_path, &absent_tracker, "absent baseline");
    let absent_text = String::from_utf8(absent_bytes.clone()).expect("utf-8 capsule");
    assert_keyset("the absent baseline capsule", &absent_text, Some(0));
    let absent_canonical = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{}}}"#,
        candidate_none(),
    );
    assert_eq!(
        absent_text, absent_canonical,
        "the absent capsule is the known-empty map plus `none`"
    );
    assert_ne!(
        bad_bytes, absent_bytes,
        "known-bad and absent are different capsules, never one merged state"
    );

    // Reopen BOTH into brand-new trackers and inspect the FULL state and its
    // canonical keys BEFORE any observation can mask a loss.
    let reopened_bad = reopened(&bad_path);
    assert_same_full_state("known-bad reopen", &reopened_bad, &bad_tracker);
    let bad_debug = debug_of(&reopened_bad);
    assert!(
        bad_debug.contains(r#"target: "syn-prod""#)
            && bad_debug.contains(&format!(r#"last_transition: "{MARK_A}""#))
            && bad_debug.contains(&format!(r#"last_transition: "{MARK_B}""#))
            && bad_debug.contains(&format!(r#"Candidate("{CAND_V1}")"#)),
        "the reopened known-bad tracker's canonical keys: {bad_debug}"
    );
    let reopened_absent = reopened(&absent_path);
    assert_same_full_state("absent reopen", &reopened_absent, &absent_tracker);
    let absent_debug = debug_of(&reopened_absent);
    assert!(
        absent_debug.contains("conditions: Some({})") && absent_debug.contains("candidate: None"),
        "the reopened absent tracker's canonical keys: {absent_debug}"
    );

    // The REOPENED KNOWN-BAD tracker repeats silently, then emits the typed
    // Platform + Pressure + Update facts with the caller's exact `found_at`.
    let mut tracker = reopened_bad;
    let repeat = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        7,
    );
    expect_silent("a repeat of the whole known state replays nothing", &repeat);
    let later = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_V2)),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_A),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        u64::MAX,
    );
    expect_conditions(
        "new raw marks across the file are typed facts",
        &later,
        2,
        u64::MAX,
    );
    expect_updates(
        "a changed candidate across the file is one Update",
        &later,
        1,
        CAND_V2,
        u64::MAX,
    );
    let kinds: Vec<_> = conditions(&later).iter().map(|f| f.kind).collect();
    assert!(
        kinds.contains(&InboxKind::Platform) && kinds.contains(&InboxKind::Pressure),
        "the two attention kinds are typed side by side: {kinds:?}"
    );

    // The REOPENED ABSENT tracker answers DIFFERENTLY to the same first
    // candidate string: `none` → string is a change, one Update fact.
    let mut tracker = reopened_absent;
    let first_string = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), healthy_view()),
        0,
    );
    assert!(
        conditions(&first_string).is_empty(),
        "the healthy map under an empty known map emits no conditions: {:?}",
        first_string.facts
    );
    expect_updates(
        "none to string emits where unknown stayed silent",
        &first_string,
        1,
        CAND_V1,
        0,
    );
}

#[test]
fn invalid_map_holds_conditions_while_candidate_advances_across_file() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A known bad map first: marks and a candidate, silently.
    let mut tracker = baselined_bad_tracker();
    // An INVALID (ambiguous) map retains the exact known conditions while
    // the candidate still advances — the independent key never conflates.
    let advanced = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V2)), duplicate_type_view()),
        5,
    );
    assert!(
        conditions(&advanced).is_empty(),
        "an ambiguous map diffs nothing: {:?}",
        advanced.facts
    );
    expect_updates(
        "the independent candidate advances under an invalid map",
        &advanced,
        1,
        CAND_V2,
        5,
    );
    let known = canonical_text(&tracker);
    assert_keyset("the advanced capsule", &known, Some(2));
    // FILE the selected state, reopen it, verify both keys before observing.
    write_actual_file(&path, &tracker, "advanced state");
    assert_owner_only(&path, "advanced state file");
    let reopened = reopened(&path);
    assert_same_full_state("advanced reopen", &reopened, &tracker);
    let debug = debug_of(&reopened);
    assert!(
        debug.contains(&format!(r#"last_transition: "{MARK_A}""#))
            && debug.contains(&format!(r#"last_transition: "{MARK_B}""#))
            && debug.contains(&format!(r#"Candidate("{CAND_V2}")"#)),
        "the reopened tracker holds exact marks AND the advanced candidate: {debug}"
    );
    // The retained conditions still diff after the file: a new Ready mark.
    // The observation continues on the REOPENED tracker, never the old live
    // instance, so a later read cannot mask or normalize the held history.
    let mut tracker = reopened;
    let third = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_V2)),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        6,
    );
    expect_conditions("marks still diff after the file", &third, 1, 6);
    assert_eq!(
        conditions(&third)[0].condition_type,
        "Ready",
        "the new mark"
    );
    assert!(
        updates(&third).is_empty(),
        "the candidate repeat replays nothing: {:?}",
        third.facts
    );
}

#[test]
fn empty_candidate_holds_exact_old_candidate_while_marks_update() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // Known state: marks A/B and candidate V1.
    let mut tracker = baselined_bad_tracker();
    // A VALID map with a new Ready mark, but Core's candidate is EMPTY: the
    // empty candidate is retained EXACTLY while the marks still update.
    let updated = observe(
        &mut tracker,
        &with_platform(
            bare(Some("")),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        3,
    );
    expect_conditions(
        "a valid map updates marks under an empty candidate",
        &updated,
        1,
        3,
    );
    assert_eq!(
        conditions(&updated)[0].condition_type,
        "Ready",
        "the new mark"
    );
    assert!(
        updates(&updated).is_empty(),
        "an empty candidate holds the exact old one: {:?}",
        updated.facts
    );
    // FILE the selected state, reopen, and verify the held candidate is
    // EXACTLY V1 — not cleared, not rewritten, not conflated.
    write_actual_file(&path, &tracker, "held candidate state");
    let reopened = reopened(&path);
    assert_same_full_state("held candidate reopen", &reopened, &tracker);
    let text = canonical_text(&reopened);
    assert!(
        text.contains(&format!(r#""candidate":{}"#, candidate_value(CAND_V1))),
        "the reopened capsule holds the exact old candidate: {text}"
    );
    // The retained candidate still diffs after the file — again on the
    // REOPENED tracker, so the held V1 is proven on the restarted state.
    let mut tracker = reopened;
    let later = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V2)), healthy_view()),
        4,
    );
    expect_updates(
        "the retained candidate still diffs across the file",
        &later,
        1,
        CAND_V2,
        4,
    );
}

#[test]
fn conditions_some_candidate_unknown_is_reachable_and_survives_the_file() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A fresh tracker, a VALID map, an EMPTY current candidate: the map
    // commits while the candidate holds `unknown` — a valid cross state.
    let mut tracker = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut tracker,
        &with_platform(bare(Some("")), healthy_view()),
        0,
    );
    expect_silent("the valid map baselines silently", &batch);
    let text = canonical_text(&tracker);
    assert_keyset("the mixed capsule", &text, Some(1));
    assert!(
        text.contains(&healthy_row("Ready")) && text.contains(&candidate_unknown()),
        "the capsule carries the map AND the unknown candidate apart: {text}"
    );
    assert_ne!(
        text,
        fresh_capsule(TARGET),
        "a known map with an unknown candidate is never the fresh capsule"
    );
    // FILE, reopen, inspect BEFORE observing.
    write_actual_file(&path, &tracker, "mixed state");
    let reopened = reopened(&path);
    assert_same_full_state("mixed reopen", &reopened, &tracker);
    let debug = debug_of(&reopened);
    assert!(
        debug.contains("conditions: Some({\"Ready\": Healthy})")
            && debug.contains("candidate: Unknown"),
        "the reopened tracker holds the healthy mark and the unknown candidate: {debug}"
    );
    // After the file the candidate baselines silently (first candidate
    // knowledge) and the marks still diff (healthy → attention).
    let mut tracker = reopened;
    let first_candidate = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), healthy_view()),
        1,
    );
    expect_silent(
        "unknown to first string baselines, never replays",
        &first_candidate,
    );
    let turn = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_V1)),
            view(vec![condition(
                "Ready",
                "False",
                Some(ConditionPolarity::Positive),
                Some(MARK_B),
                SEED,
                SEED,
            )]),
        ),
        2,
    );
    expect_conditions("healthy to attention across the file is fresh", &turn, 1, 2);
    assert_eq!(conditions(&turn)[0].condition_type, "Ready", "the new mark");
    assert!(
        updates(&turn).is_empty(),
        "the candidate repeat replays nothing: {:?}",
        turn.facts
    );
}

#[test]
fn fresh_restore_adopts_the_exact_decoded_pair_and_re_stores_idempotently() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A real tracker's capsule adopts into a fresh tracker EXACTLY.
    let known = baselined_bad_tracker();
    let bytes = write_actual_file(&path, &known, "adoption source");
    let restored = restored_from(&bytes);
    assert_same_full_state("fresh adoption", &restored, &known);
    // Idempotent re-restore: the identical capsule again is accepted.
    let mut tracker = restored;
    tracker
        .restore_checkpoint(&bytes)
        .expect("the identical capsule re-restores idempotently");
    assert_same_full_state("idempotent re-restore", &tracker, &known);
    // JSON row REORDER is the same decoded map: accepted, non-fresh holder.
    let reordered = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[{},{}],"candidate":{}}}"#,
        attention_row("Ready", MARK_A),
        attention_row("NodeDiskPressure", MARK_B),
        candidate_value(CAND_V1),
    );
    assert_ne!(
        reordered,
        String::from_utf8(bytes.clone()).expect("utf-8 capsule"),
        "the reordered spelling is genuinely different bytes"
    );
    tracker
        .restore_checkpoint(reordered.as_bytes())
        .expect("a reordered multirow capsule is the same decoded map");
    assert_same_full_state("reorder idempotence", &tracker, &known);
    // Spacing variants are the same decoded state too.
    let spaced = format!(
        r#"{{ "version" : 1 , "target" : "{TARGET}" , "conditions" : [ {} , {} ] , "candidate" : {} }}"#,
        attention_row("NodeDiskPressure", MARK_B),
        attention_row("Ready", MARK_A),
        candidate_value(CAND_V1),
    );
    tracker
        .restore_checkpoint(spaced.as_bytes())
        .expect("spacing never changes the decoded state");
    assert_same_full_state("spacing idempotence", &tracker, &known);
    // A respelled raw mark is a DIFFERENT restore: refused, never normalized.
    let respelled = capsule(
        TARGET,
        Some(&[
            attention_row("NodeDiskPressure", MARK_B),
            attention_row("Ready", MARK_A_RESPELLED),
        ]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a respelled mark is a different map",
        &mut tracker,
        respelled.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
}

#[test]
fn nonfresh_restore_accepts_only_the_identical_full_state() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = baselined_bad_tracker();
    let bytes = write_actual_file(&path, &tracker, "known state");
    let known = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    let rows = [
        attention_row("NodeDiskPressure", MARK_B),
        attention_row("Ready", MARK_A),
    ];
    // The fresh capsule resets nothing: refused, state-only, no wipe.
    assert_refused(
        "the fresh capsule never resets a known tracker",
        &mut tracker,
        fresh_capsule(TARGET).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // A conditions reset (null) with the same candidate: refused.
    let conditions_reset = capsule(TARGET, None, &candidate_value(CAND_V1));
    assert_refused(
        "a null conditions reset alone is refused",
        &mut tracker,
        conditions_reset.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // A candidate reset (unknown) with the same map: refused.
    let candidate_reset = capsule(TARGET, Some(&rows), &candidate_unknown());
    assert_refused(
        "an unknown candidate reset alone is refused",
        &mut tracker,
        candidate_reset.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // One changed mark: refused — never a partial hot-load.
    let changed_mark = capsule(
        TARGET,
        Some(&[
            attention_row("NodeDiskPressure", MARK_B),
            attention_row("Ready", MARK_B),
        ]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a changed mark is a different state",
        &mut tracker,
        changed_mark.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // One missing row: refused — never a silent wipe of one key.
    let missing_row = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a missing row is a different state",
        &mut tracker,
        missing_row.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // A changed candidate: refused.
    let changed_candidate = capsule(TARGET, Some(&rows), &candidate_value(CAND_V2));
    assert_refused(
        "a changed candidate is a different state",
        &mut tracker,
        changed_candidate.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // A different candidate spelling (padded): refused — no trim, ever.
    let padded_candidate = capsule(TARGET, Some(&rows), &candidate_value(CAND_SPACES));
    assert_refused(
        "a respelled candidate is a different state",
        &mut tracker,
        padded_candidate.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // The identical capsule itself stays accepted through it all.
    tracker
        .restore_checkpoint(&bytes)
        .expect("the identical capsule keeps restoring");
    assert_eq!(canonical_text(&tracker), known, "nothing moved");
}

#[test]
fn the_target_gate_stands_behind_the_full_validation() {
    let mut tracker = baselined_bad_tracker();
    // A fully VALID foreign capsule: refused as TargetMismatch, atomic.
    let foreign = capsule(
        OTHER,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a valid foreign capsule is a target mismatch",
        &mut tracker,
        foreign.as_bytes(),
        PlatformCheckpointError::TargetMismatch,
    );
    // An INVALID foreign capsule: refused as a state error — the whole
    // validation runs before the target gate, never ahead of it.
    let foreign_invalid = capsule(
        OTHER,
        Some(&[row_json("Ready", "healthy", Some(MARK_A))]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "an invalid foreign capsule fails validation first",
        &mut tracker,
        foreign_invalid.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    let foreign_broken = format!(r#"{{"version":1,"target":"{OTHER}","conditions":}}"#);
    assert_refused(
        "an unparseable foreign capsule fails decode first",
        &mut tracker,
        foreign_broken.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A fresh tracker refuses a foreign capsule without adopting anything.
    assert_refused_fresh(
        "a foreign capsule never enters a fresh tracker",
        foreign.as_bytes(),
        PlatformCheckpointError::TargetMismatch,
    );
}

#[test]
fn the_version_gate_is_coded() {
    let valid = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    );
    // Version 0 and 2 decode but name a format this codec does not carry.
    for version in [0u8, 2] {
        let bytes = valid.replacen(r#""version":1,"#, &format!(r#""version":{version},"#), 1);
        assert_refused_fresh(
            &format!("version {version} is unsupported"),
            bytes.as_bytes(),
            PlatformCheckpointError::UnsupportedVersion,
        );
    }
    // A missing version key is an encoding error, never a default.
    let missing = valid.replacen(r#""version":1,"#, "", 1);
    assert_refused_fresh(
        "a missing version key",
        missing.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A mistyped version is an encoding error, never a coercion.
    let mistyped = valid.replacen(r#""version":1,"#, r#""version":"1","#, 1);
    assert_refused_fresh(
        "a string version",
        mistyped.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
}

#[test]
fn each_root_key_is_required_individually() {
    // The empty known map keeps the surgery below exact.
    let valid = capsule(TARGET, Some(&[]), &candidate_value(CAND_V1));
    let no_version = valid.replacen(r#""version":1,"#, "", 1);
    assert_refused_fresh(
        "root without version",
        no_version.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    let no_target = valid.replacen(&format!(r#""target":"{TARGET}","#), "", 1);
    assert_refused_fresh(
        "root without target",
        no_target.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    let no_conditions = valid.replacen(r#""conditions":[],"#, "", 1);
    assert_refused_fresh(
        "root without conditions",
        no_conditions.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    let no_candidate = valid.replacen(
        &format!(r#","candidate":{}"#, candidate_value(CAND_V1)),
        "",
        1,
    );
    assert_refused_fresh(
        "root without candidate",
        no_candidate.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // `null` conditions is a VALUE; the missing key above is not.
    let null_conditions = capsule(TARGET, None, &candidate_value(CAND_V1));
    let restored = restored_from(null_conditions.as_bytes());
    let debug = debug_of(&restored);
    assert!(
        debug.contains("conditions: None") && debug.contains(&format!(r#"Candidate("{CAND_V1}")"#)),
        "null conditions with a known candidate restores whole: {debug}"
    );
    // Wrong shapes at the root.
    let conditions_object = valid.replacen(r#""conditions":[],"#, r#""conditions":{},"#, 1);
    assert_refused_fresh(
        "conditions as an object",
        conditions_object.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    let candidate_null = valid.replacen(
        &format!(r#""candidate":{}"#, candidate_value(CAND_V1)),
        r#""candidate":null"#,
        1,
    );
    assert_refused_fresh(
        "a null candidate key",
        candidate_null.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A positional root array is not a named object.
    let positional = format!(r#"[1,"{TARGET}",[],{}]"#, candidate_unknown());
    assert_refused_fresh(
        "a positional root array",
        positional.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // An unknown root field is refused, never ignored.
    let poison = valid.replace(r#""candidate":"#, r#""poisoned":null,"candidate":"#);
    assert_refused_fresh(
        "an unknown root field",
        poison.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
}

#[test]
fn each_row_key_is_required_and_cross_invariants_are_coded() {
    let candidate = candidate_value(CAND_V1);
    let wrap = |rows: &str| {
        format!(
            r#"{{"version":1,"target":"{TARGET}","conditions":{rows},"candidate":{candidate}}}"#
        )
    };
    // Each of the three row keys missing individually, otherwise valid.
    assert_refused_fresh(
        "row without type",
        wrap(r#"[{"kind":"attention","lastTransition":"X"}]"#).as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    assert_refused_fresh(
        "row without kind",
        wrap(r#"[{"type":"Ready","lastTransition":null}]"#).as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    assert_refused_fresh(
        "row without lastTransition",
        wrap(r#"[{"type":"Ready","kind":"attention"}]"#).as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Healthy with a mark and attention with a null mark: cross-invariants.
    assert_refused_fresh(
        "a healthy row with a mark",
        capsule(
            TARGET,
            Some(&[row_json("Ready", "healthy", Some(MARK_A))]),
            &candidate,
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused_fresh(
        "an attention row with a null mark",
        capsule(
            TARGET,
            Some(&[row_json("Ready", "attention", None)]),
            &candidate,
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // A present EMPTY mark is invalid, never read as absence.
    assert_refused_fresh(
        "an attention row with an empty mark",
        capsule(TARGET, Some(&[attention_row("Ready", "")]), &candidate).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // An empty TYPE is invalid — the parent's own uncomparable rule.
    assert_refused_fresh(
        "an empty condition type",
        capsule(TARGET, Some(&[attention_row("", MARK_A)]), &candidate).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // An unknown closed tag is refused, never coerced.
    assert_refused_fresh(
        "an unknown kind tag",
        capsule(
            TARGET,
            Some(&[row_json("Ready", "paused", Some(MARK_A))]),
            &candidate,
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A positional row array is not a named object.
    let positional_row = wrap(&format!(r#"[["Ready","attention","{MARK_A}"]]"#));
    assert_refused_fresh(
        "a positional row array",
        positional_row.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A mistyped mark is an encoding error, never a coercion.
    let mistyped_mark = wrap(r#"[{"type":"Ready","kind":"attention","lastTransition":5}]"#);
    assert_refused_fresh(
        "a numeric lastTransition",
        mistyped_mark.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // One condition type twice — even under DIFFERENT marks — is no map.
    assert_refused_fresh(
        "the same type twice under the same mark",
        capsule(
            TARGET,
            Some(&[
                attention_row("Ready", MARK_A),
                attention_row("Ready", MARK_A),
            ]),
            &candidate,
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused_fresh(
        "the same type twice under different marks",
        capsule(
            TARGET,
            Some(&[healthy_row("Ready"), attention_row("Ready", MARK_A)]),
            &candidate,
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // An unknown row field is refused, never ignored.
    let poison_row = wrap(&format!(
        r#"[{{"reason":"{SEED}","type":"Ready","kind":"attention","lastTransition":"{MARK_A}"}}]"#
    ));
    assert_refused_fresh(
        "a poisoned row field",
        poison_row.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // WHITESPACE marks are legitimate nonempty raw source, never trimmed.
    let spaced = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_SPACES)]),
        &candidate,
    );
    let restored = restored_from(spaced.as_bytes());
    let debug = debug_of(&restored);
    assert!(
        debug.contains(&format!(r#"last_transition: "{MARK_SPACES}""#)),
        "a whitespace mark rides raw, never trimmed: {debug}"
    );
}

#[test]
fn the_candidate_object_is_strictly_two_keys_with_closed_tags() {
    let rows = [attention_row("Ready", MARK_A)];
    // Each of the two candidate keys missing individually.
    let no_kind = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{{"value":null}}}}"#
    );
    assert_refused_fresh(
        "candidate without kind",
        no_kind.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    let no_value = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{{"kind":"unknown"}}}}"#
    );
    assert_refused_fresh(
        "candidate without value",
        no_value.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Cross-invariants: a value where the tag says none, none where it says
    // candidate, and an EMPTY candidate value.
    assert_refused_fresh(
        "a value under the unknown tag",
        capsule(
            TARGET,
            Some(&rows),
            &candidate_json("unknown", Some(CAND_V1)),
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused_fresh(
        "a value under the none tag",
        capsule(TARGET, Some(&rows), &candidate_json("none", Some(CAND_V1))).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused_fresh(
        "a null value under the candidate tag",
        capsule(TARGET, Some(&rows), &candidate_json("candidate", None)).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused_fresh(
        "an empty candidate value",
        capsule(TARGET, Some(&rows), &candidate_value("")).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // An unknown closed tag is refused, never coerced.
    assert_refused_fresh(
        "an unknown candidate tag",
        capsule(
            TARGET,
            Some(&rows),
            &candidate_json("upgrade", Some(CAND_V1)),
        )
        .as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // A positional candidate array is not a named object.
    let positional = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":["candidate","{CAND_V1}"]}}"#
    );
    assert_refused_fresh(
        "a positional candidate array",
        positional.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // An unknown candidate field is refused, never ignored.
    let poison = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{{"kind":"candidate","value":"{CAND_V1}","reason":"{SEED}"}}}}"#
    );
    assert_refused_fresh(
        "a poisoned candidate field",
        poison.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // WHITESPACE candidate values are legitimate nonempty raw identity.
    let padded = capsule(TARGET, Some(&rows), &candidate_value(CAND_SPACES));
    let restored = restored_from(padded.as_bytes());
    let debug = debug_of(&restored);
    assert!(
        debug.contains(&format!(r#"Candidate("{CAND_SPACES}")"#)),
        "a padded candidate rides raw, never trimmed: {debug}"
    );
}

#[test]
fn raw_duplicate_keys_are_refused_never_value_normalized() {
    let valid = capsule(TARGET, Some(&[]), &candidate_value(CAND_V1));
    // Raw duplicated candidate objects: serde_json's Value would keep only
    // the last — the precondition proves the loss a typed decode refuses.
    let dup_candidate = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{},"candidate":{}}}"#,
        candidate_value(CAND_V1),
        candidate_unknown(),
    );
    let value: serde_json::Value = serde_json::from_str(&dup_candidate)
        .expect("the duplicate-key capsule is valid JSON for a Value parser");
    let root = value.as_object().expect("a root object");
    assert_eq!(
        root.get("candidate")
            .map(serde_json::Value::to_string)
            .as_deref(),
        Some(r#"{"kind":"unknown","value":null}"#),
        "a Value parser value-normalizes duplicates (last wins): the loss is real"
    );
    assert_refused_fresh(
        "duplicated root candidate keys",
        dup_candidate.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Raw duplicated version key.
    let dup_version = valid.replacen(r#""version":1,"#, r#""version":1,"version":1,"#, 1);
    let value: serde_json::Value =
        serde_json::from_str(&dup_version).expect("valid JSON for a Value parser");
    assert!(
        value.get("version").is_some(),
        "the duplicate version key parses positively for a Value: {value}"
    );
    assert_refused_fresh(
        "duplicated version keys",
        dup_version.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Raw duplicated row key inside a row.
    let row_valid = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    );
    let dup_mark = row_valid.replacen(
        &format!(r#""lastTransition":"{MARK_A}""#),
        &format!(r#""lastTransition":"{MARK_A}","lastTransition":"{MARK_B}""#),
        1,
    );
    let value: serde_json::Value =
        serde_json::from_str(&dup_mark).expect("valid JSON for a Value parser");
    assert!(
        value.pointer("/conditions/0/lastTransition").is_some(),
        "the duplicate row key parses positively for a Value: {value}"
    );
    assert_refused_fresh(
        "duplicated row keys",
        dup_mark.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Raw duplicated collection identity: the same type twice is refused
    // even when a Value parser would keep both rows in one array.
    let dup_rows = capsule(
        TARGET,
        Some(&[
            attention_row("Ready", MARK_A),
            attention_row("Ready", MARK_B),
        ]),
        &candidate_value(CAND_V1),
    );
    let value: serde_json::Value =
        serde_json::from_str(&dup_rows).expect("valid JSON for a Value parser");
    assert_eq!(
        value
            .get("conditions")
            .and_then(|c| c.as_array())
            .map(Vec::len),
        Some(2),
        "a Value parser keeps both rows (no identity fold): the ambiguity is real"
    );
    assert_refused_fresh(
        "duplicated collection identity",
        dup_rows.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
}

#[test]
fn poisoned_json_is_positive_refused_and_never_echoed() {
    let poison_key = "poisonedSeed764";
    // The unknown KEY ITSELF carries the seed and a token-shaped payload:
    // both spellings are plain JSON strings (no escapable byte), so the raw
    // bytes and the decoded key walk must both really see them.
    let seeded_key = format!("poisoned/{SEED}");
    let token_key = format!("poisoned.{TOKEN_SEED}");
    // Another UNKNOWN field carries an object payload. The independent
    // known-field wrong-type control below must not rely on this rejection.
    let poisoned = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    )
    .replacen(
        r#"{"version":1"#,
        &format!(
            r#"{{"version":1,"{seeded_key}":"{TOKEN_SEED}","{token_key}":"{SEED}","{poison_key}":"{SEED}","poisoned_types":{{"n":764,"words":["{SEED}"]}}"#
        ),
        1,
    );
    // Positive precondition: the poison is VALID JSON, really decodes, and
    // the seeded keys+values are present in the DECODED form — the unknown
    // keys themselves and every wrong-type payload included.
    let value: serde_json::Value =
        serde_json::from_str(&poisoned).expect("the poisoned capsule is valid JSON");
    assert_eq!(
        value.get(poison_key).and_then(|v| v.as_str()),
        Some(SEED),
        "the poison key is positively present in the decoded JSON"
    );
    assert_eq!(
        value.get(&seeded_key).and_then(|v| v.as_str()),
        Some(TOKEN_SEED),
        "the seeded key is positively present and carries the token payload"
    );
    assert_eq!(
        value.get(&token_key).and_then(|v| v.as_str()),
        Some(SEED),
        "the token-shaped key is positively present and carries the seed"
    );
    let types = value
        .get("poisoned_types")
        .and_then(|v| v.as_object())
        .expect("the wrong-type payload is a decoded object");
    assert_eq!(
        types.get("n").and_then(serde_json::Value::as_u64),
        Some(764),
        "the seeded number payload really decodes"
    );
    assert_eq!(
        types.get("words").and_then(|v| v.as_array()),
        Some(&vec![serde_json::Value::String(SEED.to_string())]),
        "the seeded array payload really decodes"
    );
    let mut strings = Vec::new();
    collect_json_strings(&value, &mut strings);
    assert!(
        strings.iter().any(|s| s == poison_key)
            && strings.iter().any(|s| s == &seeded_key)
            && strings.iter().any(|s| s == &token_key)
            && strings.iter().any(|s| s.contains(SEED)),
        "the decoded key/value walk really sees every poison spelling"
    );
    assert!(
        poisoned.contains(&seeded_key) && poisoned.contains(&token_key),
        "the raw capsule bytes carry the seeded keys verbatim (no escaped absence)"
    );
    // The typed decode refuses it, atomically, with no echo of the seed.
    let mut tracker = baselined_bad_tracker();
    assert_refused(
        "a poisoned valid-JSON capsule",
        &mut tracker,
        poisoned.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // And it never enters a fresh tracker either.
    assert_refused_fresh(
        "a poisoned capsule never enters a fresh tracker",
        poisoned.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );

    // A KNOWN field has the wrong type, with NO unknown-field early exit:
    // version is a seeded string rather than u8, in otherwise valid keys.
    let type_payload = format!("{SEED}\n{TOKEN_SEED}\n{KUBECONFIG_SEED}");
    let literal = serde_json::to_string(&type_payload).unwrap();
    let wrong_type = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    )
    .replacen(r#""version":1,"#, &format!(r#""version":{literal},"#), 1);
    let parsed: serde_json::Value = serde_json::from_str(&wrong_type).unwrap();
    assert_eq!(parsed.as_object().unwrap().len(), 4);
    assert_eq!(parsed["version"].as_str(), Some(type_payload.as_str()));
    assert_refused(
        "a known version field has a seeded wrong type",
        &mut tracker,
        wrong_type.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    assert_refused_fresh(
        "the seeded known-field type never enters a fresh tracker",
        wrong_type.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
}

#[test]
fn whole_ui_error_payload_stays_out_of_the_saved_file() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = baselined_bad_tracker();
    let before = debug_of(&tracker);
    // A NotRead input whose WHOLE UiError payload is seeded, preconditions
    // asserted at construction; the tracker retains BOTH keys, silently.
    let not_read = observe(
        &mut tracker,
        &with_platform_not_read(bare(Some(CAND_V1))),
        8,
    );
    expect_silent("a refused section diffs nothing", &not_read);
    assert_eq!(
        debug_of(&tracker),
        before,
        "NotRead retains the exact state"
    );
    // NotChecked likewise retains both keys.
    let not_checked = observe(
        &mut tracker,
        &with_platform_not_checked(bare(Some(CAND_V1))),
        9,
    );
    expect_silent("an unasked section diffs nothing", &not_checked);
    assert_eq!(
        debug_of(&tracker),
        before,
        "NotChecked retains the exact state"
    );
    // FILE saved AFTER the reads; the capsule carries none of the payload —
    // raw scan AND decoded key/value walk — and the immediate new state is
    // the known one, not a fresh shell.
    let bytes = write_actual_file(&path, &tracker, "post-privacy-reads");
    let text = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert_no_seeds("the saved capsule", &text);
    assert_no_seeds_decoded("the saved capsule", &text);
    assert_keyset("the privacy capsule", &text, Some(2));
    let reopened = reopened(&path);
    assert_same_full_state("privacy reopen", &reopened, &tracker);
    // A seeded NotRead stack over a FRESH tracker stays fresh, and its file
    // is the fresh capsule: an unknown section never invents knowledge.
    let mut fresh = PlatformTracker::new(TARGET);
    let fresh_not_read = observe(&mut fresh, &with_platform_not_read(bare(Some(CAND_V1))), 10);
    expect_silent(
        "a refused section on a fresh tracker diffs nothing",
        &fresh_not_read,
    );
    let fresh_bytes = canonical_bytes(&fresh);
    rewrite(&path, &fresh_bytes);
    assert_eq!(
        file_bytes(&path),
        fresh_bytes,
        "the fresh privacy file is the fresh capsule"
    );
    let fresh_text = String::from_utf8(fresh_bytes).expect("utf-8 capsule");
    assert_eq!(
        fresh_text,
        fresh_capsule(TARGET),
        "an unknown section never invents a state"
    );
    assert_no_seeds_decoded("the fresh privacy capsule", &fresh_text);
}

#[test]
fn emitting_fact_words_stay_out_of_the_file_and_kinds_are_typed() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A known healthy baseline first; then the bad stack EMITS facts whose
    // raw words (reason, message, status) ride the actual typed payload.
    let mut tracker = PlatformTracker::new(TARGET);
    let baseline = observe(&mut tracker, &with_platform(bare(None), healthy_view()), 0);
    expect_silent("the healthy baseline is silent", &baseline);
    let bad = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_V1)),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_A_RESPELLED),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        11,
    );
    expect_conditions("the bad turn emits typed condition facts", &bad, 2, 11);
    expect_updates(
        "None to first string emits the typed Update",
        &bad,
        1,
        CAND_V1,
        11,
    );
    for fact in conditions(&bad) {
        assert_eq!(fact.reason, SEED, "the fact carries the raw reason");
        assert_eq!(fact.message, SEED, "the fact carries the raw message");
        let status = match fact.condition_type.as_str() {
            "Ready" => "False",
            "NodeDiskPressure" => "True",
            other => panic!("an unexpected condition type: {other}"),
        };
        assert_eq!(fact.status, status, "the fact carries the raw status");
        assert!(!fact.not_current, "the fact carries the raw flag");
        assert_eq!(fact.found_at, 11, "the fact's instant is the caller's");
    }
    let kinds: Vec<_> = conditions(&bad).iter().map(|f| f.kind).collect();
    assert!(
        kinds.contains(&InboxKind::Platform) && kinds.contains(&InboxKind::Pressure),
        "both attention kinds are typed side by side: {kinds:?}"
    );
    // FILE saved AFTER the reads: no fact word rides the capsule — checked
    // in the DECODED JSON, keys and values alike.
    let bytes = write_actual_file(&path, &tracker, "post-fact-reads");
    let text = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert_no_seeds("the fact-privacy capsule", &text);
    assert_no_seeds_decoded("the fact-privacy capsule", &text);
    let value: serde_json::Value = serde_json::from_str(&text).expect("the capsule is valid JSON");
    let mut strings = Vec::new();
    collect_json_strings(&value, &mut strings);
    for banned in [
        "reason",
        "message",
        "status",
        "polarity",
        "notCurrent",
        "foundAt",
    ] {
        assert!(
            !strings.iter().any(|s| s == banned),
            "no {banned} key rides the capsule: {strings:?}"
        );
    }
    // The candidate identity rides BY DESIGN as the benign update value.
    assert!(
        text.contains(CAND_V1),
        "the candidate string is the benign identity the capsule is for: {text}"
    );
    // And `found_at` 0 rides a fact too, never a derived instant.
    let turn = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_V2)),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_A),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_B),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        0,
    );
    expect_conditions(
        "found_at 0 rides facts like any caller instant",
        &turn,
        2,
        0,
    );
    expect_updates(
        "the candidate change rides at instant 0",
        &turn,
        1,
        CAND_V2,
        0,
    );
}

#[test]
fn not_read_and_not_checked_retain_both_keys_through_the_file() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    let mut tracker = baselined_bad_tracker();
    let before = debug_of(&tracker);
    // Both unknown classes retain both keys, silently, state-exact.
    for (why, report) in [
        ("NotRead", with_platform_not_read(bare(Some(CAND_V1)))),
        ("NotChecked", with_platform_not_checked(bare(Some(CAND_V1)))),
    ] {
        let batch = observe(&mut tracker, &report, 12);
        expect_silent(why, &batch);
        assert_eq!(debug_of(&tracker), before, "{why} retains the exact state");
    }
    // FILE the retained state, reopen, verify BEFORE any known call.
    write_actual_file(&path, &tracker, "retained state");
    assert_owner_only(&path, "retained state file");
    let reopened_retained = reopened(&path);
    assert_same_full_state("retained reopen", &reopened_retained, &tracker);
    let mut tracker = reopened_retained;
    // After the restart: a healthy turn and a REMOVAL are state-only — no
    // recovery facts, no replay — and a repeat replays nothing.
    let repeat = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        13,
    );
    expect_silent("the repeat replays nothing after the file", &repeat);
    let healthy_turn = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), healthy_view()),
        14,
    );
    expect_silent("a healthy turn recovers nothing", &healthy_turn);
    let removal = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), view(vec![])),
        15,
    );
    expect_silent("a removal recovers nothing", &removal);
    // FILE the removal, reopen: the empty map survives as the known state.
    let removed_bytes = canonical_bytes(&tracker);
    rewrite(&path, &removed_bytes);
    let reopened_removed = reopened(&path);
    assert_same_full_state("removed reopen", &reopened_removed, &tracker);
    let removed_debug = debug_of(&reopened_removed);
    assert!(
        removed_debug.contains("conditions: Some({})")
            && removed_debug.contains(&format!(r#"Candidate("{CAND_V1}")"#)),
        "the empty map and the held candidate survive the removal: {removed_debug}"
    );
    // And the next genuine occurrence still diffs across it.
    let again = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        16,
    );
    expect_conditions("occurrences still diff after removals", &again, 2, 16);
    assert!(
        updates(&again).is_empty(),
        "the candidate repeat replays nothing: {:?}",
        again.facts
    );
}

#[test]
fn read_none_clears_known_state_state_only_across_the_file() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A known bad baseline; then the known ABSENT stack clears BOTH keys
    // state-only: no facts, no recovery, exactly the known-empty shape.
    let mut tracker = baselined_bad_tracker();
    let absent = observe(&mut tracker, &with_platform_absent(bare(None)), 17);
    expect_silent("the known absent stack clears silently", &absent);
    let cleared_debug = debug_of(&tracker);
    assert!(
        cleared_debug.contains("conditions: Some({})") && cleared_debug.contains("candidate: None"),
        "Read(None) clears to the exact known shape: {cleared_debug}"
    );
    // FILE, reopen, verify before any known call.
    write_actual_file(&path, &tracker, "cleared state");
    let reopened = reopened(&path);
    assert_same_full_state("cleared reopen", &reopened, &tracker);
    let mut tracker = reopened;
    // A repeat absent stack still clears state-only; then the candidate
    // None → string is one Update, conditions stay state-only.
    let repeat = observe(&mut tracker, &with_platform_absent(bare(None)), 18);
    expect_silent("a repeat absent stack replays nothing", &repeat);
    let first_string = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), healthy_view()),
        19,
    );
    assert!(
        conditions(&first_string).is_empty(),
        "the healthy map stays state-only: {:?}",
        first_string.facts
    );
    expect_updates(
        "none to string across the file emits one Update",
        &first_string,
        1,
        CAND_V1,
        19,
    );
    // A healthy repeat under the same candidate changes nothing.
    let marks = observe(
        &mut tracker,
        &with_platform(bare(Some(CAND_V1)), healthy_view()),
        20,
    );
    expect_silent("the healthy repeat stays state-only", &marks);
}

#[test]
fn marks_and_candidates_are_opaque_raw_never_normalized() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // A tracker whose marks and candidate are pure raw spellings.
    let mut tracker = PlatformTracker::new(TARGET);
    let baseline = observe(
        &mut tracker,
        &with_platform(
            bare(Some(CAND_SPACES)),
            view(vec![
                condition(
                    "Ready",
                    "False",
                    Some(ConditionPolarity::Positive),
                    Some(MARK_SPACES),
                    SEED,
                    SEED,
                ),
                condition(
                    "NodeDiskPressure",
                    "True",
                    Some(ConditionPolarity::Negative),
                    Some(MARK_A_RESPELLED),
                    SEED,
                    SEED,
                ),
            ]),
        ),
        0,
    );
    expect_silent("the raw baseline is silent", &baseline);
    let bytes = write_actual_file(&path, &tracker, "raw state");
    let text = String::from_utf8(bytes.clone()).expect("utf-8 capsule");
    assert!(
        text.contains(&format!(r#""lastTransition":"{MARK_SPACES}""#))
            && text.contains(&format!(r#""lastTransition":"{MARK_A_RESPELLED}""#))
            && text.contains(&format!(r#""candidate":{}"#, candidate_value(CAND_SPACES))),
        "every raw spelling rides verbatim: {text}"
    );
    // The file round-trips the raw spellings, never trimming or parsing.
    let reopened = reopened(&path);
    assert_same_full_state("raw reopen", &reopened, &tracker);
    let debug = debug_of(&reopened);
    assert!(
        debug.contains(&format!(r#"last_transition: "{MARK_SPACES}""#))
            && debug.contains(&format!(r#"last_transition: "{MARK_A_RESPELLED}""#))
            && debug.contains(&format!(r#"Candidate("{CAND_SPACES}")"#)),
        "the reopened Debug carries every raw spelling: {debug}"
    );
    // A trimmed or respelled variant is a DIFFERENT state: refused on a
    // non-fresh holder.
    let trimmed = capsule(
        TARGET,
        Some(&[
            attention_row("NodeDiskPressure", MARK_A_RESPELLED),
            attention_row("Ready", MARK_A),
        ]),
        &candidate_value(CAND_V1),
    );
    let mut holder = tracker;
    assert_refused(
        "a trimmed/respelled variant is a different state",
        &mut holder,
        trimmed.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
}

#[test]
fn canonical_bytes_are_stable_and_row_order_comes_from_the_map() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // The two-row known state; the map's own key order is canonical.
    let tracker = baselined_bad_tracker();
    let bytes = write_actual_file(&path, &tracker, "canonical state");
    let expected = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[{},{}],"candidate":{}}}"#,
        attention_row("NodeDiskPressure", MARK_B),
        attention_row("Ready", MARK_A),
        candidate_value(CAND_V1),
    );
    assert_eq!(
        String::from_utf8(bytes).expect("utf-8 capsule"),
        expected,
        "the canonical spelling is exact and map-ordered"
    );
    assert_eq!(
        canonical_bytes(&tracker),
        canonical_bytes(&tracker),
        "exports are stable"
    );
    // A reordered, respaced capsule restores identically into the holder.
    let mut holder = baselined_bad_tracker();
    let reordered = format!(
        r#"{{ "candidate" : {} , "conditions" : [ {} , {} ] , "target" : "{TARGET}" , "version" : 1 }}"#,
        candidate_value(CAND_V1),
        attention_row("Ready", MARK_A),
        attention_row("NodeDiskPressure", MARK_B),
    );
    holder
        .restore_checkpoint(reordered.as_bytes())
        .expect("a reordered capsule is the same decoded FULL state");
    assert_same_full_state("key-reorder idempotence", &holder, &tracker);
    assert_eq!(
        canonical_text(&holder),
        canonical_text(&tracker),
        "and re-exports canonically"
    );
}

#[test]
fn parent_condition_kind_maps_are_not_string_tags() {
    for (kind, mark) in [("healthy", None), ("attention", Some(MARK_A))] {
        let valid = capsule(
            TARGET,
            Some(&[row_json("Ready", kind, mark)]),
            &candidate_unknown(),
        );
        let as_map = valid.replacen(
            &format!(r#""kind":"{kind}""#),
            &format!(r#""kind":{{"{kind}":null}}"#),
            1,
        );
        let parsed: serde_json::Value = serde_json::from_str(&as_map).unwrap();
        assert!(parsed["conditions"][0]["kind"].is_object());
        assert_refused_fresh(
            "a condition kind is a string, never an externally tagged enum map",
            as_map.as_bytes(),
            PlatformCheckpointError::InvalidEncoding,
        );
        // Every NON-string shape refuses too — number, bool, null, array —
        // the string is demanded FIRST, the enum only from that string.
        for shape in ["5", "true", "null", "[]"] {
            let as_shape = valid.replacen(
                &format!(r#""kind":"{kind}""#),
                &format!(r#""kind":{shape}"#),
                1,
            );
            let parsed: serde_json::Value = serde_json::from_str(&as_shape).unwrap();
            assert!(
                !parsed["conditions"][0]["kind"].is_string(),
                "the shape is genuinely non-string: {parsed}"
            );
            assert_refused_fresh(
                "a non-string condition kind shape",
                as_shape.as_bytes(),
                PlatformCheckpointError::InvalidEncoding,
            );
        }
    }
    // A valid closed string still decodes — and JSON escape spellings in the
    // other raw strings of the same row decode properly on the way in.
    let escape_type = "Re\"ady\\X";
    let escaped = capsule(
        TARGET,
        Some(&[attention_row(escape_type, MARK_A)]),
        &candidate_unknown(),
    );
    let restored = restored_from(escaped.as_bytes());
    let debug = debug_of(&restored);
    assert!(
        debug.contains(r#""Re\"ady\\X": Attention"#)
            && debug.contains(&format!(r#"last_transition: "{MARK_A}""#)),
        "the escaped raw type decodes to its actual characters: {debug}"
    );
}

#[test]
fn parent_candidate_kind_maps_are_not_string_tags() {
    for (kind, value) in [
        ("unknown", None),
        ("none", None),
        ("candidate", Some(CAND_V1)),
    ] {
        let valid = capsule(TARGET, None, &candidate_json(kind, value));
        let as_map = valid.replacen(
            &format!(r#""kind":"{kind}""#),
            &format!(r#""kind":{{"{kind}":null}}"#),
            1,
        );
        let parsed: serde_json::Value = serde_json::from_str(&as_map).unwrap();
        assert!(parsed["candidate"]["kind"].is_object());
        assert_refused_fresh(
            "a candidate kind is a string, never an externally tagged enum map",
            as_map.as_bytes(),
            PlatformCheckpointError::InvalidEncoding,
        );
        // Every NON-string shape refuses too — number, bool, null, array.
        for shape in ["5", "true", "null", "[]"] {
            let as_shape = valid.replacen(
                &format!(r#""kind":"{kind}""#),
                &format!(r#""kind":{shape}"#),
                1,
            );
            let parsed: serde_json::Value = serde_json::from_str(&as_shape).unwrap();
            assert!(
                !parsed["candidate"]["kind"].is_string(),
                "the shape is genuinely non-string: {parsed}"
            );
            assert_refused_fresh(
                "a non-string candidate kind shape",
                as_shape.as_bytes(),
                PlatformCheckpointError::InvalidEncoding,
            );
        }
    }
}

#[test]
fn fresh_and_known_absent_files_answer_differently_later() {
    let dir = owned_dir();
    let fresh_path = capsule_path(&dir).with_extension("fresh.json");
    let absent_path = capsule_path(&dir).with_extension("absent.json");

    // The ACTUAL FRESH capsule: `conditions: null` AND an unknown candidate,
    // exported from a real never-read tracker, then FILE.
    let fresh_tracker = PlatformTracker::new(TARGET);
    let fresh_bytes = write_actual_file(&fresh_path, &fresh_tracker, "actual fresh baseline");
    let fresh_text = String::from_utf8(fresh_bytes.clone()).expect("utf-8 capsule");
    assert_eq!(
        fresh_text,
        fresh_capsule(TARGET),
        "the fresh file is the exact fresh spelling"
    );
    assert_keyset("the fresh file", &fresh_text, None);

    // The KNOWN-ABSENT capsule: `Read(None)` → empty map + `none`, then FILE.
    let absent_tracker = known_absent_tracker();
    let absent_bytes = write_actual_file(&absent_path, &absent_tracker, "known absent baseline");
    let absent_text = String::from_utf8(absent_bytes.clone()).expect("utf-8 capsule");
    assert_keyset("the absent file", &absent_text, Some(0));
    assert_ne!(
        fresh_bytes, absent_bytes,
        "fresh null/unknown and absent empty/none are different capsules"
    );

    // Reopen BOTH; the FULL state and its canonical keys are inspected
    // BEFORE any observation can mask a loss.
    let reopened_fresh = reopened(&fresh_path);
    assert_same_full_state("fresh reopen", &reopened_fresh, &fresh_tracker);
    let fresh_debug = debug_of(&reopened_fresh);
    assert!(
        fresh_debug.contains("conditions: None") && fresh_debug.contains("candidate: Unknown"),
        "the reopened fresh tracker's canonical keys: {fresh_debug}"
    );
    let reopened_absent = reopened(&absent_path);
    assert_same_full_state("absent reopen", &reopened_absent, &absent_tracker);
    let absent_debug = debug_of(&reopened_absent);
    assert!(
        absent_debug.contains("conditions: Some({})") && absent_debug.contains("candidate: None"),
        "the reopened absent tracker's canonical keys: {absent_debug}"
    );

    // The SAME first bad map + candidate V1: the FRESH reopened tracker
    // stays SILENT — the first occurrence is a baseline, never a burst —
    // at both `found_at` extremes.
    let mut fresh = reopened_fresh;
    let silent = observe(
        &mut fresh,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        0,
    );
    expect_silent(
        "the fresh tracker baselines the same input silently",
        &silent,
    );
    let mut fresh_max = reopened(&fresh_path);
    let silent_max = observe(
        &mut fresh_max,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        u64::MAX,
    );
    expect_silent(
        "found_at MAX never turns a fresh baseline into facts",
        &silent_max,
    );

    // ...while the ABSENT reopened tracker answers the SAME input with the
    // EXACT typed triple — Platform + Pressure + Update — at `found_at` 0
    // and MAX alike.
    let mut absent = reopened_absent;
    let triple = observe(
        &mut absent,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        0,
    );
    expect_conditions("the absent tracker's marks are typed facts", &triple, 2, 0);
    expect_updates(
        "the absent tracker's first candidate is one Update",
        &triple,
        1,
        CAND_V1,
        0,
    );
    let kinds: Vec<_> = conditions(&triple).iter().map(|f| f.kind).collect();
    assert!(
        kinds.contains(&InboxKind::Platform) && kinds.contains(&InboxKind::Pressure),
        "the exact typed triple names both attention kinds: {kinds:?}"
    );
    let mut absent_max = reopened(&absent_path);
    let triple_max = observe(
        &mut absent_max,
        &with_platform(bare(Some(CAND_V1)), bad_view()),
        u64::MAX,
    );
    expect_conditions("the same triple at found_at MAX", &triple_max, 2, u64::MAX);
    expect_updates(
        "the same Update at found_at MAX",
        &triple_max,
        1,
        CAND_V1,
        u64::MAX,
    );
}

#[test]
fn mixed_holders_refuse_fresh_reset_and_foreign_hotload_accepting_only_their_own() {
    let dir = owned_dir();
    let none_known_path = capsule_path(&dir).with_extension("none-known.json");
    let some_unknown_path = capsule_path(&dir).with_extension("some-unknown.json");

    // Holder A, from an ACTUAL observation: the first INVALID map keeps
    // `conditions: null` while the candidate becomes known (V1).
    let mut none_known = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut none_known,
        &with_platform(bare(Some(CAND_V1)), duplicate_type_view()),
        0,
    );
    expect_silent(
        "the invalid map and the candidate baseline together",
        &batch,
    );
    // Holder B, from an ACTUAL observation: a VALID map commits under an
    // unknown candidate.
    let mut some_unknown = PlatformTracker::new(TARGET);
    let batch = observe(
        &mut some_unknown,
        &with_platform(bare(Some("")), healthy_view()),
        0,
    );
    expect_silent("the valid map baselines under an unknown candidate", &batch);

    // FILE both holders, reopen, and inspect the FULL state and its
    // canonical keys BEFORE any restore call.
    let none_bytes = write_actual_file(&none_known_path, &none_known, "holder A");
    let some_bytes = write_actual_file(&some_unknown_path, &some_unknown, "holder B");
    let mut holder_a = reopened(&none_known_path);
    assert_same_full_state("holder A reopen", &holder_a, &none_known);
    let a_debug = debug_of(&holder_a);
    assert!(
        a_debug.contains("conditions: None")
            && a_debug.contains(&format!(r#"Candidate("{CAND_V1}")"#)),
        "holder A's canonical keys: {a_debug}"
    );
    let mut holder_b = reopened(&some_unknown_path);
    assert_same_full_state("holder B reopen", &holder_b, &some_unknown);
    let b_debug = debug_of(&holder_b);
    assert!(
        b_debug.contains(r#"conditions: Some({"Ready": Healthy})"#)
            && b_debug.contains("candidate: Unknown"),
        "holder B's canonical keys: {b_debug}"
    );

    // A DIFFERENT VALID other-channel capsule for each holder: every key
    // decodes, the state validates — and it is still refused. Freshness is
    // the TOGETHER (AND) state, so one known key never hot-loads the other.
    let foreign_for_a = capsule(TARGET, None, &candidate_none());
    let foreign_for_b = capsule(
        TARGET,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_unknown(),
    );

    // EACH holder refuses the fresh reset AND the different valid hotload,
    // with the FULL Debug and the canonical bytes unchanged after each.
    assert_refused(
        "holder A refuses the fresh reset",
        &mut holder_a,
        fresh_capsule(TARGET).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused(
        "holder A refuses a different valid capsule",
        &mut holder_a,
        foreign_for_a.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    let fill_unknown_conditions = capsule(
        TARGET,
        Some(&[healthy_row("Ready")]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "holder A refuses conditions hotload with its known candidate unchanged",
        &mut holder_a,
        fill_unknown_conditions.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_eq!(
        debug_of(&holder_a),
        a_debug,
        "holder A's full state survived both refusals"
    );
    assert_eq!(
        canonical_bytes(&holder_a),
        none_bytes,
        "holder A's export bytes survived both refusals"
    );
    assert_refused(
        "holder B refuses the fresh reset",
        &mut holder_b,
        fresh_capsule(TARGET).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_refused(
        "holder B refuses a different valid capsule",
        &mut holder_b,
        foreign_for_b.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    let fill_unknown_candidate = capsule(
        TARGET,
        Some(&[healthy_row("Ready")]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "holder B refuses candidate hotload with its known conditions unchanged",
        &mut holder_b,
        fill_unknown_candidate.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    assert_eq!(
        debug_of(&holder_b),
        b_debug,
        "holder B's full state survived both refusals"
    );
    assert_eq!(
        canonical_bytes(&holder_b),
        some_bytes,
        "holder B's export bytes survived both refusals"
    );

    // Each holder's OWN identical state — its own bytes and a reordered or
    // respelled spelling of the same decoded FULL state — is accepted
    // idempotently.
    holder_a
        .restore_checkpoint(&none_bytes)
        .expect("holder A accepts its own bytes");
    assert_eq!(debug_of(&holder_a), a_debug, "own bytes changed nothing");
    let own_a_respaced = format!(
        r#"{{ "candidate" : {} , "conditions" : null , "target" : "{TARGET}" , "version" : 1 }}"#,
        candidate_value(CAND_V1)
    );
    holder_a
        .restore_checkpoint(own_a_respaced.as_bytes())
        .expect("holder A accepts its own respelled FULL state");
    assert_eq!(
        debug_of(&holder_a),
        a_debug,
        "the respelled own state changed nothing"
    );
    holder_b
        .restore_checkpoint(&some_bytes)
        .expect("holder B accepts its own bytes");
    assert_eq!(debug_of(&holder_b), b_debug, "own bytes changed nothing");
    let own_b_reordered = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[{}],"candidate":{}}}"#,
        healthy_row("Ready"),
        candidate_unknown()
    );
    holder_b
        .restore_checkpoint(own_b_reordered.as_bytes())
        .expect("holder B accepts its own reordered FULL state");
    assert_eq!(
        debug_of(&holder_b),
        b_debug,
        "the reordered own state changed nothing"
    );
}

#[test]
fn reopened_nonfresh_holder_refuses_every_error_family() {
    let dir = owned_dir();
    let path = capsule_path(&dir);
    // The non-fresh holder comes from a REAL FILE: known bad baseline,
    // saved, reopened, FULL state and keys checked before any refusal.
    let known = baselined_bad_tracker();
    let bytes = write_actual_file(&path, &known, "error-family holder");
    let mut holder = reopened(&path);
    assert_same_full_state("error-family reopen", &holder, &known);
    let holder_debug = debug_of(&holder);
    assert!(
        holder_debug.contains(&format!(r#"last_transition: "{MARK_A}""#))
            && holder_debug.contains(&format!(r#"Candidate("{CAND_V1}")"#)),
        "the reopened holder's canonical keys: {holder_debug}"
    );

    // Family: invalid UTF-8 — not JSON at all, never decoded.
    let invalid_utf8: Vec<u8> = vec![b'{', 0xFF, 0xFE, b'}'];
    assert_refused(
        "invalid utf-8 bytes",
        &mut holder,
        &invalid_utf8,
        PlatformCheckpointError::InvalidEncoding,
    );
    // Family: a JSON `null` root is not a named object.
    assert_refused(
        "a null root",
        &mut holder,
        b"null",
        PlatformCheckpointError::InvalidEncoding,
    );
    // Family: RAW duplicate INNER candidate kind+value — a Value parser
    // keeps only the LAST spelling (the loss is real, preconditioned), the
    // typed decode refuses the ambiguity instead.
    let dup_inner = format!(
        r#"{{"version":1,"target":"{TARGET}","conditions":[],"candidate":{{"kind":"candidate","value":"{CAND_V1}","kind":"unknown","value":null}}}}"#
    );
    let value: serde_json::Value =
        serde_json::from_str(&dup_inner).expect("valid JSON for a Value parser");
    assert_eq!(
        value.pointer("/candidate/kind").and_then(|v| v.as_str()),
        Some("unknown"),
        "a Value parser keeps the last duplicate (the loss is real): {value}"
    );
    assert_refused(
        "raw duplicated candidate kind and value",
        &mut holder,
        dup_inner.as_bytes(),
        PlatformCheckpointError::InvalidEncoding,
    );
    // Family: a decodable but unsupported version.
    let v2 = capsule(TARGET, Some(&[]), &candidate_value(CAND_V1)).replacen(
        r#""version":1,"#,
        r#""version":2,"#,
        1,
    );
    assert_refused(
        "version 2 on the reopened holder",
        &mut holder,
        v2.as_bytes(),
        PlatformCheckpointError::UnsupportedVersion,
    );
    // Family: a fully VALID foreign target — refused behind the whole
    // validation.
    let foreign = capsule(
        OTHER,
        Some(&[attention_row("Ready", MARK_A)]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a valid foreign target",
        &mut holder,
        foreign.as_bytes(),
        PlatformCheckpointError::TargetMismatch,
    );
    // Family: an invalid state — both a fresh reset and a marked healthy
    // row — atomically.
    assert_refused(
        "the fresh reset",
        &mut holder,
        fresh_capsule(TARGET).as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    let bad_state = capsule(
        TARGET,
        Some(&[row_json("Ready", "healthy", Some(MARK_A))]),
        &candidate_value(CAND_V1),
    );
    assert_refused(
        "a marked healthy row",
        &mut holder,
        bad_state.as_bytes(),
        PlatformCheckpointError::InvalidState,
    );
    // Every family left the holder exactly as the file held it.
    assert_eq!(
        debug_of(&holder),
        holder_debug,
        "the reopened holder survived every refusal whole"
    );
    assert_eq!(
        canonical_bytes(&holder),
        bytes,
        "its export bytes survived every refusal whole"
    );
}

#[test]
fn actual_private_kind_fields_accept_decoded_string_escapes() {
    let canonical = capsule(TARGET, Some(&[healthy_row("Ready")]), &candidate_unknown());
    let escaped = canonical
        .replace(r#""kind":"healthy""#, r#""kind":"healt\u0068y""#)
        .replace(r#""kind":"unknown""#, r#""kind":"un\u006bnown""#);
    assert_ne!(escaped, canonical);
    let parsed: serde_json::Value = serde_json::from_str(&escaped).unwrap();
    assert_eq!(parsed["conditions"][0]["kind"].as_str(), Some("healthy"));
    assert_eq!(parsed["candidate"]["kind"].as_str(), Some("unknown"));
    let mut holder = restored_from(escaped.as_bytes());
    assert_eq!(canonical_text(&holder), canonical);
    let before = debug_of(&holder);
    holder.restore_checkpoint(escaped.as_bytes()).unwrap();
    assert_eq!(debug_of(&holder), before);
    assert_eq!(canonical_text(&holder), canonical);
}
