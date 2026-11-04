// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-803 (ADR 0071): the combined atomic persistence's own integration
//! tests, over the ACTUAL producers and the ACTUAL owned filesystem only.
//! The accepted [`notifier_record.rs`](self::record_harness) harness is
//! mounted whole as a PUBLIC child module and the production leaves are
//! mounted through it exactly the way the accepted WI-802 native root
//! mounts them: `inbox.rs`'s children reach the notifier siblings
//! (`record`, `gaps`, `identity`, `items`, `engine`) through `super::super`,
//! which lands on this file's root re-exports. Every test this file adds is
//! named `atomic_*`, so the harness's own tests ride along distinguishable.
//!
//! The combined commit under test: a validated batch of real engine events
//! — possibly EMPTY — and one target's real `TargetEngine::checkpoint`
//! bytes with the two caller-owned stamps, persisted as ONE durable
//! replacement in the store's version 2 frame, gated by the per-target
//! commit epoch. Proven here against the owned file's actual bytes: the
//! single-frame round trip, a restart whose restored engine continues the
//! reach counter (never resets it), the events-empty checkpoint, mark/
//! retention/plain-append preservation, the strict legacy version 1 read
//! and its upgrade only on a successful mutation, hostile checkpoint and
//! frame shapes refusing whole with the bytes unchanged, the null-vs-zero
//! stamp strictness, the commit's target binding, the two pre-rename
//! failures advancing nothing (the confidentiality precheck, and the
//! ACTUAL temp-create `EACCES` on a write-restricted owned directory),
//! the possibly-published post-rename error whose actual frame reloads
//! coherent in both halves, the published frame disciplining a combined
//! retry (the original expectation refuses stale byte-identically; the
//! rebased same-event retry is the no-op duplicate that never re-unreads),
//! and the stale writer that cannot clobber a newer checkpoint.
//!
//! Every stored event comes out of the real engine seams — the scripted
//! reader, the actual reach tracker's offline/back-online counter and the
//! all-thirteen pipeline — never a hand-built business fact, and every
//! occurrence count is read from the REAL tracker's draft, never from a
//! captured echo. Hostile file shapes are installed as declared literal
//! fixtures built around REAL checkpoint bytes at strict 0600, and bytes
//! are compared around every refused call. The injected sync failure and
//! the ownership pretend reuse the existing `cli-core` test-support
//! seams; no new mutation tooling. No wall clock, live cluster,
//! credential, host account or system path is read, no Cyrillic appears
//! anywhere, and no notifier thread, command or runtime activation is
//! claimed.

#[path = "notifier_record.rs"]
pub mod record_harness;

// The mounted leaves' `super::super` sibling routes land HERE, so this
// root re-exports exactly the modules the accepted native root names.
pub use record_harness::identity;
pub use record_harness::items_pipeline::{gaps, items};
pub use record_harness::record;
// WI-803's observation leaf reaches the engine through the production
// `super::super::engine` route; this alias is that sibling's exact name.
pub use record_harness::items_pipeline::engine;

#[path = "../../src-tauri/src/notifier/inbox.rs"]
pub mod inbox;

use std::convert::Infallible;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{InboxId, InboxKind};
use serde_json::{json, Value};

use inbox::{AppendInput, AppendOutcome, InboxError, InboxStore, ObservationCommit, StoreKey};
use items_pipeline::engine::{EventDraft, ObservationMode, TargetEngine};
use items_pipeline::inputs::project_reading;
use record::CapturedEvent;
use record_harness::items_pipeline;

/// The accepted pipeline's own declared target.
const TARGET: &str = "fixture-prod";
/// A second real target, for foreign-target bindings.
const ELSEWHERE: &str = "wi803-elsewhere";
/// The standard effective own cadence: 60 s.
const CADENCE: u64 = 60_000;
/// The declared base instant every store stamp is anchored at.
const NOW: u64 = 1_793_707_200_000;
/// The retention window: thirty days in milliseconds.
const THIRTY_DAYS: u64 = 30 * 24 * 60 * 60 * 1000;
/// The first store's validated key bytes (ASCII lower hex).
const KEY_A: [u8; 16] = *b"0123456789abcdef";

// ── Producer helpers: every fact through the real seams ────────────────

/// The scripted clock: answers one declared instant.
struct ScriptedClock(u64);

impl items_pipeline::reader::Clock for ScriptedClock {
    fn now_millis(&mut self) -> u64 {
        self.0
    }
}

/// The scripted reader: hands back exactly its declared report.
struct ScriptedReader {
    report: Box<apprafter_core::status::StatusReport>,
}

impl items_pipeline::reader::ClusterReader for ScriptedReader {
    type Error = Infallible;

    fn read(
        &mut self,
        _target: &str,
        _at: u64,
    ) -> Result<apprafter_core::status::StatusReport, Infallible> {
        Ok((*self.report).clone())
    }
}

/// A clean declared refusal payload for the bad reads.
fn plain_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed (forbidden): the app list".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    }
}

/// The healthy fixture read for `target`, its reach overridden.
fn read_with(target: &str, reach: ClusterReach) -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = target.to_string();
    report.reach = reach;
    report
}

/// One full engine step over a declared reach at the declared instant,
/// through the real sampled reader seam and the actual engine.
fn step(engine: &mut TargetEngine, target: &str, reach: ClusterReach, at: u64) -> Vec<EventDraft> {
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(read_with(target, reach)),
    };
    let sampled = items_pipeline::reader::read_sampled(&mut scripted, &mut clock, target)
        .expect("the scripted reader answers for its target");
    engine
        .observe(
            &project_reading(&sampled.report, sampled.checked_at),
            at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
        .drafts
}

/// One confirmed offline through the real tracker — two distinct bad
/// reads, the second confirming — as the captured record plus the REAL
/// draft's own occurrence counter.
fn offline_of(engine: &mut TargetEngine, target: &str, at: u64) -> (CapturedEvent, u64) {
    step(
        engine,
        target,
        ClusterReach::Unreachable {
            error: plain_error(),
        },
        at,
    );
    let drafts = step(
        engine,
        target,
        ClusterReach::Unauthorized {
            error: plain_error(),
        },
        at + CADENCE,
    );
    let fact = drafts
        .iter()
        .find_map(|d| match d {
            EventDraft::Offline(fact) => Some(fact.clone()),
            _ => None,
        })
        .expect("the second distinct bad read confirms the offline");
    let occurrences = fact.occurrences;
    (
        CapturedEvent::capture(&EventDraft::Offline(fact)),
        occurrences,
    )
}

