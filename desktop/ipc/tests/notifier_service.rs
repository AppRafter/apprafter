// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-805: the composed notifier consumer's own focused tests, over ACTUAL
//! producers and the ACTUAL owned filesystem only. The accepted
//! [`notifier_record.rs`](self::record_harness) harness is mounted whole as
//! a PUBLIC child module (the G524 lesson) and the new production leaf is
//! mounted exactly the way production wiring mounts it: `service.rs`'s
//! `super::` sibling routes land on this file's root re-exports, beside
//! the same `inbox`, `instance_lock` and `target_toggles` leaves it owns.
//! Every test this file adds is named `service_`, so the harness's own
//! tests ride along distinguishable.
//!
//! Every stored fact flows through THIS service end to end — a genuine
//! Core fixture [`StatusReport`] sampled through the actual
//! [`reader::read_sampled`] seam, projected by the accepted
//! `project_reading`, diffed by a fresh engine restored from the durable
//! frame, captured through [`CapturedEvent::capture`] and committed by ONE
//! [`InboxStore::commit`] — never a hand-built draft that skips the
//! engine, and no separate engine checkpoint file: the inbox file IS the
//! engine's durable frame across restarts. Fixtures are owned temp roots
//! made through the existing owner-only helper; the post-rename fault is
//! the existing `fsutil::testing::fail_next_dir_sync` seam (Unix-only);
//! the concurrency proof uses a barrier and order-independent assertions,
//! never a sleep. No wall clock, live cluster, credential, host account,
//! system path, app binary or full native suite is involved, and no
//! runtime-startup activation is claimed here.

#[path = "notifier_record.rs"]
pub mod record_harness;

// The mounted leaves' `super::`/`super::super::` sibling routes land HERE,
// so this root re-exports exactly the modules the production tree names.
pub use record_harness::identity;
pub use record_harness::items_pipeline::{approvals, engine, gaps, inputs, items, reader};
pub use record_harness::record;
pub use record_harness::words;

#[path = "../../src-tauri/src/notifier/inbox.rs"]
pub mod inbox;

#[path = "../../src-tauri/src/notifier/instance_lock.rs"]
pub mod instance_lock;

#[path = "../../src-tauri/src/notifier/target_toggles.rs"]
pub mod target_toggles;

#[path = "../../src-tauri/src/notifier/service.rs"]
pub mod service;

use std::convert::Infallible;
#[cfg(unix)]
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Barrier;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
#[cfg(unix)]
use apprafter_core::migration::{PendingPlan, PendingPlans};
#[cfg(unix)]
use apprafter_core::status::Section;
use apprafter_core::UiError;
use apprafter_desktop_ipc::{InboxId, InboxKind};

use inbox::{AppendOutcome, InboxError, SavedObservation, StoreKey};
use instance_lock::LockError;
use record_harness::items_pipeline;
use service::{NotifierService, ObserveInput, ServiceError};
use target_toggles::ToggleAvailability;

/// The accepted pipeline's own declared target.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s.
const CADENCE: u64 = 60_000;
/// A snapshot instant above every fixture stamp and far inside retention.
const SNAP_NOW: u64 = 1_000_000;
/// The first store's validated key bytes (ASCII lower hex).
const KEY_A: [u8; 16] = *b"0123456789abcdef";
/// A second store's validated key bytes.
const KEY_B: [u8; 16] = *b"fedcba9876543210";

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

/// A clean declared refusal payload for the plain half of a bad pair.
fn plain_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed (forbidden): the app list".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    }
}

/// The healthy fixture read, its reach overridden.
fn read_with(reach: ClusterReach) -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = TARGET.to_string();
    report.reach = reach;
    report
}

/// One actual sample of the declared read at the declared instant, through
/// the real sampling seam.
fn sample(reach: ClusterReach, at: u64) -> reader::SampledReport {
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(read_with(reach)),
    };
    reader::read_sampled(&mut scripted, &mut clock, TARGET)
        .expect("the scripted reader answers for its target")
}