/// One confirmed return through the real tracker, as the captured record
/// plus the REAL draft's own occurrence counter.
fn back_online_of(engine: &mut TargetEngine, target: &str, at: u64) -> (CapturedEvent, u64) {
    let drafts = step(engine, target, ClusterReach::Reached, at);
    let fact = drafts
        .iter()
        .find_map(|d| match d {
            EventDraft::BackOnline(fact) => Some(fact.clone()),
            _ => None,
        })
        .expect("the reached read confirms the return");
    let occurrences = fact.occurrences;
    (
        CapturedEvent::capture(&EventDraft::BackOnline(fact)),
        occurrences,
    )
}

/// The pipeline's real approval record, as captured.
fn approval_event() -> CapturedEvent {
    CapturedEvent::capture(
        items_pipeline::pipeline()
            .iter()
            .find(|d| d.kind() == InboxKind::Approval)
            .expect("the approval draft"),
    )
}

/// The engine's own checkpoint bytes, from a real engine.
fn checkpoint_of(engine: &TargetEngine) -> Vec<u8> {
    engine.checkpoint().expect("a valid engine export")
}

/// The commit candidate for real checkpoint bytes. The stamps are
/// required-but-nullable: `None` is the genuine never-checked answer.
fn commit_of<'a>(
    checkpoint: &'a [u8],
    checked_at: Option<u64>,
    expected: Option<u64>,
) -> ObservationCommit<'a> {
    ObservationCommit {
        target: TARGET,
        effective_cadence_ms: CADENCE,
        checkpoint,
        checked_at,
        last_contact: checked_at,
        expected_epoch: expected,
    }
}

/// One real append input.
fn input_of(event: &CapturedEvent) -> AppendInput<'_> {
    AppendInput {
        event,
        after_gap: None,
        registration: None,
    }
}

// ── Store fixtures ──────────────────────────────────────────────────────

/// A validated store key from the declared bytes.
fn key_of(bytes: &[u8; 16]) -> StoreKey {
    StoreKey::from_bytes(bytes).expect("a declared ASCII lower-hex key")
}

/// An owned fixture root, made through the existing owner-only helper:
/// owner-only from its creation on every platform.
fn owned_root() -> cli_core::owner_only::TempDir {
    cli_core::owner_only::temp_dir("apprafter-wi803-").expect("an owned fixture root")
}

/// The store file's exact path for the key (the documented layout).
fn file_of(root: &Path, hex: &str) -> PathBuf {
    root.join("notifier").join(format!("inbox-{hex}.json"))
}

/// The store file's bytes, read test-side.
fn file_bytes(root: &Path, hex: &str) -> Vec<u8> {
    std::fs::read(file_of(root, hex)).expect("the owned store file exists")
}

/// Installs a declared fixture file at strict owner-only protection (the
/// tests' own owned store path) through the accepted durable helper,
/// returning the exact bytes installed.
fn install_fixture(root: &Path, hex: &str, fixture: &str) -> Vec<u8> {
    let path = file_of(root, hex);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the owned notifier folder");
    }
    cli_core::fsutil::atomic_replace(&path, fixture.as_bytes(), ".inbox", None)
        .expect("the declared fixture is written");
    fixture.as_bytes().to_vec()
}

/// A real plain entry's private text, as the file carries it (the record's
/// own checkpoint text, escaped, under the accepted entry keys).
fn entry_text(sequence: u64, event: &CapturedEvent) -> String {
    let event_text = String::from_utf8(event.checkpoint().expect("a real record encodes"))
        .expect("the record text is UTF-8");
    let escaped = serde_json::to_string(&event_text).expect("the record text escapes");
    format!(
        r#"{{"sequence":{sequence},"at":{NOW},"read":false,"event":{escaped},"afterGap":null,"registration":null}}"#
    )
}

/// A declared version 2 frame around the given entries and observations.
fn v2_fixture(store_hex: &str, next: u64, entries: Value, observations: Value) -> String {
    json!({
        "version": 2,
        "storeKey": store_hex,
        "nextSequence": next,
        "entries": entries,
        "observations": observations,
    })
    .to_string()
}

/// A declared observation frame around real checkpoint bytes. The stamps
/// are `Value`s so the hostile null shapes are expressible.
fn obs_frame(
    target: &str,
    epoch: u64,
    checkpoint_text: &str,
    checked_at: Value,
    last_contact: Value,
) -> Value {
    json!({
        "target": target,
        "epoch": epoch,
        "checkpoint": checkpoint_text,
        "checkedAt": checked_at,
        "lastContact": last_contact,
    })
}

/// The saved observation's own opaque checkpoint text, taken from the
/// file's actual bytes.
fn saved_checkpoint_text(bytes: &[u8]) -> String {
    let root: Value = serde_json::from_slice(bytes).expect("the test's independent oracle parses");
    root["observations"][0]["checkpoint"]
        .as_str()
        .expect("the opaque checkpoint text")
        .to_string()
}

/// Asserts the coded refusal is exactly the expected unit and the owned
/// bytes are exactly the fixture's own — never a default, never a rewrite.
fn assert_refused(
    root: &Path,
    hex: &str,
    err: InboxError,
    expected: InboxError,
    installed: &[u8],
    what: &str,
) {
    assert_eq!(err, expected, "{what}");
    assert_eq!(
        file_bytes(root, hex),
        installed,
        "{what}: the owned bytes stand unchanged"
    );
}

// ── 1: the combined commit's one frame, and the restart ────────────────