/// One actual-check observation through the service: the sampled report,
/// the declared cadence, `found_at` and last contact all at the instant.
fn observe_check(
    svc: &NotifierService,
    reach: ClusterReach,
    at: u64,
) -> Result<service::ObserveOutcome, ServiceError> {
    let sampled = sample(reach, at);
    svc.observe(
        TARGET,
        ObserveInput {
            sampled: &sampled,
            effective_cadence_ms: CADENCE,
            found_at: at,
            mode: engine::ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
            cause: None,
            last_contact: Some(at),
        },
    )
}

/// One provided-view observation through the service: the same explicit
/// input with the view mode (the gap cursor never moves).
fn observe_view(
    svc: &NotifierService,
    reach: ClusterReach,
    at: u64,
) -> Result<service::ObserveOutcome, ServiceError> {
    let sampled = sample(reach, at);
    svc.observe(
        TARGET,
        ObserveInput {
            sampled: &sampled,
            effective_cadence_ms: CADENCE,
            found_at: at,
            mode: engine::ObservationMode::ProvidedView,
            cause: None,
            last_contact: Some(at),
        },
    )
}

// ── Store fixtures ──────────────────────────────────────────────────────

/// A validated store key from the declared bytes.
fn key_of(bytes: &[u8; 16]) -> StoreKey {
    StoreKey::from_bytes(bytes).expect("a declared ASCII lower-hex key")
}

/// An owned fixture root, made through the existing owner-only helper:
/// owner-only from its creation on every platform.
fn owned_root() -> cli_core::owner_only::TempDir {
    cli_core::owner_only::temp_dir("apprafter-wi805-").expect("an owned fixture root")
}

/// The inbox file's exact path for the key (the documented layout).
fn inbox_file(root: &Path, hex: &str) -> PathBuf {
    root.join("notifier").join(format!("inbox-{hex}.json"))
}

/// The toggle file's exact path for the key (the documented layout).
fn toggles_file(root: &Path, hex: &str) -> PathBuf {
    root.join("notifier").join(format!("targets-{hex}.json"))
}

/// The stored observation read back through the service, unwrapped.
fn saved(svc: &NotifierService) -> SavedObservation {
    svc.observation(TARGET, CADENCE)
        .expect("the observation read answers")
        .expect("the target has a saved observation")
}

// ── 1: the first actual check baselines and saves the observation ──────

/// A genuine fixture report rides the service: the first actual check is
/// the silent baseline (no rows), the saved observation lands in the ONE
/// file with the exact nullable stamps, and a provided view mints the next
/// epoch WITHOUT moving the saved checked-at stamp. A foreign target
/// refuses as the engine's own typed mismatch.
#[test]
fn service_first_actual_check_baselines_and_a_view_keeps_the_stamp() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");

    let baseline = observe_check(&svc, ClusterReach::Reached, 1_000).expect("the check commits");
    assert!(
        baseline.commit.events.is_empty(),
        "the first reached read baselines silently"
    );
    assert_eq!(baseline.commit.epoch, 1, "the first minted epoch");
    let snap = svc.snapshot(SNAP_NOW).expect("the snapshot answers");
    assert_eq!(snap.items.len(), 0, "no rows yet");
    let frame = saved(&svc);
    assert_eq!(frame.target, TARGET);
    assert_eq!(frame.epoch, 1);
    assert_eq!(frame.checked_at, Some(1_000), "the actual check stamped");
    assert_eq!(frame.last_contact, Some(1_000), "the caller's stamp rode");

    // A provided view mints the next epoch and moves only last contact.
    let view = observe_view(&svc, ClusterReach::Reached, 61_000).expect("the view commits");
    assert!(
        view.commit.events.is_empty(),
        "an unchanged view emits nothing"
    );
    assert_eq!(view.commit.epoch, 2);
    let frame = saved(&svc);
    assert_eq!(
        frame.checked_at,
        Some(1_000),
        "a view is never an actual check"
    );
    assert_eq!(frame.last_contact, Some(61_000), "the caller's stamp rode");

    // A report for another target refuses as the engine's own guard.
    let sampled = sample(ClusterReach::Reached, 121_000);
    let err = svc
        .observe(
            "wi805-elsewhere",
            ObserveInput {
                sampled: &sampled,
                effective_cadence_ms: CADENCE,
                found_at: 121_000,
                mode: engine::ObservationMode::ActualCheck {
                    effective_cadence_ms: CADENCE,
                },
                cause: None,
                last_contact: None,
            },
        )
        .expect_err("a foreign target refuses");
    assert!(
        matches!(
            err,
            ServiceError::Engine(engine::EngineError::TargetMismatch)
        ),
        "the typed engine guard: {err:?}"
    );

    // The whole durable frame survives a real service restart.
    drop(svc);
    let reopened = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens");
    assert_eq!(saved(&reopened), frame, "the frame reloads identically");
}

// ── 2: two failures persist the offline row; WI-797 folds and restart ──

/// Two distinct failures confirm an offline row through the service; the
/// mark-read flag survives a real restart; the back-online folds into the
/// SAME persisted row without re-unreading; the second offline folds again,
/// counts "2 offline episodes." and re-unreads — the accepted WI-797
/// aggregate semantics, driven entirely through the one service.
#[test]
fn service_two_failures_persist_offline_and_the_folds_obey_wi797() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");

    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };

    assert!(
        observe_check(&svc, bad_a.clone(), 1_000)
            .expect("the first bad read arms silently")
            .commit
            .events
            .is_empty(),
        "one bad read only arms the streak"
    );
    let confirmed = observe_check(&svc, bad_b.clone(), 61_000).expect("the confirm commits");
    assert_eq!(
        confirmed.commit.events,
        vec![AppendOutcome::Inserted(InboxId("inbox-1".into()))],
        "the confirmed offline opens the episode row"
    );
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.items.len(), 1);
    assert_eq!(snap.unread, 1, "a new non-gap row is unread");
    assert_eq!(snap.items[0].kind, InboxKind::Offline);
    assert_eq!(
        snap.items[0].body, "the cluster API refused access",
        "a lone offline keeps the plain words: no count line yet"
    );

    // The mark lands, then a REAL restart: drop the service (its lock and
    // every in-memory state) and reopen over the same owned bytes.
    svc.mark(&[InboxId("inbox-1".into())], true, 70_000)
        .expect("the row marks read");
    drop(svc);
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens");
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert!(snap.items[0].read, "the read flag survives the restart");
    assert_eq!(snap.unread, 0);

    // The back-online folds into the SAME row: current state only, never
    // re-unread, the count line the whole body.
    let outcome = observe_check(&svc, ClusterReach::Reached, 121_000).expect("the return commits");
    assert_eq!(
        outcome.commit.events,
        vec![AppendOutcome::Absorbed(InboxId("inbox-1".into()))],
        "the return folded into the same persisted row"
    );
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.unread, 0, "a recovery never re-unreads");
    assert_eq!(snap.items[0].kind, InboxKind::BackOnline);
    assert_eq!(snap.items[0].body, "1 offline episode.");

    // The second offline folds again: counted, re-unread, the current
    // state's own words on the row — the WI-797 aggregate.
    observe_check(&svc, bad_a, 181_000).expect("the arm commits");
    let outcome = observe_check(&svc, bad_b, 241_000).expect("the second offline commits");
    assert_eq!(
        outcome.commit.events,
        vec![AppendOutcome::Absorbed(InboxId("inbox-1".into()))]
    );
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.unread, 1, "the new offline re-unread");
    assert_eq!(snap.items[0].kind, InboxKind::Offline);
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n2 offline episodes.",
        "the count line joins the offline body as its own line"
    );
    assert_eq!(snap.items[0].at, 241_000, "the stamp followed the fold");

    // The whole folded state reloads identically after another restart.
    drop(svc);
    let again = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens again");
    assert_eq!(
        again.snapshot(SNAP_NOW).expect("reads back"),
        snap,
        "the folded aggregate persists whole"
    );
}

// ── 3: the restart replay sample neither doubles nor re-unreads ────────