/// The combined commit persists the batch's real event and the engine's
/// real checkpoint in ONE version 2 frame; a restarted engine restores the
/// saved bytes and its reach counter CONTINUES across the restart (the
/// return and the next episode's offline never restart at one); the saved
/// epoch gates the next commit; and the file's observation frame carries
/// exactly the five declared keys with the checkpoint text verbatim.
#[test]
fn atomic_combined_commit_one_frame_and_restart_continues_the_counter() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // A real offline episode opens, and the commit persists the row and
    // the engine state together.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, occurrences) = offline_of(&mut engine, TARGET, NOW);
    assert_eq!(occurrences, 1, "the first episode's counter starts at one");
    let checkpoint = checkpoint_of(&engine);
    let outcome = store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), None),
            NOW + CADENCE,
        )
        .expect("the combined commit lands");
    assert_eq!(outcome.epoch, 1, "the first commit mints epoch 1");
    assert_eq!(
        outcome.events,
        vec![AppendOutcome::Inserted(InboxId("inbox-1".into()))],
        "one real row retained"
    );

    // The actual file: the combined frame's exact shape, both halves in
    // one replacement.
    let bytes = file_bytes(dir.path(), key.hex());
    let root: Value = serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let root = root.as_object().expect("a map-only root");
    assert_eq!(
        root.keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            "version",
            "storeKey",
            "nextSequence",
            "entries",
            "observations"
        ]),
        "exactly the five frame keys"
    );
    assert_eq!(root["version"], 2, "the combined frame");
    let observations = root["observations"].as_array().expect("the array");
    assert_eq!(observations.len(), 1, "one target's observation");
    let frame = observations[0].as_object().expect("a map-only member");
    assert_eq!(
        frame
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            "target",
            "epoch",
            "checkpoint",
            "checkedAt",
            "lastContact"
        ]),
        "exactly the observation keys"
    );
    assert_eq!(frame["target"], TARGET, "the frame names its target");
    assert_eq!(frame["epoch"], 1, "the minted epoch");
    assert_eq!(frame["checkedAt"], NOW + CADENCE, "the caller's stamp");
    assert_eq!(
        frame["checkpoint"].as_str().expect("the opaque text"),
        String::from_utf8(checkpoint.clone()).expect("the engine text is UTF-8"),
        "the checkpoint text rides verbatim"
    );
    assert_eq!(
        root["entries"].as_array().expect("entry texts").len(),
        1,
        "one entry in the same frame"
    );

    // Restart: a fresh store reads the saved observation and a fresh
    // engine restores its bytes strictly.
    drop(store);
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let saved = reopened
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 1);
    assert_eq!(saved.checkpoint, checkpoint, "the bytes are verbatim");
    assert_eq!(saved.checked_at, Some(NOW + CADENCE));
    assert_eq!(saved.last_contact, Some(NOW + CADENCE));
    let mut fresh = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    fresh
        .restore_checkpoint(&saved.checkpoint)
        .expect("the saved bytes restore strictly");

    // The counter CONTINUES: the restored engine's latched offline
    // returns with the next occurrence, never a reset one.
    let (back, back_occurrences) = back_online_of(&mut fresh, TARGET, NOW + 2 * CADENCE);
    assert_eq!(
        back_occurrences, 2,
        "the counter continued past the saved 1 — never reset"
    );

    // The return commits through the saved epoch and folds into the same
    // episode row; the minted epoch is the next commit's token.
    let back_checkpoint = checkpoint_of(&fresh);
    let outcome = reopened
        .commit(
            &[input_of(&back)],
            &commit_of(&back_checkpoint, Some(NOW + 2 * CADENCE), Some(saved.epoch)),
            NOW + 2 * CADENCE,
        )
        .expect("the folded commit lands");
    assert_eq!(outcome.epoch, 2, "the epoch advanced once");
    assert_eq!(
        outcome.events,
        vec![AppendOutcome::Absorbed(InboxId("inbox-1".into()))],
        "the return folded into the persisted episode row"
    );

    // Restart AGAIN from the published bytes: the next episode's offline
    // continues the counter past the saved bound — the file always
    // carries the newest checkpoint.
    drop(reopened);
    let again = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let saved = again
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 2);
    let mut fresh = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    fresh
        .restore_checkpoint(&saved.checkpoint)
        .expect("the newest bytes restore strictly");
    let (offline, occurrences) = offline_of(&mut fresh, TARGET, NOW + 3 * CADENCE);
    assert_eq!(
        occurrences, 3,
        "the new episode's counter continues past the saved 2"
    );
    assert_eq!(offline.identity().kind(), InboxKind::Offline);
}

// ── 2: the events-empty checkpoint ──────────────────────────────────────

/// An observation with an EMPTY event batch still checkpoints: the file
/// moves with every actual check, the zero stamp is a legitimate integer
/// stamp, and a second events-empty commit still advances the epoch.
#[test]
fn atomic_events_empty_commit_still_checkpoints() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The healthy baseline emits nothing — the real no-event check.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let drafts = step(&mut engine, TARGET, ClusterReach::Reached, NOW);
    assert!(
        drafts.is_empty(),
        "the first reached read baselines silently: {drafts:?}"
    );
    let checkpoint = checkpoint_of(&engine);
    let outcome = store
        .commit(&[], &commit_of(&checkpoint, Some(0), None), NOW)
        .expect("the events-empty commit lands");
    assert!(outcome.events.is_empty(), "no events in, no outcomes out");
    assert_eq!(outcome.epoch, 1, "the checkpoint still minted its epoch");

    // The saved stamps ride as given, zeros included.
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 1);
    assert_eq!(saved.checkpoint, checkpoint, "the bytes are verbatim");
    assert_eq!(
        saved.checked_at,
        Some(0),
        "a zero stamp is a legitimate stamp, distinct from never"
    );
    assert_eq!(saved.last_contact, Some(0));

    // The file: no entries, one observation, still the combined frame.
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), key.hex()))
        .expect("the test's independent oracle parses");
    assert_eq!(root["version"], 2, "the combined frame");
    assert_eq!(root["entries"], json!([]), "the empty batch kept no rows");
    assert_eq!(
        root["observations"].as_array().expect("the array").len(),
        1,
        "the observation is there"
    );

    // A second events-empty commit still checkpoints: the epoch advances.
    let outcome = store
        .commit(
            &[],
            &commit_of(&checkpoint_of(&engine), Some(NOW), Some(1)),
            NOW,
        )
        .expect("the second events-empty commit lands");
    assert_eq!(outcome.epoch, 2, "every actual check persists");
}

// ── 3: required-nullable stamps — null, zero, and the refusals ──────────

/// The two stamps are required-but-nullable integers: a commit whose
/// stamps are `None` persists explicit nulls (the genuine
/// never-checked/never-contacted answer) and reloads as `None` after a
/// restart; a commit with `Some(0)` persists the number zero and reloads
/// `Some(0)` — distinct from null; and a frame with a MISSING stamp key,
/// a negative stamp or a string stamp refuses whole with the bytes
/// unchanged.
#[test]
fn atomic_stamps_are_required_nullable_integers() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The never-checked commit: both stamps None.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, None, None),
            NOW,
        )
        .expect("the never-checked commit lands");
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.checked_at, None, "never checked");
    assert_eq!(saved.last_contact, None, "never contacted");

    // The actual file carries the explicit nulls; a restart answers them
    // as None again.
    let bytes = file_bytes(dir.path(), hex);
    let root: Value = serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    assert_eq!(
        root["observations"][0]["checkedAt"],
        Value::Null,
        "null stamp"
    );
    assert_eq!(
        root["observations"][0]["lastContact"],
        Value::Null,
        "null stamp"
    );
    let entries = root["entries"].clone();
    let real_text = saved_checkpoint_text(&bytes);
    drop(store);
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let saved = reopened
        .observation(TARGET, CADENCE)
        .expect("the restart reads the null stamps")
        .expect("the saved observation is there");
    assert_eq!(saved.checked_at, None);
    assert_eq!(saved.last_contact, None);

    // The zero commit: Some(0) persists the number zero — distinct from
    // null — and reloads Some(0).
    reopened
        .commit(
            &[],
            &commit_of(&checkpoint, Some(0), Some(saved.epoch)),
            NOW,
        )
        .expect("the zero commit lands");
    let saved = reopened
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(
        saved.checked_at,
        Some(0),
        "a zero stamp is a legitimate stamp, distinct from never"
    );
    assert_eq!(saved.last_contact, Some(0));
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), hex))
        .expect("the test's independent oracle parses");
    assert_eq!(root["observations"][0]["checkedAt"], 0, "the zero stamp");
    assert_eq!(root["observations"][0]["lastContact"], 0, "the zero stamp");

    let refuses = |observations: Value, expected: InboxError, what: &str| {
        let fixture = v2_fixture(hex, 1, entries.clone(), observations);
        let _: Value =
            serde_json::from_str(&fixture).expect("a structural counterfactual must be valid JSON");
        let installed = install_fixture(dir.path(), hex, &fixture);
        let err = reopened.observation(TARGET, CADENCE).expect_err(what);
        assert_refused(dir.path(), hex, err, expected, &installed, what);
    };

    // A MISSING stamp key refuses.
    let mut missing_checked = obs_frame(TARGET, 1, &real_text, json!(1), json!(1));
    missing_checked
        .as_object_mut()
        .expect("a map")
        .remove("checkedAt");
    refuses(
        json!([missing_checked]),
        InboxError::InvalidEncoding,
        "a missing checkedAt",
    );
    let mut missing_contact = obs_frame(TARGET, 1, &real_text, json!(1), json!(1));
    missing_contact
        .as_object_mut()
        .expect("a map")
        .remove("lastContact");
    refuses(
        json!([missing_contact]),
        InboxError::InvalidEncoding,
        "a missing lastContact",
    );

    // A NEGATIVE stamp and a STRING stamp are wrong-typed refusals.
    refuses(
        json!([obs_frame(TARGET, 1, &real_text, json!(-1), json!(1))]),
        InboxError::InvalidEncoding,
        "a negative checkedAt",
    );
    refuses(
        json!([obs_frame(TARGET, 1, &real_text, json!(1), json!("now"))]),
        InboxError::InvalidEncoding,
        "a string lastContact",
    );
}

// ── 4: plain paths preserve the saved observation ───────────────────────

/// A plain append, a mark, a mark-all and a retention pruning each reload
/// the combined frame and write it back with the saved observation
/// byte-for-byte intact — same epoch, same checkpoint bytes, same stamps.
#[test]
fn atomic_mark_retention_and_plain_append_preserve_observations() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The base: one real offline row and its checkpoint.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), None),
            NOW + CADENCE,
        )
        .expect("the base commit lands");
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");

    // A plain append preserves the observation whole.
    let approval = approval_event();
    let outcome = store
        .append(input_of(&approval), NOW + CADENCE)
        .expect("the plain append lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-2".into())));
    let after = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(after, saved, "the plain append preserved the observation");

    // The mark paths preserve it too.
    store
        .mark(&[InboxId("inbox-1".into())], true, NOW + CADENCE)
        .expect("the mark lands");
    assert_eq!(
        store
            .observation(TARGET, CADENCE)
            .expect("the read answers")
            .expect("the saved observation is there"),
        saved,
        "the mark preserved the observation"
    );
    store
        .mark_all_read(NOW + CADENCE)
        .expect("the mark-all lands");
    assert_eq!(
        store
            .observation(TARGET, CADENCE)
            .expect("the read answers")
            .expect("the saved observation is there"),
        saved,
        "the mark-all preserved the observation"
    );

    // Retention prunes both rows and still preserves the checkpoint.
    let snap = store
        .snapshot(NOW + THIRTY_DAYS + CADENCE)
        .expect("reads back");
    assert!(
        snap.items.is_empty(),
        "every row's age reached the window: {:?}",
        snap.items
    );
    let after = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(after, saved, "the retention preserved the observation");

    // The persisted frame: entries gone, the observation whole.
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), key.hex()))
        .expect("the test's independent oracle parses");
    assert_eq!(root["version"], 2, "the combined frame");
    assert_eq!(root["entries"], json!([]), "the pruned rows are gone");
    assert_eq!(
        root["observations"].as_array().expect("the array").len(),
        1,
        "the observation survives the prune"
    );
}

// ── 5: the legacy version 1 read and its upgrade ────────────────────────

/// A version 1 Inbox-only file loads strictly and carries no observation;
/// a refused mutation leaves its bytes exactly as installed (no upgrade on
/// a refusal), and a successful mutation upgrades it to the combined frame
/// with both rows riding.
#[test]
fn atomic_legacy_v1_reads_strict_and_upgrades_only_on_success() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();

    // The declared legacy fixture: a real approval row, version 1 shape.
    // The store opens FIRST, so its owner-only notifier child exists for
    // the fixture to land in at its own strict protection.
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let approval = approval_event();
    let entry = serde_json::to_string(&entry_text(1, &approval)).expect("the entry text escapes");
    let installed = install_fixture(
        dir.path(),
        &hex,
        &format!(r#"{{"version":1,"storeKey":"{hex}","nextSequence":1,"entries":[{entry}]}}"#),
    );
    let snap = store.snapshot(NOW).expect("the legacy file loads strictly");
    assert_eq!(snap.items.len(), 1, "the legacy row renders");
    assert_eq!(snap.items[0].id, InboxId("inbox-1".into()));
    assert!(
        store
            .observation(TARGET, CADENCE)
            .expect("the read answers")
            .is_none(),
        "a version 1 file carries no observation"
    );

    // A refused mutation upgrades nothing.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let guard = cli_core::owner_only::pretend::foreign_owner(&dir.path().join("notifier"));
    let err = store
        .append(input_of(&offline), NOW)
        .expect_err("the foreign-owner refusal");
    assert!(
        matches!(err, InboxError::NotConfidential),
        "the strict parent precheck refuses first: {err:?}"
    );
    drop(guard);
    assert_eq!(
        file_bytes(dir.path(), &hex),
        installed,
        "the refused mutation left the version 1 bytes as installed"
    );

    // The successful mutation upgrades to the combined frame.
    let outcome = store
        .append(input_of(&offline), NOW)
        .expect("the mutation succeeds");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-2".into())));
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), &hex))
        .expect("the test's independent oracle parses");
    assert_eq!(root["version"], 2, "upgraded on the successful mutation");
    assert_eq!(
        root.as_object()
            .expect("a map-only root")
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            "version",
            "storeKey",
            "nextSequence",
            "entries",
            "observations"
        ]),
        "the combined frame's exact keys"
    );
    assert_eq!(
        root["observations"],
        json!([]),
        "no observations yet on the upgraded file"
    );
    assert_eq!(
        root["entries"].as_array().expect("entry texts").len(),
        2,
        "both rows ride the upgrade"
    );
}