/// The engine's durable frame lives in the ONE inbox file: after a real
/// service restart the fresh engine restores from it (the occurrence
/// counter continues), the replayed same sample emits nothing and moves
/// nothing, and the next genuinely new offline folds with the continued
/// counter — "3 offline episodes.".
#[test]
fn service_restart_replay_sample_neither_doubles_nor_reunread() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };

    observe_check(&svc, bad_a.clone(), 1_000).expect("the arm commits");
    observe_check(&svc, bad_b.clone(), 61_000).expect("the offline commits");
    observe_check(&svc, ClusterReach::Reached, 121_000).expect("the return commits");
    svc.mark(&[InboxId("inbox-1".into())], true, 130_000)
        .expect("the row marks read");

    // The REAL restart: a fresh engine restored from the durable frame
    // inside the inbox file — no separate checkpoint anywhere.
    drop(svc);
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens");

    observe_check(&svc, bad_a.clone(), 181_000).expect("the arm commits");
    let outcome = observe_check(&svc, bad_b.clone(), 241_000).expect("the offline commits");
    assert_eq!(
        outcome.commit.events,
        vec![AppendOutcome::Absorbed(InboxId("inbox-1".into()))],
        "the restored episode folds into the same persisted row"
    );
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.unread, 1, "the new offline reset the read flag");
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n2 offline episodes.",
        "the count carried across the restart"
    );
    observe_check(&svc, ClusterReach::Reached, 301_000).expect("the return commits");

    // The REPLAYED sample — the very same instant and reach — answers as
    // the engine's own replay: no new fact, no recount, no re-unread.
    let before = svc.snapshot(SNAP_NOW).expect("reads back");
    let replay = observe_check(&svc, ClusterReach::Reached, 301_000).expect("the replay commits");
    assert!(
        replay.commit.events.is_empty(),
        "a replayed sample emits nothing"
    );
    assert_eq!(
        replay.commit.epoch, 7,
        "only the observation checkpoint moved"
    );
    let after = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(after, before, "the replay changed no row");

    // The counter CONTINUED past the fold bound: the next genuinely new
    // offline is counted as the third episode of the same continued story.
    observe_check(&svc, bad_a, 361_000).expect("the arm commits");
    observe_check(&svc, bad_b, 421_000).expect("the offline commits");
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n3 offline episodes.",
        "the restored counter continued across the restart and replay"
    );
}

// ── 4: a caused gap check closes, and the historical context on the
//    offline row stays distinct from the gap row's own read state ───────

/// A long silent stretch closed by a caused actual check emits the typed
/// gap row (always read) AND the confirmed offline in one batch; the
/// service attaches the batch's actual closed gap to the NON-gap row —
/// its found-after story — while the gap row itself carries none and its
/// own read state stays its own forced-read fact. Marking everything read
/// never touches the story, only the non-gap row's flag.
#[test]
fn service_gap_check_attaches_the_story_and_read_states_stay_distinct() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };

    observe_check(&svc, ClusterReach::Reached, 1_000).expect("the baseline commits");
    observe_check(&svc, bad_a.clone(), 61_000).expect("the arm commits");

    // The pause: 4× cadence of silence, then one caused actual check that
    // is ALSO the second distinct bad — one batch, gap and offline.
    let sampled = sample(bad_b.clone(), 301_000);
    let outcome = svc
        .observe(
            TARGET,
            ObserveInput {
                sampled: &sampled,
                effective_cadence_ms: CADENCE,
                found_at: 301_000,
                mode: engine::ObservationMode::ActualCheck {
                    effective_cadence_ms: CADENCE,
                },
                cause: gaps::CapturedCause::capture_lock_pause(Some(true)),
                last_contact: Some(301_000),
            },
        )
        .expect("the caused check commits");
    assert_eq!(
        outcome.commit.events,
        vec![
            AppendOutcome::Inserted(InboxId("inbox-1".into())),
            AppendOutcome::Inserted(InboxId("inbox-2".into())),
        ],
        "the offline row then the gap row, one batch"
    );

    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.items.len(), 2);
    assert_eq!(snap.unread, 1, "only the offline row is unread");
    // Newest sequence first: the gap row, then the offline row.
    let gap = &snap.items[0];
    let offline = &snap.items[1];
    assert_eq!(gap.kind, InboxKind::Gap);
    assert!(gap.read, "a gap row is never created unread");
    assert!(
        gap.after_gap.is_none(),
        "the gap row carries no found-after context"
    );
    assert!(
        gap.title.contains("AppRafter was locked"),
        "the captured cause's words: {}",
        gap.title
    );
    assert_eq!(offline.kind, InboxKind::Offline);
    assert!(!offline.read, "the offline row stays unread");
    assert_eq!(
        offline.body, "the cluster API refused access\nfound after AppRafter was locked",
        "the batch's actual closed gap rides the non-gap row"
    );
    let story = offline.after_gap.expect("the historical gap rides");
    assert_eq!(
        (story.from, story.to),
        (61_000, 301_000),
        "the exact persisted check bounds"
    );

    // Marking everything read moves only the non-gap row's flag; the
    // story and the gap row's own forced read state stay as they were.
    svc.mark_all_read(400_000).expect("the mark answers");
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.unread, 0);
    assert!(snap.items[1].read, "the offline row is now read");
    assert_eq!(
        snap.items[1].body, "the cluster API refused access\nfound after AppRafter was locked",
        "the read state and the historical story are independent"
    );
    assert!(snap.items[0].read, "the gap row stays read");
}

// ── 5: a held service refuses the second as Busy; drop lets reacquire ──

/// One open holds the writer lock: a second service on the same data
/// directory answers the typed busy state, distinct from the privacy/path
/// refusal a hostile notifier child produces; dropping the holder lets a
/// fresh service reacquire and work.
#[test]
fn service_second_open_is_busy_and_drop_reacquires() {
    let dir = owned_root();
    let first = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the first opens");
    let second = match NotifierService::open(dir.path(), key_of(&KEY_A)) {
        Err(err) => err,
        Ok(_) => panic!("a second open on one root is busy"),
    };
    assert!(
        matches!(second, ServiceError::Lock(LockError::Busy)),
        "busy is its own typed state: {second:?}"
    );

    // A hostile notifier child is the OTHER typed refusal, never busy.
    let hostile = owned_root();
    std::fs::write(hostile.path().join("notifier"), b"a plain file")
        .expect("the hostile fixture child");
    let refused = match NotifierService::open(hostile.path(), key_of(&KEY_A)) {
        Err(err) => err,
        Ok(_) => panic!("the hostile notifier child refuses"),
    };
    assert!(
        matches!(refused, ServiceError::Lock(LockError::Refused(_))),
        "the path refusal stays its own unit: {refused:?}"
    );

    // Dropping the holder releases the lock; the fresh service works.
    drop(first);
    let third = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reacquired");
    third
        .mark_all_read(SNAP_NOW)
        .expect("the reacquired service works");
}

// ── 6: separated data directories and store keys isolate ───────────────

/// Two services on two data directories — different keys included — never
/// see each other's rows or toggles.
#[test]
fn service_separated_roots_and_store_keys_isolate() {
    let dir_a = owned_root();
    let dir_b = owned_root();
    let dir_c = owned_root();
    let a = NotifierService::open(dir_a.path(), key_of(&KEY_A)).expect("a opens");
    let b = NotifierService::open(dir_b.path(), key_of(&KEY_A)).expect("b opens");
    let c = NotifierService::open(dir_c.path(), key_of(&KEY_B)).expect("c opens");

    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };
    observe_check(&a, bad_a.clone(), 1_000).expect("the arm commits");
    observe_check(&a, bad_b, 61_000).expect("the offline commits");

    let snap_b = b.snapshot(SNAP_NOW).expect("b reads back");
    assert_eq!(snap_b.items.len(), 0, "b's file never saw a's row");
    assert!(b.observation(TARGET, CADENCE).expect("answers").is_none());
    let snap_c = c.snapshot(SNAP_NOW).expect("c reads back");
    assert_eq!(snap_c.items.len(), 0, "c's keyed file is a's other key");

    b.toggle_set("wi805-b", None, false)
        .expect("b's toggle lands");
    let prefs_a = a.toggle_snapshot();
    assert_eq!(
        prefs_a.availability(),
        ToggleAvailability::Missing,
        "a's toggle file was never created"
    );
    assert!(a.toggle_snapshot().enabled("wi805-b", None), "a stays on");
    assert!(!b.toggle_snapshot().enabled("wi805-b", None), "b is off");
    assert_eq!(
        c.toggle_snapshot().availability(),
        ToggleAvailability::Missing,
        "c's own keyed file stays its own"
    );
}