// ── 6: hostile checkpoints refuse whole, unchanged ──────────────────────

/// A saved checkpoint that fails the engine's own strict whole-frame
/// restore — malformed bytes, another target's frame, an unsupported
/// version — refuses every operation with the bytes unchanged (the load
/// itself validates every checkpoint), never a known-empty fallback; and
/// a commit whose candidate answers for another target refuses as invalid
/// input before anything is written.
#[test]
fn atomic_hostile_checkpoints_refuse_whole_unchanged() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The positive base: a real commit with a real checkpoint.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW), None),
            NOW,
        )
        .expect("the base commit lands");
    let base_bytes = file_bytes(dir.path(), &hex);
    let entries = {
        let root: Value =
            serde_json::from_slice(&base_bytes).expect("the test's independent oracle parses");
        root["entries"].clone()
    };
    let real_text = saved_checkpoint_text(&base_bytes);

    // Malformed checkpoint bytes refuse the read — and the whole load.
    let installed = install_fixture(
        dir.path(),
        &hex,
        &v2_fixture(
            &hex,
            1,
            entries.clone(),
            json!([obs_frame(TARGET, 1, "not-json", json!(1), json!(1))]),
        ),
    );
    let err = store
        .observation(TARGET, CADENCE)
        .expect_err("a malformed checkpoint refuses");
    assert_refused(
        dir.path(),
        &hex,
        err,
        InboxError::InvalidState,
        &installed,
        "a malformed checkpoint",
    );
    let err = store.snapshot(NOW).expect_err("the poisoned load refuses");
    assert_eq!(
        err,
        InboxError::InvalidState,
        "every operation refuses a file no store could have written"
    );

    // Another target's real checkpoint under this target's frame refuses.
    let mut other = TargetEngine::new(ELSEWHERE, CADENCE).expect("a positive cadence");
    offline_of(&mut other, ELSEWHERE, NOW);
    let other_text = String::from_utf8(checkpoint_of(&other)).expect("the engine text is UTF-8");
    let installed = install_fixture(
        dir.path(),
        &hex,
        &v2_fixture(
            &hex,
            1,
            entries.clone(),
            json!([obs_frame(TARGET, 1, &other_text, json!(1), json!(1))]),
        ),
    );
    let err = store
        .observation(TARGET, CADENCE)
        .expect_err("a wrong-target checkpoint refuses");
    assert_refused(
        dir.path(),
        &hex,
        err,
        InboxError::InvalidState,
        &installed,
        "a wrong-target checkpoint",
    );

    // An unsupported engine frame version refuses: the root's pinned
    // version, spliced once, is inside the opaque text.
    let spliced = real_text.replacen(r#""version":1"#, r#""version":2"#, 1);
    assert!(spliced != real_text, "the splice landed on the root gate");
    let installed = install_fixture(
        dir.path(),
        &hex,
        &v2_fixture(
            &hex,
            1,
            entries,
            json!([obs_frame(TARGET, 1, &spliced, json!(1), json!(1))]),
        ),
    );
    let err = store
        .observation(TARGET, CADENCE)
        .expect_err("an unsupported checkpoint version refuses");
    assert_refused(
        dir.path(),
        &hex,
        err,
        InboxError::InvalidState,
        &installed,
        "an unsupported checkpoint version",
    );

    // The store accepts its own frame again, then refuses a commit whose
    // candidate answers for another target — before anything is written.
    let restored = String::from_utf8(base_bytes.clone()).expect("the base bytes are UTF-8");
    install_fixture(dir.path(), &hex, &restored);
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the base loads again")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 1, "the base stands");
    let mut other = TargetEngine::new(ELSEWHERE, CADENCE).expect("a positive cadence");
    offline_of(&mut other, ELSEWHERE, NOW);
    let other_checkpoint = checkpoint_of(&other);
    let foreign = ObservationCommit {
        target: TARGET,
        effective_cadence_ms: CADENCE,
        checkpoint: &other_checkpoint,
        checked_at: Some(NOW),
        last_contact: Some(NOW),
        expected_epoch: Some(1),
    };
    let err = store
        .commit(&[], &foreign, NOW)
        .expect_err("a foreign candidate refuses");
    assert_eq!(err, InboxError::InvalidInput, "the candidate binding");
    assert_eq!(
        file_bytes(dir.path(), &hex),
        base_bytes,
        "the refused commit left the base bytes as they stand"
    );
}

// ── 7: the commit binds its events and cadence to the target ───────────

/// A combined commit whose batch carries another target's event refuses
/// whole as invalid input (bytes unchanged, epoch untouched), a zero
/// cadence refuses as invalid input, and the bound commit lands.
#[test]
fn atomic_commit_binds_its_events_and_cadence_to_the_target() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The base: this target's real row and checkpoint.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW), None),
            NOW,
        )
        .expect("the base commit lands");
    let base_bytes = file_bytes(dir.path(), &hex);

    // A foreign target's REAL event in the batch refuses the whole commit.
    let mut other = TargetEngine::new(ELSEWHERE, CADENCE).expect("a positive cadence");
    let (foreign_offline, _) = offline_of(&mut other, ELSEWHERE, NOW);
    let err = store
        .commit(
            &[input_of(&foreign_offline)],
            &commit_of(&checkpoint, Some(NOW), Some(1)),
            NOW,
        )
        .expect_err("a foreign-target event refuses the whole commit");
    assert_eq!(err, InboxError::InvalidInput, "the events binding");
    assert_eq!(
        file_bytes(dir.path(), &hex),
        base_bytes,
        "the refused commit left the base bytes as they stand"
    );

    // A zero cadence is the caller's invalid input, refused whole.
    let zero = ObservationCommit {
        target: TARGET,
        effective_cadence_ms: 0,
        checkpoint: &checkpoint,
        checked_at: Some(NOW),
        last_contact: Some(NOW),
        expected_epoch: Some(1),
    };
    let err = store
        .commit(&[], &zero, NOW)
        .expect_err("a zero cadence refuses");
    assert_eq!(err, InboxError::InvalidInput, "the declared cadence");
    assert_eq!(
        file_bytes(dir.path(), &hex),
        base_bytes,
        "the refused commit left the base bytes as they stand"
    );

    // The positive control: the target's own next event, bound, lands and
    // mints the next epoch.
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    let mut rebased = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    rebased
        .restore_checkpoint(&saved.checkpoint)
        .expect("the saved bytes restore strictly");
    let approval = approval_event();
    let outcome = store
        .commit(
            &[input_of(&approval)],
            &commit_of(&checkpoint_of(&rebased), Some(NOW + CADENCE), Some(1)),
            NOW + CADENCE,
        )
        .expect("the bound commit lands");
    assert_eq!(outcome.epoch, 2, "the epoch advanced once");
    assert_eq!(
        outcome.events,
        vec![AppendOutcome::Inserted(InboxId("inbox-2".into()))],
        "the bound event retained"
    );
}