// ── 7: a failed observation write publishes, then the service reloads ──

/// The existing directory-sync seam fails an actual check's commit AFTER
/// the rename published the bytes: the typed error answers, the SAME
/// service (no reopen, no in-memory engine) reads the published state and
/// the minted epoch back, and the next attempt names that epoch and
/// commits — reloaded and rebased, never stale, never swallowed.
#[cfg(unix)]
#[test]
fn service_failed_observation_write_publishes_and_the_next_attempt_rebases() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };

    observe_check(&svc, bad_a.clone(), 1_000).expect("the arm commits");
    observe_check(&svc, bad_b.clone(), 61_000).expect("the offline commits");

    cli_core::fsutil::testing::fail_next_dir_sync();
    let err = observe_check(&svc, ClusterReach::Reached, 121_000)
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, ServiceError::Store(InboxError::Io(ErrorKind::Other))),
        "the typed helper error: {err:?}"
    );

    // The SAME service, no reopen: the published fold is exactly what is
    // on disk — no rollback, no lost row, no stale in-memory engine.
    let snap = svc.snapshot(SNAP_NOW).expect("the reload reads back");
    assert_eq!(snap.items.len(), 1, "the folded episode row is there");
    assert_eq!(
        snap.items[0].kind,
        InboxKind::BackOnline,
        "the published current state rode the fold"
    );
    assert_eq!(snap.unread, 1, "a recovery never re-unreads");
    let frame = saved(&svc);
    assert_eq!(frame.epoch, 3, "the published commit minted its epoch");

    // The next attempt rebases on the published frame and commits.
    let next = observe_check(&svc, bad_a, 181_000).expect("the next attempt commits");
    assert_eq!(next.commit.epoch, 4, "the caller names the published epoch");
}

// ── 8: a failed toggle rename publishes, then the snapshot reloads ─────

/// The same seam fails a toggle rename after publication: the typed error
/// answers and the very next snapshot reads the published rename — flag
/// and hint moved, old name gone — and a mutation then works coherently.
#[cfg(unix)]
#[test]
fn service_failed_toggle_rename_publishes_and_reloads_coherently() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    svc.toggle_set("wi805-t1", Some(7), true)
        .expect("the row lands");

    cli_core::fsutil::testing::fail_next_dir_sync();
    let err = svc
        .toggle_rename("wi805-t1", "wi805-t2")
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, ServiceError::Store(InboxError::Io(ErrorKind::Other))),
        "the typed helper error: {err:?}"
    );

    // The published rename is exactly what the next read sees.
    let snap = svc.toggle_snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(
        snap.enabled("wi805-t2", Some(7)),
        "the flag and hint moved to the new name"
    );
    assert!(
        snap.enabled("wi805-t1", None),
        "the old name is gone: no row, no off hint, the default-on answer"
    );

    // A mutation on the published state answers coherently.
    svc.toggle_set("wi805-t2", None, false)
        .expect("the next mutation works");
    assert!(!svc.toggle_snapshot().enabled("wi805-t2", None));
}

// ── 9: concurrent mark and observation serialize without lost writes ───

/// A read-flag mutation and a checkpoint-only provided view run on two
/// threads behind one barrier; whichever order the internal hold lets
/// them run in, BOTH effects land: the read flag the mark wrote AND the
/// epoch the view minted. A lost update would show exactly one.
#[test]
fn service_concurrent_mark_and_view_commit_land_both_writes() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };
    observe_check(&svc, bad_a.clone(), 1_000).expect("the arm commits");
    observe_check(&svc, bad_b, 61_000).expect("the offline commits");

    for round in 0..2u64 {
        let read = round == 0;
        let at = 121_000 + round * 60_000;
        let barrier = Barrier::new(2);
        std::thread::scope(|threads| {
            let barrier = &barrier;
            let marker = threads.spawn(|| {
                barrier.wait();
                svc.mark(&[InboxId("inbox-1".into())], read, at)
                    .expect("the mark answers");
            });
            let viewer = threads.spawn(|| {
                barrier.wait();
                observe_view(
                    &svc,
                    ClusterReach::Unauthorized {
                        error: plain_error(),
                    },
                    at,
                )
                .expect("the view commits");
            });
            marker.join().expect("the marker thread");
            viewer.join().expect("the viewer thread");
        });
        let snap = svc.snapshot(SNAP_NOW).expect("reads back");
        assert_eq!(
            snap.items[0].read, read,
            "the mark's write landed (round {round})"
        );
        let frame = saved(&svc);
        assert_eq!(
            frame.epoch,
            3 + round,
            "the view's checkpoint landed (round {round})"
        );
        assert_eq!(
            frame.checked_at,
            Some(61_000),
            "the view never moved the actual-check stamp"
        );
    }
}

// ── 10: missing files and the legacy version 1 frame keep the store ────

/// A fresh root is the empty store, no observation and the default-on
/// toggles; an installed legacy version 1 inbox frame reads empty through
/// the service with no saved observation, and the first commit upgrades
/// the very file to version 2 carrying the observation.
#[test]
fn service_missing_and_legacy_v1_files_keep_the_accepted_behavior() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    let snap = svc.snapshot(SNAP_NOW).expect("reads back");
    assert_eq!(snap.items.len(), 0, "a missing file is the empty store");
    assert!(svc.observation(TARGET, CADENCE).expect("answers").is_none());
    assert_eq!(
        svc.toggle_snapshot().availability(),
        ToggleAvailability::Missing,
        "the default-on state"
    );

    // The literal legacy frame, at the strict owner-only protection. (The
    // notifier child already exists: the service's own open made it.)
    let file = inbox_file(dir.path(), key_of(&KEY_A).hex());
    let legacy = format!(
        r#"{{"version":1,"storeKey":"{}","nextSequence":0,"entries":[]}}"#,
        key_of(&KEY_A).hex()
    );
    cli_core::fsutil::atomic_replace(&file, legacy.as_bytes(), ".inbox", None)
        .expect("the declared fixture is written");

    drop(svc);
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens over v1");
    let snap = svc.snapshot(SNAP_NOW).expect("the legacy frame reads back");
    assert_eq!(snap.items.len(), 0, "the legacy frame is strictly readable");
    assert!(
        svc.observation(TARGET, CADENCE).expect("answers").is_none(),
        "a version 1 file carries no observations"
    );

    // The first commit upgrades the SAME file to the combined frame.
    observe_check(&svc, ClusterReach::Reached, 1_000).expect("the check commits");
    let bytes = std::fs::read(&file).expect("the owned store file");
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    assert_eq!(oracle["version"], 2, "the file upgraded on the mutation");
    assert!(oracle["observations"].is_array(), "the combined frame");
    assert_eq!(saved(&svc).epoch, 1);
}

// ── 11: toggles persist across restart; corruption stays all-off ───────

/// An explicit preference persists across a real service restart; corrupt
/// file bytes answer the explicit unreadable all-off snapshot — never a
/// silent on — and a mutation refuses with the bytes untouched.
#[test]
fn service_toggles_persist_and_corruption_reads_all_off() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");
    svc.toggle_set("wi805-t1", Some(7), false)
        .expect("the preference lands");
    assert!(!svc.toggle_snapshot().enabled("wi805-t1", Some(7)));

    drop(svc);
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("reopens");
    assert!(
        !svc.toggle_snapshot().enabled("wi805-t1", Some(7)),
        "the preference persisted"
    );

    let file = toggles_file(dir.path(), key_of(&KEY_A).hex());
    let before = std::fs::read(&file).expect("the owned toggle file");
    cli_core::fsutil::atomic_replace(&file, b"wi805 corrupt bytes", ".targets", None)
        .expect("the hostile fixture is written");
    let snap = svc.toggle_snapshot();
    assert!(
        snap.settings_unreadable(),
        "corrupt bytes are the explicit all-off state"
    );
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding),
        "the coded cause"
    );
    assert!(!snap.enabled("wi805-t1", Some(7)), "everything off");

    let err = svc
        .toggle_set("wi805-t1", None, true)
        .expect_err("an unreadable file refuses mutations");
    assert!(
        matches!(err, ServiceError::Store(InboxError::InvalidEncoding)),
        "the coded refusal: {err:?}"
    );
    let after = std::fs::read(&file).expect("the owned toggle file");
    assert_ne!(
        before, after,
        "the hostile bytes stay (no repair), and no row was written"
    );
    assert_eq!(after, b"wi805 corrupt bytes", "the bytes stand unchanged");
}
/// The healthy fixture read with a declared plans section (WI-977's carry
/// inputs), through the real sampling seam.
#[cfg(unix)]
fn plan_sample(plans: Vec<PendingPlan>, at: u64) -> reader::SampledReport {
    let mut report = read_with(ClusterReach::Reached);
    report.plans = Section::Read {
        value: PendingPlans { plans },
    };
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(report),
    };
    reader::read_sampled(&mut scripted, &mut clock, TARGET)
        .expect("the scripted reader answers for its target")
}