// ── 8: the pre-rename failures advance nothing ──────────────────────────

/// A commit refused at the confidentiality PRECHECK (before even a temp
/// file exists, through the existing pretend seam) leaves the file's bytes
/// exactly as they stand: no row minted, no epoch advanced, the saved
/// checkpoint untouched.
#[test]
fn atomic_preflight_refusal_writes_nothing_and_advances_nothing() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The base: one real row, one saved checkpoint, epoch 1.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW), None),
            NOW,
        )
        .expect("the base commit lands");
    let base_bytes = file_bytes(dir.path(), &hex);
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");

    // The next commit fails at the parent precheck, before the temp file.
    let mut rebased = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    rebased
        .restore_checkpoint(&saved.checkpoint)
        .expect("the saved bytes restore strictly");
    let (back, _) = back_online_of(&mut rebased, TARGET, NOW + CADENCE);
    let next_checkpoint = checkpoint_of(&rebased);
    let guard = cli_core::owner_only::pretend::foreign_owner(&dir.path().join("notifier"));
    let err = store
        .commit(
            &[input_of(&back)],
            &commit_of(&next_checkpoint, Some(NOW + CADENCE), Some(1)),
            NOW + CADENCE,
        )
        .expect_err("the preflight refusal");
    assert!(
        matches!(err, InboxError::NotConfidential),
        "the per-operation parent precheck refuses first: {err:?}"
    );
    drop(guard);

    // Nothing published, nothing advanced.
    assert_eq!(
        file_bytes(dir.path(), &hex),
        base_bytes,
        "the failed commit left the base bytes exactly as they stand"
    );
    let after = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(after, saved, "no epoch advance, no checkpoint clobber");
    let snap = store.snapshot(NOW + CADENCE).expect("reads back");
    assert_eq!(snap.items.len(), 1, "the failure minted no row");
}

/// Restores a directory's own mode on drop, so a mid-test panic cannot
/// leave the owned fixture unwritable for the other tests' cleanup.
#[cfg(unix)]
struct ModeGuard {
    path: std::path::PathBuf,
    restore: std::fs::Permissions,
}

#[cfg(unix)]
impl ModeGuard {
    /// Restricts the directory to read-and-traverse only (no write bit).
    fn restrict_0500(path: &Path) -> Self {
        let restore = std::fs::metadata(path)
            .expect("the owned directory exists")
            .permissions();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o500))
            .expect("the test restricts its own directory");
        Self {
            path: path.to_path_buf(),
            restore,
        }
    }
}

#[cfg(unix)]
impl Drop for ModeGuard {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, self.restore.clone());
    }
}

/// The ACTUAL pre-rename write failure: the owned notifier directory loses
/// its write bit (0500), so loading the valid private file still succeeds
/// while the durable replace's temp-file creation fails `EACCES` — before
/// any rename. The commit answers the typed `Io(PermissionDenied)` and the
/// file's bytes, the saved epoch and the rows stand exactly as they were.
/// A privileged run (which ignores directory permissions) is REPORTED by
/// a failed probe, never by a weakened oracle.
#[test]
#[cfg(unix)]
fn atomic_pre_rename_write_failure_writes_nothing_and_advances_nothing() {
    use std::fs::Permissions;

    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The base: one real row, one saved checkpoint, epoch 1.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW), None),
            NOW,
        )
        .expect("the base commit lands");
    let base_bytes = file_bytes(dir.path(), &hex);
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");

    // The test's own directory loses its write bit, restored on drop.
    let notifier = dir.path().join("notifier");
    let guard = ModeGuard::restrict_0500(&notifier);

    // A direct probe of the actual permission effect: if this process can
    // still create files in the restricted directory, it is privileged
    // and the EACCES oracle cannot fire — reported here, never weakened.
    let probe = notifier.join(".wi803-eacces-probe");
    let write_blocked = match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
    {
        Err(_) => true,
        Ok(handle) => {
            drop(handle);
            let _ = std::fs::remove_file(&probe);
            false
        }
    };
    assert!(
        write_blocked,
        "privileged run: directory permissions do not block this process, so \
         the EACCES write-failure oracle cannot be exercised here"
    );

    // The LOAD still succeeds on the valid private file.
    let readable = store
        .observation(TARGET, CADENCE)
        .expect("the read succeeds on the restricted directory");
    assert_eq!(
        readable.as_ref().expect("the saved observation is there"),
        &saved,
        "the restricted directory still reads its own file"
    );

    // The commit fails at the temp file's creation — pre-rename.
    let mut rebased = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    rebased
        .restore_checkpoint(&saved.checkpoint)
        .expect("the saved bytes restore strictly");
    let (back, _) = back_online_of(&mut rebased, TARGET, NOW + CADENCE);
    let next_checkpoint = checkpoint_of(&rebased);
    let err = store
        .commit(
            &[input_of(&back)],
            &commit_of(&next_checkpoint, Some(NOW + CADENCE), Some(1)),
            NOW + CADENCE,
        )
        .expect_err("the injected temp-create failure");
    assert!(
        matches!(err, InboxError::Io(ErrorKind::PermissionDenied)),
        "the temp file's creation fails EACCES on the read-only directory: {err:?}"
    );

    // Nothing published, nothing advanced — while still restricted.
    assert_eq!(
        file_bytes(dir.path(), &hex),
        base_bytes,
        "the failed write left the base bytes exactly as they stand"
    );
    assert_eq!(
        store
            .observation(TARGET, CADENCE)
            .expect("the read answers")
            .expect("the saved observation is there"),
        saved,
        "no epoch advance, no checkpoint clobber"
    );
    let snap = store.snapshot(NOW + CADENCE).expect("reads back");
    assert_eq!(snap.items.len(), 1, "the failure minted no row");

    // The guard restores the directory's own mode.
    drop(guard);
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let outcome = reopened
        .commit(
            &[input_of(&back)],
            &commit_of(&next_checkpoint, Some(NOW + CADENCE), Some(1)),
            NOW + CADENCE,
        )
        .expect("the restored directory accepts the same commit");
    assert_eq!(outcome.epoch, 2, "the rebased commit lands once restored");
}

// ── 9: the post-rename ambiguity reloads the published frame ────────────

/// A commit whose durable replace fails AFTER the rename answers a typed
/// error while the bytes may be published; the actual frame reloads
/// coherent in BOTH halves — exactly the committed row and exactly the
/// committed checkpoint — the retried event dedupes without double
/// counting, and the published epoch is the next commit's base.
#[test]
fn atomic_post_rename_ambiguity_reloads_the_published_frame() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The commit whose publish cannot be known.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    cli_core::fsutil::testing::fail_next_dir_sync();
    let err = store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), None),
            NOW + CADENCE,
        )
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, InboxError::Io(ErrorKind::Other)),
        "the typed helper error: {err:?}"
    );

    // The actual published frame, reloaded fresh: both halves coherent.
    drop(store);
    let fresh = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let snap = fresh
        .snapshot(NOW + CADENCE)
        .expect("the fresh reload reads the published frame");
    assert_eq!(snap.items.len(), 1, "exactly the committed row — no double");
    let saved = fresh
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the published checkpoint is there");
    assert_eq!(saved.epoch, 1, "the published epoch");
    assert_eq!(saved.checkpoint, checkpoint, "the published bytes verbatim");

    // The retry of the SAME event is the no-op duplicate: no double
    // count, no re-unread.
    let outcome = fresh
        .append(input_of(&offline), NOW + CADENCE)
        .expect("the retry answers");
    assert_eq!(
        outcome,
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "the replay deduped against the published row"
    );
    assert_eq!(
        fresh
            .snapshot(NOW + CADENCE)
            .expect("reads back")
            .items
            .len(),
        1,
        "no extra row"
    );

    // The published epoch is the base for the next commit.
    let outcome = fresh
        .commit(
            &[],
            &commit_of(
                &checkpoint_of(&engine),
                Some(NOW + 2 * CADENCE),
                Some(saved.epoch),
            ),
            NOW + 2 * CADENCE,
        )
        .expect("the rebased commit lands");
    assert_eq!(
        outcome.epoch, 2,
        "the epoch advanced from the published one"
    );
}

// ── 9b: the published frame disciplines the combined retry ──────────────

/// After a possibly-published post-rename error, the ORIGINAL combined
/// commit retried with its ORIGINAL epoch expectation refuses
/// `StaleObservation` byte-identically (the file's read-marked frame
/// stands untouched); rebasing on the PUBLISHED saved epoch and retrying
/// the combined commit with the SAME event answers `Duplicate` — the read
/// flag and the occurrence count stay exactly as the person left them,
/// and the epoch advances exactly once.
#[test]
fn atomic_published_frame_disciplines_the_combined_retry() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The original combined commit fails AFTER the rename: published.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, original_occurrences) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    cli_core::fsutil::testing::fail_next_dir_sync();
    let err = store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), None),
            NOW + CADENCE,
        )
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, InboxError::Io(ErrorKind::Other)),
        "the typed helper error: {err:?}"
    );

    // The actual published frame, reloaded fresh.
    drop(store);
    let fresh = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    assert_eq!(
        fresh
            .snapshot(NOW + CADENCE)
            .expect("reads back")
            .items
            .len(),
        1,
        "exactly the published row"
    );
    let published = fresh
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the published checkpoint is there");
    assert_eq!(published.epoch, 1);

    // The person reads the row.
    fresh
        .mark(&[InboxId("inbox-1".into())], true, NOW + CADENCE)
        .expect("the person reads the row");
    let read_marked = file_bytes(dir.path(), &hex);

    // The ORIGINAL combined commit retried with its ORIGINAL expectation
    // (None — nothing saved yet) refuses stale, byte-identically.
    let err = fresh
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), None),
            NOW + CADENCE,
        )
        .expect_err("the original expectation is behind the published epoch");
    assert_eq!(
        err,
        InboxError::StaleObservation,
        "the stale combined retry refuses"
    );
    assert_eq!(
        file_bytes(dir.path(), &hex),
        read_marked,
        "the refusal left the read-marked frame byte-identical"
    );

    // Rebased on the PUBLISHED saved epoch, the same combined commit is
    // the no-op duplicate: no double count, no re-unread.
    let rebased = fresh
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the published checkpoint is there");
    assert_eq!(rebased.epoch, 1, "the published epoch");
    let outcome = fresh
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW + CADENCE), Some(rebased.epoch)),
            NOW + CADENCE,
        )
        .expect("the rebased combined retry answers");
    assert_eq!(
        outcome.events,
        vec![AppendOutcome::Duplicate(InboxId("inbox-1".into()))],
        "the same event is the no-op duplicate"
    );
    assert_eq!(
        outcome.epoch, 2,
        "the epoch advanced exactly once from the published one"
    );
    let snap = fresh.snapshot(NOW + CADENCE).expect("reads back");
    assert_eq!(snap.items.len(), 1, "still exactly one row");
    assert_eq!(
        snap.items[0].read, true,
        "the retry never re-unread the row the person had read"
    );
    assert_eq!(snap.unread, 0, "the count follows the read flag");
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), &hex))
        .expect("the test's independent oracle parses");
    let entry = root["entries"].as_array().expect("entry texts")[0]
        .as_str()
        .expect("ORIGINAL entry text");
    assert!(
        entry.contains(r#""read":true"#),
        "the persisted row carries the person's read flag"
    );
    assert_eq!(
        original_occurrences, 1,
        "the occurrence count the published row absorbed"
    );
}

// ── 10: the stale writer ────────────────────────────────────────────────