/// One scripted plan with a complete B36 identity.
#[cfg(unix)]
fn plan(namespace: &str, name: &str, created: &str) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: Some("critical".to_string()),
        created: Some(created.to_string()),
    }
}

/// WI-977's failed-commit guard: a REFUSED durable commit can never emit.
/// The carried notice rides only the combined commit's Ok outcome, and a
/// failed durable commit answers the typed store error instead — no
/// notice exists to carry. The injected directory-sync failure (this
/// thread's next dir fsync: the rename has already published the bytes,
/// the durable-replace helper's own contract) refuses the commit that
/// carried two genuinely new plans; the retry over those published bytes
/// restores the frame, re-diffs the SAME plans against it, newly persists
/// nothing, and carries NO notice — the failed commit is never
/// re-emitted, speculatively or otherwise.
#[cfg(unix)]
#[test]
fn service_failed_durable_commit_cannot_emit_a_notice() {
    let dir = owned_root();
    let svc = NotifierService::open(dir.path(), key_of(&KEY_A)).expect("the service opens");

    // The silent baseline: the first comparable read's plan is an initial
    // marker — inbox-only, no notice.
    let baseline = observe_check(&svc, ClusterReach::Reached, 1_000).expect("the baseline commits");
    assert_eq!(baseline.commit.epoch, 1);
    assert!(
        baseline.approval_notice.is_none(),
        "the initial plan notifies nobody"
    );

    // The next actual check genuinely carries two NEW plans — and the
    // durable write itself is injected to fail.
    let plans = vec![
        plan("fixture", "plan-1", "2026-11-05T00:00:00Z"),
        plan("fixture", "plan-2", "2026-11-10T00:00:00Z"),
        plan("fixture", "plan-3", "2026-11-15T00:00:00Z"),
    ];
    let sampled = plan_sample(plans.clone(), 61_000);
    cli_core::fsutil::testing::fail_next_dir_sync();
    let refused = svc.observe(
        TARGET,
        ObserveInput {
            sampled: &sampled,
            effective_cadence_ms: CADENCE,
            found_at: 61_000,
            mode: engine::ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
            cause: None,
            last_contact: Some(61_000),
        },
    );
    assert!(
        matches!(refused, Err(ServiceError::Store(_))),
        "the failed durable commit answers the typed store error: {refused:?}"
    );

    // The retry over the published bytes: the restored frame already knows
    // every plan, so the commit newly persists nothing and carries nothing.
    let retried = svc
        .observe(
            TARGET,
            ObserveInput {
                sampled: &plan_sample(plans, 61_000),
                effective_cadence_ms: CADENCE,
                found_at: 61_000,
                mode: engine::ObservationMode::ActualCheck {
                    effective_cadence_ms: CADENCE,
                },
                cause: None,
                last_contact: Some(61_000),
            },
        )
        .expect("the retry commits");
    assert!(
        retried.approval_notice.is_none(),
        "a failed durable commit can never be re-emitted as a notice"
    );
    assert!(
        retried.commit.events.is_empty(),
        "no duplicate rows follow the failed commit"
    );
}