/// A commit naming a saved epoch the file does not carry refuses as stale
/// — including an expectation where no observation exists yet — and a
/// writer left behind by another's commit cannot clobber the newer
/// checkpoint: the bytes stand until it reloads and rebases.
#[test]
fn atomic_stale_writer_cannot_clobber_a_newer_checkpoint() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();

    // Two real, distinct checkpoints.
    let mut engine_a = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    offline_of(&mut engine_a, TARGET, NOW);
    let c1 = checkpoint_of(&engine_a);
    let mut engine_b = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    offline_of(&mut engine_b, TARGET, NOW);
    back_online_of(&mut engine_b, TARGET, NOW + CADENCE);
    let c2 = checkpoint_of(&engine_b);
    assert!(
        c1 != c2,
        "the two candidates are genuinely different states"
    );

    let writer_a = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let writer_b = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // An expectation with no saved observation yet refuses.
    let err = writer_a
        .commit(&[], &commit_of(&c1, Some(NOW), Some(1)), NOW)
        .expect_err("nothing to rebase yet");
    assert_eq!(err, InboxError::StaleObservation, "the empty-file gate");

    // A commits first: epoch 1 with C1.
    writer_a
        .commit(&[], &commit_of(&c1, Some(NOW), None), NOW)
        .expect("the first commit lands");

    // B rebases from the file and commits the newer checkpoint: epoch 2.
    let saved = writer_b
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 1);
    writer_b
        .commit(
            &[],
            &commit_of(&c2, Some(NOW + CADENCE), Some(1)),
            NOW + CADENCE,
        )
        .expect("the newer commit lands");

    // A — still expecting epoch 1 — refuses whole: the newer checkpoint
    // survives byte for byte, the epoch stands at 2.
    let before = file_bytes(dir.path(), &hex);
    let err = writer_a
        .commit(
            &[],
            &commit_of(&c1, Some(NOW + 2 * CADENCE), Some(1)),
            NOW + 2 * CADENCE,
        )
        .expect_err("the stale writer refuses");
    assert_eq!(err, InboxError::StaleObservation, "the epoch gate");
    assert_eq!(
        file_bytes(dir.path(), &hex),
        before,
        "the stale writer changed nothing"
    );
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), &hex))
        .expect("the test's independent oracle parses");
    assert_eq!(
        root["observations"][0]["checkpoint"]
            .as_str()
            .expect("the text"),
        String::from_utf8(c2.clone()).expect("the engine text is UTF-8"),
        "the NEWER checkpoint survived the stale attempt"
    );
    assert_eq!(
        root["observations"][0]["epoch"], 2,
        "the newer epoch stands"
    );

    // A reloads, rebases, and its commit lands on the current epoch.
    let saved = writer_a
        .observation(TARGET, CADENCE)
        .expect("the read answers")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 2, "the reload sees the newer epoch");
    writer_a
        .commit(
            &[],
            &commit_of(&c1, Some(NOW + 2 * CADENCE), Some(2)),
            NOW + 2 * CADENCE,
        )
        .expect("the rebased commit lands");
    let root: Value = serde_json::from_slice(&file_bytes(dir.path(), &hex))
        .expect("the test's independent oracle parses");
    assert_eq!(
        root["observations"][0]["checkpoint"]
            .as_str()
            .expect("the text"),
        String::from_utf8(c1).expect("the engine text is UTF-8"),
        "the rebased writer's checkpoint is the file's own now"
    );
    assert_eq!(
        root["observations"][0]["epoch"], 3,
        "the epoch advanced once"
    );
}

// ── 11: strict observation frame shapes ─────────────────────────────────

/// The observation members are strict: a zero epoch and a duplicated
/// target are states no store could produce; a positional member, an
/// unknown member key, a missing target and a non-array observations
/// value refuse as the coded encoding refusal. Every refusal leaves the
/// owned bytes exactly as installed.
#[test]
fn atomic_observation_frames_strict_shapes() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let hex = key.hex().to_string();
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // The positive base: a real commit, then its real entries and real
    // checkpoint text for the hostile fixtures.
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let (offline, _) = offline_of(&mut engine, TARGET, NOW);
    let checkpoint = checkpoint_of(&engine);
    store
        .commit(
            &[input_of(&offline)],
            &commit_of(&checkpoint, Some(NOW), None),
            NOW,
        )
        .expect("the base commit lands");
    let base_bytes = file_bytes(dir.path(), &hex);
    let entries = {
        let root: Value =
            serde_json::from_slice(&base_bytes).expect("the test's independent oracle parses");
        root["entries"].clone()
    };
    let real_text = saved_checkpoint_text(&base_bytes);

    let refuses = |fixture: String, expected: InboxError, what: &str| {
        let _: Value =
            serde_json::from_str(&fixture).expect("a structural counterfactual must be valid JSON");
        let installed = install_fixture(dir.path(), &hex, &fixture);
        let err = store.observation(TARGET, CADENCE).expect_err(what);
        assert_refused(dir.path(), &hex, err, expected, &installed, what);
    };

    // A zero epoch: no store could have minted it.
    refuses(
        v2_fixture(
            &hex,
            1,
            entries.clone(),
            json!([obs_frame(TARGET, 0, &real_text, json!(1), json!(1))]),
        ),
        InboxError::InvalidState,
        "a zero epoch",
    );

    // A duplicated target: two frames answering for the same engine.
    refuses(
        v2_fixture(
            &hex,
            1,
            entries.clone(),
            json!([
                obs_frame(TARGET, 1, &real_text, json!(1), json!(1)),
                obs_frame(TARGET, 2, &real_text, json!(1), json!(1)),
            ]),
        ),
        InboxError::InvalidState,
        "a duplicated target",
    );

    // A positional member: the map-only guard refuses the array shape.
    refuses(
        v2_fixture(
            &hex,
            1,
            entries.clone(),
            json!([[TARGET, 1, real_text.clone(), 1, 1]]),
        ),
        InboxError::InvalidEncoding,
        "a positional observation member",
    );

    // An unknown member key refuses.
    let mut extra = obs_frame(TARGET, 1, &real_text, json!(1), json!(1));
    extra["extra"] = json!(1);
    refuses(
        v2_fixture(&hex, 1, entries.clone(), json!([extra])),
        InboxError::InvalidEncoding,
        "an unknown member key",
    );

    // A missing target key refuses.
    let mut missing = obs_frame(TARGET, 1, &real_text, json!(1), json!(1));
    missing.as_object_mut().expect("a map").remove("target");
    refuses(
        v2_fixture(&hex, 1, entries.clone(), json!([missing])),
        InboxError::InvalidEncoding,
        "a missing target key",
    );

    // A non-array observations value refuses.
    refuses(
        v2_fixture(
            &hex,
            1,
            entries,
            json!({ "fixture-prod": obs_frame(TARGET, 1, &real_text, json!(1), json!(1)) }),
        ),
        InboxError::InvalidEncoding,
        "a mapped observations value",
    );

    // The store accepts its own frame again.
    let restored = String::from_utf8(base_bytes).expect("the base bytes are UTF-8");
    install_fixture(dir.path(), &hex, &restored);
    let saved = store
        .observation(TARGET, CADENCE)
        .expect("the base loads again")
        .expect("the saved observation is there");
    assert_eq!(saved.epoch, 1, "the base stands");
}
