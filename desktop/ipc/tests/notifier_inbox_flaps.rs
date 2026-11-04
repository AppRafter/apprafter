// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-797: the saved Inbox's bounded reach-flap folding, over ACTUAL
//! producers and the ACTUAL owned filesystem only. The accepted
//! [`notifier_record.rs`](self::record_harness) harness is mounted whole as
//! a PUBLIC child module (the G524 lesson) and the production leaves are
//! mounted through it exactly the way production wiring will: `inbox.rs`'s
//! children reach the notifier siblings (`record`, `gaps`, `identity`,
//! `items`) through `super::super`, which lands on this file's root
//! re-exports. Every test this file adds is named `flaps_*`, so the
//! harness's own `record_*` and pipeline tests ride along distinguishable.
//!
//! The owner policy under test (NOTE1216): the FIRST offline of an episode
//! persists IMMEDIATELY as one row anchored at its own stamp; later
//! same-target offline/back-online facts within the FIXED ten-minute
//! window fold into that one persisted row (offline: +1 episode, re-unread;
//! back-online: current state only, never re-unread); at the ten-minute
//! boundary the next offline starts a new row; an observation gap — a real
//! historical gap row — closes the target's episode so the first post-gap
//! offline starts a new row; a FOREIGN target's gap closes nothing; a
//! replayed identity (same full typed identity, and anything at or below
//! the row's absorbed occurrence bound) is a no-op duplicate — never a
//! recount, never a re-unread — across restarts and reloads; targets stay
//! isolated; and the private persisted aggregate is bounded and strictly
//! validated (zero counters, wrong bound, non-reach rows, unknown keys,
//! positional shapes all refuse) while WI-791 entries without the `flap`
//! key still load unchanged.
//!
//! Every stored event comes out of the real engine seams — the actual
//! reach tracker's offline/back-online counter and the all-thirteen
//! pipeline's gap row — never a hand-built business fact. The store files
//! live in per-test owned temp dirs; fixtures install at strict 0600
//! through the accepted durable helper and bytes are compared around every
//! refused call. No wall clock, live cluster, credential, host account or
//! system path is read, and no Cyrillic appears anywhere.

#[path = "notifier_record.rs"]
pub mod record_harness;

// The mounted leaves' `super::super` sibling routes land HERE, so this
// root re-exports exactly the modules the production tree would name.
pub use record_harness::identity;
pub use record_harness::items_pipeline::{gaps, items};
pub use record_harness::record;
// WI-803's observation leaf reaches the engine through the production
// `super::super::engine` route; this alias is that sibling's exact name.
pub use record_harness::items_pipeline::engine;

#[path = "../../src-tauri/src/notifier/inbox.rs"]
pub mod inbox;

use std::convert::Infallible;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{InboxId, InboxKind};
use items_pipeline::engine::{ObservationMode, TargetEngine};
use items_pipeline::gaps::{close_gap, CapturedCause};
use items_pipeline::inputs::project_reading;
use record::CapturedEvent;

use inbox::{AppendInput, AppendOutcome, InboxError, InboxStore, StoreKey};
use record_harness::items_pipeline;

/// The first target's declared name (the pipeline fixtures' own).
const TARGET_A: &str = "fixture-prod";
/// The second target's declared name: isolation territory.
const TARGET_B: &str = "fixture-stage";
/// The standard effective own cadence: 60 s.
const CADENCE: u64 = 60_000;
/// The declared base instant every store stamp is anchored at.
const NOW: u64 = 1_793_707_200_000;
/// The fixed folding window: ten minutes in milliseconds.
const WINDOW_MS: u64 = 10 * 60 * 1000;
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

/// The healthy fixture read for `target`, its reach overridden.
fn read_with(target: &str, reach: ClusterReach) -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = target.to_string();
    report.reach = reach;
    report
}

/// One full engine step over a declared read at the declared instant, for
/// exactly this target's own engine.
fn step(
    engine: &mut TargetEngine,
    target: &str,
    report: &apprafter_core::status::StatusReport,
    at: u64,
) -> Vec<items_pipeline::engine::EventDraft> {
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(report.clone()),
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

/// Real reach facts from the actual tracker for one target: alternating
/// confirmed Offline / BackOnline events whose occurrence counters make
/// every identity distinct (two distinct bads confirm an offline, a
/// reached read confirms the return; the cycle repeats). `warmup` runs
/// that many whole cycles FIRST and discards them, so a later batch's
/// facts carry occurrence counters beyond an earlier batch's.
fn flap_facts_for(target: &str, count: usize, warmup: usize) -> Vec<CapturedEvent> {
    let mut engine = TargetEngine::new(target, CADENCE).expect("a positive cadence");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };
    let mut at = 1_000;
    for _ in 0..warmup {
        for reach in [&bad_a, &bad_b] {
            step(&mut engine, target, &read_with(target, reach.clone()), at);
            at += CADENCE;
        }
        step(
            &mut engine,
            target,
            &read_with(target, ClusterReach::Reached),
            at,
        );
        at += CADENCE;
    }
    let mut facts: Vec<CapturedEvent> = Vec::new();
    while facts.len() < count {
        for reach in [&bad_a, &bad_b] {
            let drafts = step(&mut engine, target, &read_with(target, reach.clone()), at);
            assert!(
                drafts.iter().all(|d| d.kind() == InboxKind::Offline),
                "only reach facts on a bad read: {drafts:?}"
            );
            facts.extend(drafts.iter().map(CapturedEvent::capture));
            at += CADENCE;
        }
        let drafts = step(
            &mut engine,
            target,
            &read_with(target, ClusterReach::Reached),
            at,
        );
        assert!(
            drafts.iter().all(|d| d.kind() == InboxKind::BackOnline),
            "only the return fact on a reached read: {drafts:?}"
        );
        facts.extend(drafts.iter().map(CapturedEvent::capture));
        at += CADENCE;
    }
    facts.truncate(count);
    assert_eq!(facts.len(), count, "the declared count of real reach facts");
    facts
}

/// The real historical gap row of the pipeline (target A): the typed Gap
/// event an actual engine emits after a declared long silence.
fn pipeline_gap_event() -> CapturedEvent {
    let drafts = items_pipeline::pipeline();
    let gap = drafts
        .iter()
        .find(|d| d.kind() == InboxKind::Gap)
        .expect("the pipeline's gap draft");
    assert_eq!(
        identity::EventIdentity::of(gap).target(),
        TARGET_A,
        "the gap row answers for target A"
    );
    CapturedEvent::capture(gap)
}

/// The pipeline's plain approval event (a NON-reach row).
fn pipeline_approval_event() -> CapturedEvent {
    let drafts = items_pipeline::pipeline();
    let approval = drafts
        .iter()
        .find(|d| d.kind() == InboxKind::Approval)
        .expect("the pipeline's approval draft");
    CapturedEvent::capture(approval)
}

/// The declared healthy base for seeded scenarios: the healthy platform
/// stack with a quiet `Synced`, plans and apps known-empty, backups
/// enabled and working — every read's constant sections, so only the
/// seeded change emits.
fn seeded_base() -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = TARGET_A.to_string();
    report.reach = ClusterReach::Reached;
    report.platform = apprafter_core::status::Section::Read {
        value: Some(apprafter_core::platform::PlatformStackView {
            versions: apprafter_core::platform::Versions {
                current: Some("1.4.2".into()),
                target: Some("1.4.2".into()),
                available: Some("1.4.2".into()),
                last_upstream_check: None,
            },
            conditions: vec![apprafter_core::platform::ConditionView {
                type_: "Synced".into(),
                status: "True".into(),
                reason: "FixtureReason".into(),
                message: "quiet".into(),
                polarity: Some(apprafter_core::platform::ConditionPolarity::Positive),
                not_current: false,
                last_transition: Some("2026-01-01T00:00:00Z".into()),
            }],
            backups: apprafter_core::platform::BackupFacts {
                enabled: true,
                operator_reports: true,
                last_prune: None,
            },
        }),
    };
    report.apps = apprafter_core::status::Section::Read {
        value: apprafter_core::rollup::AppRollup {
            checked: 0,
            problems: Vec::new(),
            pinned: Vec::new(),
            naming_failed: false,
            window_hours: apprafter_core::rollup::PROBLEM_HORIZON_HOURS,
        },
    };
    report.backups = Some(apprafter_core::status::BackupsView {
        enabled: true,
        health: Some(apprafter_core::status::BackupHealth::Working {
            last_success: Some("2026-10-16T08:00:00Z".into()),
        }),
        retention: None,
    });
    report
}

/// One seeded scenario through the real engine: a silent baseline over
/// the declared healthy base, then the seeded changed read's drafts.
fn seeded_drafts(
    seed_report: impl FnOnce(&mut apprafter_core::status::StatusReport),
) -> Vec<items_pipeline::engine::EventDraft> {
    let mut engine = TargetEngine::new(TARGET_A, CADENCE).expect("a positive cadence");
    let base = seeded_base();
    let silent = step(&mut engine, TARGET_A, &base, 1_000);
    assert!(
        silent.is_empty(),
        "the first reached read baselines silently"
    );
    let mut changed = base;
    seed_report(&mut changed);
    step(&mut engine, TARGET_A, &changed, 61_000)
}

/// Real degraded producer events with distinct held occurrence marks, one
/// per declared index through the actual engine: the bulk NON-reach rows
/// the cap regression pressures with (a fresh identity per index — never
/// a reach fact, so nothing folds under WI-797).
fn degraded_facts(from: usize, count: usize) -> Vec<CapturedEvent> {
    (from..from + count)
        .map(|index| {
            let since = format!(
                "2026-10-16T{:02}:{:02}:{:02}Z",
                10 + index / 3600,
                (index / 60) % 60,
                index % 60
            );
            let drafts = seeded_drafts(|report| {
                report.apps = apprafter_core::status::Section::Read {
                    value: apprafter_core::rollup::AppRollup {
                        checked: 1,
                        problems: vec![apprafter_core::rollup::ProblemApp {
                            namespace: Some("shop".into()),
                            name: Some(format!("shop-{index}")),
                            registration: None,
                            held: Some(apprafter_core::rollup::HeldReconcile {
                                reason: "ProgressDeadlineExceeded".into(),
                                message: format!("rollout stuck {index}"),
                                since: Some(since.clone()),
                            }),
                            newest: None,
                            ledger_count: 0,
                        }],
                        pinned: Vec::new(),
                        naming_failed: false,
                        window_hours: apprafter_core::rollup::PROBLEM_HORIZON_HOURS,
                    },
                };
            });
            assert_eq!(drafts.len(), 1, "one seeded degraded draft per scenario");
            assert_eq!(drafts[0].kind(), InboxKind::Degraded, "the seeded family");
            CapturedEvent::capture(&drafts[0])
        })
        .collect()
}

// ── Store fixtures ──────────────────────────────────────────────────────

/// A validated store key from the declared bytes.
fn key_of(bytes: &[u8; 16]) -> StoreKey {
    StoreKey::from_bytes(bytes).expect("a declared ASCII lower-hex key")
}

/// An owned fixture root, made through the existing owner-only helper.
fn owned_root() -> cli_core::owner_only::TempDir {
    cli_core::owner_only::temp_dir("apprafter-wi797-").expect("an owned fixture root")
}

/// The store file's exact path for the key (the documented layout).
fn file_of(root: &std::path::Path, hex: &str) -> std::path::PathBuf {
    root.join("notifier").join(format!("inbox-{hex}.json"))
}

/// The store file's bytes, read test-side.
fn file_bytes(root: &std::path::Path, hex: &str) -> Vec<u8> {
    std::fs::read(file_of(root, hex)).expect("the owned store file exists")
}

/// Installs a declared fixture file at strict owner-only protection
/// through the accepted durable helper, returning the exact bytes.
fn install_fixture(root: &std::path::Path, hex: &str, fixture: &str) -> Vec<u8> {
    let path = file_of(root, hex);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the owned notifier folder");
    }
    cli_core::fsutil::atomic_replace(&path, fixture.as_bytes(), ".inbox", None)
        .expect("the declared fixture is written");
    fixture.as_bytes().to_vec()
}

/// Appends one captured event alone at `now`.
fn append_one(
    store: &InboxStore,
    event: &CapturedEvent,
    now: u64,
) -> Result<AppendOutcome, InboxError> {
    store.append(
        AppendInput {
            event,
            after_gap: None,
            registration: None,
        },
        now,
    )
}

/// Appends captured events as a plain batch at `now`.
fn append_all(
    store: &InboxStore,
    events: &[CapturedEvent],
    now: u64,
) -> Result<Vec<AppendOutcome>, InboxError> {
    let inputs: Vec<AppendInput> = events
        .iter()
        .map(|event| AppendInput {
            event,
            after_gap: None,
            registration: None,
        })
        .collect();
    store.append_batch(&inputs, now)
}

// ── 1: the initial offline persists immediately, plain words ───────────

/// The first offline fact persists IMMEDIATELY as its own unread row —
/// nothing waits for a recovery — and a lone offline (one episode, never
/// recovered, not yet folded) renders exactly the plain words it always
/// had, with its bounded aggregate on the private file.
#[test]
fn flaps_first_offline_persists_immediately_with_plain_words() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let offline = &flap_facts_for(TARGET_A, 1, 0)[0];
    let outcome = append_one(&store, offline, NOW).expect("the opening offline lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));

    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(snap.items.len(), 1, "the initial offline shows immediately");
    assert_eq!(snap.unread, 1, "a new non-gap row is unread");
    let row = &snap.items[0];
    assert_eq!(row.id, InboxId("inbox-1".into()));
    assert_eq!(row.kind, InboxKind::Offline);
    assert_eq!(row.at, NOW, "the row carries its own append stamp");
    assert_eq!(row.title, format!("{TARGET_A} became unreachable"));
    assert_eq!(
        row.body, "the cluster API refused access",
        "a lone offline keeps the exact plain words: no count line yet"
    );

    // The private file: one entry, the bounded aggregate on it.
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    assert_eq!(entries.len(), 1);
    let entry: serde_json::Value =
        serde_json::from_str(entries[0].as_str().expect("ORIGINAL entry text"))
            .expect("the oracle parses");
    assert_eq!(
        entry["flap"],
        serde_json::json!({
            "episodeCount": 1,
            "firstAt": NOW,
            "minOccurrences": 1,
            "maxOccurrences": 1,
            "open": true,
        }),
        "the opening offline's aggregate: {entry:#?}"
    );

    // A fresh store over the same owned bytes answers identically.
    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded.snapshot(NOW).expect("the reload reads back"),
        snap,
        "the initial offline persists whole"
    );
}

// ── 2: two-plus flaps fold into one persisted row ──────────────────────

/// A same-target offline / back-online / offline / back-online cycle all
/// inside the ten-minute window stays ONE persisted row: the offline
/// episodes counted, the current state's own words on the row, the row's
/// stamp moved to the latest fold, and the whole aggregate persisted.
#[test]
fn flaps_two_flaps_one_persisted_row_count_and_current_state() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 4, 0); // [off1, on2, off3, on4]
    let outcome = append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    for (index, (event, at)) in facts[1..]
        .iter()
        .zip([NOW + 60_000, NOW + 120_000, NOW + 180_000])
        .enumerate()
    {
        let outcome = append_one(&store, event, at).expect("the fold lands");
        assert_eq!(
            outcome,
            AppendOutcome::Absorbed(InboxId("inbox-1".into())),
            "fold {index} carried the same persisted row"
        );
    }

    let snap = store.snapshot(NOW + 180_000).expect("the store reads back");
    assert_eq!(snap.items.len(), 1, "ONE persisted row for the episode");
    assert_eq!(
        snap.unread, 1,
        "the new offline re-unread; recovery left it"
    );
    let row = &snap.items[0];
    assert_eq!(row.id, InboxId("inbox-1".into()), "no new id anywhere");
    assert_eq!(
        row.kind,
        InboxKind::BackOnline,
        "the row speaks the CURRENT state"
    );
    assert_eq!(row.at, NOW + 180_000, "the stamp followed the latest fold");
    assert_eq!(
        row.body, "2 offline episodes.",
        "the recovery's empty body makes the count line the whole body"
    );

    // The private file: one entry, the fold's aggregate, the CURRENT
    // state's event text.
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    assert_eq!(entries.len(), 1, "ONE persisted entry");
    let entry: serde_json::Value =
        serde_json::from_str(entries[0].as_str().expect("ORIGINAL entry text"))
            .expect("the oracle parses");
    assert_eq!(
        entry["flap"],
        serde_json::json!({
            "episodeCount": 2,
            "firstAt": NOW,
            "minOccurrences": 1,
            "maxOccurrences": 4,
            "open": true,
        }),
        "the folded aggregate: {entry:#?}"
    );
    let event: serde_json::Value =
        serde_json::from_str(entry["event"].as_str().expect("the event text"))
            .expect("the oracle parses the record");
    assert_eq!(
        event["kind"], "back_online",
        "the row stores the CURRENT state's own event"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 180_000)
            .expect("the reload reads back"),
        snap,
        "the folded row persists whole"
    );
}

// ── 3: a new offline resets the read flag even when read ───────────────

/// A read episode row re-unreads EXACTLY when a new offline folds in; the
/// recovery itself never re-unreads (and never marks read), and the count
/// line joins the non-empty offline body as its own line.
#[test]
fn flaps_new_offline_resets_read_and_counts() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 4, 0); // [off1, on2, off3, on4]
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");

    store
        .mark(&[InboxId("inbox-1".into())], true, NOW + 60_000)
        .expect("the episode row marks read");
    let snap = store.snapshot(NOW + 60_000).expect("reads back");
    assert_eq!(snap.unread, 0, "the read recovery row");
    assert_eq!(
        snap.items[0].body, "1 offline episode.",
        "a recovered single episode still tells the count"
    );

    // The new offline episode: re-unread, counted, state back to offline.
    let outcome = append_one(&store, &facts[2], NOW + 120_000).expect("the fold lands");
    assert_eq!(outcome, AppendOutcome::Absorbed(InboxId("inbox-1".into())));
    let snap = store.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(
        snap.unread, 1,
        "the new offline episode reset the read flag"
    );
    assert_eq!(snap.items[0].kind, InboxKind::Offline, "the current state");
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n2 offline episodes.",
        "the count line joins the offline's own body as its own line"
    );

    // The recovery that follows does NOT re-unread — but it does not mark
    // the row read either; the user's unread state survives it untouched.
    append_one(&store, &facts[3], NOW + 180_000).expect("the recovery folds");
    let snap = store.snapshot(NOW + 180_000).expect("reads back");
    assert_eq!(snap.unread, 1, "the recovery left the unread state alone");

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 180_000)
            .expect("the reload reads back"),
        snap,
        "the re-unread fold persists"
    );
}

// ── 4: the ten-minute boundary ─────────────────────────────────────────

/// Inside the window the offline folds; at EXACTLY ten minutes since the
/// anchor the episode no longer matches and the next offline starts a new
/// row — the boundary belongs to the new row.
#[test]
fn flaps_ten_minute_boundary_starts_a_new_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0);
    // [off1, on2, off3, on4, off5]: the three OFFLINE facts carry the
    // occurrence counters 1, 3 and 5.
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    let outcome = append_one(&store, &facts[2], NOW + WINDOW_MS - 1).expect("the fold lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        "one millisecond inside the window still folds"
    );
    let outcome = append_one(&store, &facts[4], NOW + WINDOW_MS).expect("the boundary lands");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "at the boundary a NEW row starts"
    );

    let snap = store.snapshot(NOW + WINDOW_MS).expect("reads back");
    assert_eq!(snap.items.len(), 2, "two persisted episode rows");
    assert_eq!(snap.unread, 2);
    let new_row = &snap.items[0];
    assert_eq!(new_row.id, InboxId("inbox-2".into()));
    assert_eq!(
        new_row.body, "the cluster API refused access",
        "the boundary row is a lone offline: plain words, no count line"
    );
    let old_row = &snap.items[1];
    assert_eq!(old_row.id, InboxId("inbox-1".into()));
    assert_eq!(
        old_row.body, "the cluster API refused access\n2 offline episodes.",
        "the anchor row kept its counted fold"
    );

    // The aggregates on disk: two anchors, two bounds.
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    let aggregate_of = |sequence: u64| -> serde_json::Value {
        let text = entries
            .iter()
            .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
            .find(|text| text.contains(&format!("\"sequence\":{sequence}")))
            .expect("the row's entry text");
        let parsed: serde_json::Value = serde_json::from_str(text).expect("the oracle parses");
        parsed["flap"].clone()
    };
    assert_eq!(
        aggregate_of(1),
        serde_json::json!({
            "episodeCount": 2,
            "firstAt": NOW,
            "minOccurrences": 1,
            "maxOccurrences": 3,
            "open": true,
        }),
        "the anchor row's aggregate"
    );
    assert_eq!(
        aggregate_of(2),
        serde_json::json!({
            "episodeCount": 1,
            "firstAt": NOW + WINDOW_MS,
            "minOccurrences": 5,
            "maxOccurrences": 5,
            "open": true,
        }),
        "the boundary row is its own episode, anchored at its own stamp"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + WINDOW_MS)
            .expect("the reload reads back"),
        snap,
        "both episode rows persist"
    );
}

// ── 5: target isolation ────────────────────────────────────────────────

/// Two targets flap independently in ONE store: no fold ever crosses a
/// target, and each row counts only its own target's episodes.
#[test]
fn flaps_targets_stay_isolated() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts_a = flap_facts_for(TARGET_A, 2, 0); // [offA1, onA2]
    let facts_b = flap_facts_for(TARGET_B, 2, 0); // [offB1, onB2]
    assert_eq!(
        append_one(&store, &facts_a[0], NOW).expect("A lands"),
        AppendOutcome::Inserted(InboxId("inbox-1".into()))
    );
    assert_eq!(
        append_one(&store, &facts_b[0], NOW + 1_000).expect("B lands"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    assert_eq!(
        append_one(&store, &facts_a[1], NOW + 2_000).expect("A folds"),
        AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        "A's recovery folds into A's row only"
    );
    assert_eq!(
        append_one(&store, &facts_b[1], NOW + 3_000).expect("B folds"),
        AppendOutcome::Absorbed(InboxId("inbox-2".into())),
        "B's recovery folds into B's row only"
    );

    let snap = store.snapshot(NOW + 3_000).expect("reads back");
    assert_eq!(snap.items.len(), 2, "one row per target");
    assert_eq!(snap.unread, 2);
    for row in &snap.items {
        assert_eq!(row.body, "1 offline episode.", "one episode each");
        match row.target.as_str() {
            TARGET_A => assert_eq!(row.id, InboxId("inbox-1".into())),
            TARGET_B => assert_eq!(row.id, InboxId("inbox-2".into())),
            other => panic!("a foreign target appeared: {other}"),
        }
    }

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 3_000)
            .expect("the reload reads back"),
        snap,
        "the isolated rows persist"
    );
}

// ── 6: replayed identities never recount or re-unread ──────────────────

/// Replaying an absorbed identity — before and after an owned-file
/// restart — answers a plain duplicate: no episode recount, no re-unread,
/// no state change, and not one byte rewritten.
#[test]
fn flaps_replayed_identity_never_recounts_or_reunread() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 2, 0); // [off1, on2]
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");
    store
        .mark(&[InboxId("inbox-1".into())], true, NOW + 60_000)
        .expect("the row marks read");
    let before = store.snapshot(NOW + 60_000).expect("reads back");
    assert_eq!(before.unread, 0);
    let bytes_before = file_bytes(dir.path(), key.hex());

    // Both episode identities replay: duplicates, and nothing changes.
    assert_eq!(
        append_one(&store, &facts[0], NOW + 120_000).expect("the anchor replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "the anchor's full identity dedupes"
    );
    assert_eq!(
        append_one(&store, &facts[1], NOW + 120_000).expect("the recovery replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "the absorbed identity is at or below the row's bound: a duplicate"
    );
    let after = store.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(after, before, "no recount, no re-unread, no state change");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        bytes_before,
        "a pure replay writes nothing"
    );

    // The same answer across an owned-file restart.
    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        append_one(&reloaded, &facts[0], NOW + 180_000).expect("the replay answers"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into()))
    );
    assert_eq!(
        append_one(&reloaded, &facts[1], NOW + 180_000).expect("the replay answers"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into()))
    );
    assert_eq!(
        reloaded.snapshot(NOW + 180_000).expect("reads back"),
        before,
        "the restart changed nothing"
    );
}

// ── 6b: retained-row replay beyond the open window ─────────────────────

/// Replaying an event an episode ALREADY absorbed stays a no-op duplicate
/// even when that episode's window has expired: never a fresh row, never
/// a recount, never a re-unread, not one byte rewritten. A genuinely fresh
/// fact (occurrence beyond every retained bound) still opens its own row.
#[test]
fn flaps_replayed_absorbed_identity_after_window_stays_a_duplicate() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0);
    // [off1, on2, off3, on4, off5]: the row absorbs off1, on2, off3, on4
    // and ends up storing ONLY the last folded event's identity.
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");
    append_one(&store, &facts[2], NOW + 120_000).expect("the second offline folds");
    append_one(&store, &facts[3], NOW + 180_000).expect("the second recovery folds");
    store
        .mark(&[InboxId("inbox-1".into())], true, NOW + 180_000)
        .expect("the row marks read");
    let before = store.snapshot(NOW + 180_000).expect("reads back");
    assert_eq!(before.items.len(), 1);
    assert_eq!(before.unread, 0);
    let bytes_before = file_bytes(dir.path(), key.hex());

    // The window is long expired: the absorbed identities off1 and off3
    // are nowhere in the row's stored event, yet they were absorbed.
    assert_eq!(
        append_one(&store, &facts[0], NOW + WINDOW_MS).expect("off1 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "an absorbed identity replays as a duplicate after the window"
    );
    assert_eq!(
        append_one(&store, &facts[2], NOW + WINDOW_MS + 1).expect("off3 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "every absorbed identity replays as a duplicate after the window"
    );
    let after = store.snapshot(NOW + WINDOW_MS + 1).expect("reads back");
    assert_eq!(after, before, "no row, no count, no read-state change");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        bytes_before,
        "a pure replay writes nothing"
    );

    // A genuinely fresh fact still opens its own row.
    assert_eq!(
        append_one(&store, &facts[4], NOW + WINDOW_MS + 2).expect("the fresh offline lands"),
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "an occurrence beyond every retained bound is a new episode"
    );
    let snap = store.snapshot(NOW + WINDOW_MS + 2).expect("reads back");
    assert_eq!(
        snap.items.len(),
        2,
        "the replay added nothing; the fresh fact did"
    );
    assert_eq!(snap.unread, 1, "only the fresh row is unread");
}

/// Replaying an absorbed identity after an observation gap closed the
/// episode stays a no-op duplicate: the gap split future folding, not the
/// past absorption; a fresh post-gap offline still opens a new row.
#[test]
fn flaps_replayed_absorbed_identity_after_gap_stays_a_duplicate() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0); // offlines at 0, 2, 4
    let gap = pipeline_gap_event();
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[2], NOW + 60_000).expect("the second offline folds");
    append_one(&store, &gap, NOW + 120_000).expect("the gap row lands and closes");
    let before = store.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(before.items.len(), 2);
    let bytes_before = file_bytes(dir.path(), key.hex());

    assert_eq!(
        append_one(&store, &facts[0], NOW + 180_000).expect("off1 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "an absorbed identity replays as a duplicate after the gap"
    );
    assert_eq!(
        append_one(&store, &facts[2], NOW + 180_001).expect("off3 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "every absorbed identity replays as a duplicate after the gap"
    );
    assert_eq!(
        store.snapshot(NOW + 180_001).expect("reads back"),
        before,
        "the replays changed nothing"
    );
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        bytes_before,
        "a pure replay writes nothing"
    );

    // A fresh post-gap offline still starts its own row.
    assert_eq!(
        append_one(&store, &facts[4], NOW + 180_002).expect("the fresh offline lands"),
        AppendOutcome::Inserted(InboxId("inbox-3".into())),
        "the first post-gap offline starts a new row"
    );
    let snap = store.snapshot(NOW + 180_002).expect("reads back");
    assert_eq!(snap.items.len(), 3, "row A, the gap row, the fresh row");
}

/// A replay belongs to the OLDEST retained episode whose absorbed bound
/// covers it — the row that actually absorbed it — even while a newer
/// group is open, and stays a duplicate once that newer group has expired
/// too; a fresh occurrence still folds into the open newer group.
#[test]
fn flaps_replayed_absorbed_identity_names_its_own_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0);
    // Row A (inbox-1): absorbs off1, on2 and stores on2's identity, max 2.
    append_one(&store, &facts[0], NOW).expect("A opens");
    append_one(&store, &facts[1], NOW + 60_000).expect("A folds");
    // Row B (inbox-2): a boundary offline opens a newer group at +10min.
    assert_eq!(
        append_one(&store, &facts[2], NOW + WINDOW_MS).expect("B opens"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    assert_eq!(
        append_one(&store, &facts[3], NOW + WINDOW_MS + 60_000).expect("B folds"),
        AppendOutcome::Absorbed(InboxId("inbox-2".into()))
    );

    // Inside B's open window, off1 still replays as ROW A's duplicate —
    // the row that absorbed it — not as B's bookkeeping.
    assert_eq!(
        append_one(&store, &facts[0], NOW + WINDOW_MS + 120_000).expect("off1 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "a replay names the row that absorbed it, not the newer group"
    );
    // And off3 — absorbed by B, superseded on B's stored event — names B.
    assert_eq!(
        append_one(&store, &facts[2], NOW + WINDOW_MS + 120_001).expect("off3 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-2".into())),
        "a replay of B's own absorbed identity names B"
    );

    // A fresh occurrence beyond every retained bound still folds into the
    // open newer group.
    assert_eq!(
        append_one(&store, &facts[4], NOW + WINDOW_MS + 120_002).expect("off5 lands"),
        AppendOutcome::Absorbed(InboxId("inbox-2".into())),
        "an occurrence beyond every retained bound folds into the open episode"
    );

    // Once B's window has expired too, the replay STILL stays a duplicate.
    assert_eq!(
        append_one(&store, &facts[0], NOW + 2 * WINDOW_MS).expect("off1 replays again"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "no retained row, old or new, ever absorbs the same identity twice"
    );
    let snap = store.snapshot(NOW + 2 * WINDOW_MS).expect("reads back");
    assert_eq!(snap.items.len(), 2, "exactly the two episode rows");
}

// ── 6c: a replayed found-after input has no gap effects ────────────────

/// Replaying the ORIGINAL post-gap offline AppendInput — found-after
/// context included — after a recovery folded over it and the store file
/// restarted is a byte-identical no-op: Duplicate of the original row,
/// no new row, no re-closure of the episode, not one byte rewritten.
#[test]
fn flaps_replayed_postgap_input_is_a_byte_identical_noop() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 3, 0); // [off1, on2, off3]
    let gap = close_gap(
        TARGET_A,
        Some(NOW - 4 * CADENCE),
        NOW,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        NOW,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");

    // The original post-gap input: the offline fact carries the context.
    let original = store
        .append(
            AppendInput {
                event: &facts[0],
                after_gap: Some(&gap),
                registration: None,
            },
            NOW,
        )
        .expect("the original post-gap offline lands");
    assert_eq!(original, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    append_one(&store, &facts[1], NOW + 30_000).expect("the recovery folds over it");

    // The ACTUAL restart: drop the handle, reopen the same owned file.
    drop(store);
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let before = reopened.snapshot(NOW + 30_000).expect("reads back");
    assert_eq!(before.items.len(), 1);
    let bytes_before = file_bytes(dir.path(), key.hex());

    // The ORIGINAL input replays: the row stores the recovery's identity
    // now, so the known map alone cannot answer — the absorbed interval
    // must, BEFORE any gap effect.
    let outcome = reopened
        .append(
            AppendInput {
                event: &facts[0],
                after_gap: Some(&gap),
                registration: None,
            },
            NOW + 60_000,
        )
        .expect("the replay answers");
    assert_eq!(
        outcome,
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "the replayed post-gap input is the original row's duplicate"
    );
    assert_eq!(
        reopened.snapshot(NOW + 60_000).expect("reads back"),
        before,
        "no row, no read state, no closure changed"
    );
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        bytes_before,
        "the replay wrote nothing"
    );

    // No new gap effects: the episode stayed OPEN, so a fresh offline
    // still folds into it.
    let outcome = append_one(&reopened, &facts[2], NOW + 90_000).expect("off3 lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        "the replay did not close the episode"
    );
    let snap = reopened.snapshot(NOW + 90_000).expect("reads back");
    assert_eq!(snap.items.len(), 1);
    assert_eq!(snap.unread, 1);
}

// ── 6c-bis: a departed episode's post-gap replay has no gap effects ────

/// The ORIGINAL post-gap AppendInput replayed after its episode DEPARTED
/// (retention expiry) while a newer episode B is open: the historical
/// re-entry skips every gap effect — B stays open and untouched — the
/// re-entry inserts its own plain row with its own context riding, an
/// exact repeat dedupes to it, and only a genuinely fresh counter folds
/// into the still-open B.
#[test]
fn flaps_replayed_postgap_input_after_departure_leaves_b_open() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0); // [off1, on2, off3, on4, off5]
    let gap = close_gap(
        TARGET_A,
        Some(NOW - 4 * CADENCE),
        NOW,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        NOW,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");

    // The original post-gap offline opens row A; the recovery folds over
    // it; B opens thirty days later; B marks read.
    let original = store
        .append(
            AppendInput {
                event: &facts[0],
                after_gap: Some(&gap),
                registration: None,
            },
            NOW,
        )
        .expect("the original post-gap offline lands");
    assert_eq!(original, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds over it");
    assert_eq!(
        append_one(&store, &facts[2], NOW + THIRTY_DAYS).expect("B opens"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    store
        .mark(&[InboxId("inbox-2".into())], true, NOW + THIRTY_DAYS)
        .expect("B marks read");

    // Retention expires row A (age at exactly the duration from its last
    // fold); B survives.
    let now = NOW + 60_000 + THIRTY_DAYS;
    let snap = store.snapshot(now).expect("the expiry read answers");
    assert_eq!(snap.items.len(), 1, "row A departed; row B retained");
    assert_eq!(snap.items[0].id, InboxId("inbox-2".into()));
    let b_before = snap.items[0].clone();

    // The ORIGINAL input replays: a historical re-entry — the gap side
    // effects must NOT run.
    let outcome = store
        .append(
            AppendInput {
                event: &facts[0],
                after_gap: Some(&gap),
                registration: None,
            },
            now + 1_000,
        )
        .expect("the replay lands");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-3".into())),
        "the historical re-entry inserts its own standalone row"
    );

    // B is untouched AND STILL OPEN; the re-entry is a plain row whose
    // own found-after context rides.
    let snap = store.snapshot(now + 1_000).expect("reads back");
    assert_eq!(snap.items.len(), 2);
    let b = &snap.items[1];
    assert_eq!(b, &b_before, "B did not move, regroup or re-unread");
    let reentry = &snap.items[0];
    assert_eq!(reentry.kind, InboxKind::Offline);
    assert!(
        reentry.body.contains("found after"),
        "the re-entry's own context rides its plain row: {}",
        reentry.body
    );
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    let entry_fields = |sequence: u64| -> serde_json::Value {
        let text = entries
            .iter()
            .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
            .find(|text| text.contains(&format!("\"sequence\":{sequence}")))
            .expect("the row's entry text");
        serde_json::from_str(text).expect("the oracle parses")
    };
    assert_eq!(
        entry_fields(2)["flap"]["open"],
        true,
        "the replay did not close B"
    );
    assert_eq!(entry_fields(3)["flap"], serde_json::Value::Null);
    let reentry_after_gap = entry_fields(3)["afterGap"]
        .as_str()
        .map(|text| serde_json::from_str::<serde_json::Value>(text).expect("the oracle parses"))
        .expect("the re-entry stores its own historical context");
    assert!(
        reentry_after_gap.is_object(),
        "the re-entry stores its own historical context: {reentry_after_gap:#?}"
    );

    // An exact repeat dedupes to the standalone row, still no gap effects.
    assert_eq!(
        store
            .append(
                AppendInput {
                    event: &facts[0],
                    after_gap: Some(&gap),
                    registration: None,
                },
                now + 2_000,
            )
            .expect("the repeat answers"),
        AppendOutcome::Duplicate(InboxId("inbox-3".into()))
    );
    assert_eq!(entry_fields(2)["flap"]["open"], true, "B still open");

    // Only a genuinely fresh counter folds into the still-open B.
    let outcome = append_one(&store, &facts[4], now + 3_000).expect("off5 lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-2".into())),
        "B stayed open, so the fresh offline folds into it"
    );
    let snap = store.snapshot(now + 3_000).expect("reads back");
    let b = snap
        .items
        .iter()
        .find(|item| item.id == InboxId("inbox-2".into()))
        .expect("B's row");
    assert_eq!(b.read, false, "the fresh offline re-unread B");
    let bytes_after = file_bytes(dir.path(), key.hex());
    let oracle_after: serde_json::Value =
        serde_json::from_slice(&bytes_after).expect("the test's independent oracle parses");
    let entries_after = oracle_after["entries"].as_array().expect("entry texts");
    let b_text = entries_after
        .iter()
        .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
        .find(|text| text.contains("\"sequence\":2"))
        .expect("B's entry text");
    let b_entry: serde_json::Value = serde_json::from_str(b_text).expect("the oracle parses");
    assert_eq!(
        b_entry["flap"],
        serde_json::json!({
            "episodeCount": 2,
            "firstAt": NOW + THIRTY_DAYS,
            "minOccurrences": 3,
            "maxOccurrences": 5,
            "open": true,
        }),
        "B's aggregate after the fresh fold — still open: {b_entry:#?}"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(now + 3_000)
            .expect("the reload reads back"),
        snap,
        "the standalone row and the folded episode persist"
    );
}

// ── 6d: a departed episode's identities re-enter standalone ────────────

/// Once an episode row has DEPARTED (retention expiry), its absorbed
/// identities re-enter as genuinely new facts: the surviving newer
/// episode must not claim them and must not mutate, re-unread or regroup
/// — each re-entry inserts its own STANDALONE historical row (plain, no
/// new open aggregate that would steal later fresh events into a stale
/// group), an exact re-entry dedupes to that row thereafter, and only a
/// genuinely fresher counter folds into the survivor.
#[test]
fn flaps_departed_episode_reentry_is_not_claimed_by_a_newer_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0);

    // Row A (inbox-1): absorbs off1, on2 — interval [1,2].
    append_one(&store, &facts[0], NOW).expect("A opens");
    append_one(&store, &facts[1], NOW + 60_000).expect("A folds");
    // Row B (inbox-2): opened thirty days later, interval [3,3]; row A is
    // one fold-stamp short of expiry here, so it survives this append.
    assert_eq!(
        append_one(&store, &facts[2], NOW + THIRTY_DAYS).expect("B opens"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    store
        .mark(&[InboxId("inbox-2".into())], true, NOW + THIRTY_DAYS)
        .expect("B marks read");

    // Retention now expires row A (age at exactly the duration from its
    // last fold) and persists the prune.
    let now = NOW + 60_000 + THIRTY_DAYS;
    let snap = store.snapshot(now).expect("the expiry read answers");
    assert_eq!(snap.items.len(), 1, "row A departed; row B retained");
    assert_eq!(snap.items[0].id, InboxId("inbox-2".into()));
    let b_before = snap.items[0].clone();
    assert!(b_before.read, "the premise: B is read");

    // The standalone recovery on2 re-enters: BELOW B's interval, so B
    // must not claim it as absorbed — it inserts its own standalone
    // historical row instead.
    let outcome = append_one(&store, &facts[1], now + 1_000).expect("on2 re-enters");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-3".into())),
        "a counter older than the surviving range is a standalone row"
    );
    // The expired row's offline identity re-enters the same way.
    let outcome = append_one(&store, &facts[0], now + 2_000).expect("off1 re-enters");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-4".into())),
        "a departed episode's offline re-enters standalone too"
    );

    // B is untouched: same id, contents, count, read flag, metadata.
    let snap = store.snapshot(now + 2_000).expect("reads back");
    assert_eq!(snap.items.len(), 3);
    assert_eq!(snap.unread, 2, "only the two standalone rows are unread");
    let b = &snap.items[2];
    assert_eq!(b, &b_before, "B did not move, regroup or re-unread");

    // The re-entries are standalone PLAIN rows: no aggregate, no overlay.
    let on2_row = &snap.items[1];
    assert_eq!(on2_row.id, InboxId("inbox-3".into()));
    assert_eq!(on2_row.kind, InboxKind::BackOnline);
    assert_eq!(
        on2_row.body, "",
        "a plain recovery row carries no fold words"
    );
    let off1_row = &snap.items[0];
    assert_eq!(off1_row.id, InboxId("inbox-4".into()));
    assert_eq!(off1_row.kind, InboxKind::Offline);
    assert_eq!(
        off1_row.body, "the cluster API refused access",
        "a plain historical offline carries no fold words"
    );

    // Exact re-entry dedupes to the standalone rows.
    assert_eq!(
        append_one(&store, &facts[1], now + 3_000).expect("on2 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-3".into()))
    );
    assert_eq!(
        append_one(&store, &facts[0], now + 3_001).expect("off1 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-4".into()))
    );

    // The re-entries carry no aggregate on the file; B's metadata is
    // exactly the surviving episode's.
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    let flap_of = |sequence: u64| -> serde_json::Value {
        let text = entries
            .iter()
            .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
            .find(|text| text.contains(&format!("\"sequence\":{sequence}")))
            .expect("the row's entry text");
        let parsed: serde_json::Value = serde_json::from_str(text).expect("the oracle parses");
        parsed["flap"].clone()
    };
    assert_eq!(
        flap_of(2),
        serde_json::json!({
            "episodeCount": 1,
            "firstAt": NOW + THIRTY_DAYS,
            "minOccurrences": 3,
            "maxOccurrences": 3,
            "open": true,
        }),
        "B's aggregate untouched by the re-entries"
    );
    assert_eq!(flap_of(3), serde_json::Value::Null, "on2 is a plain row");
    assert_eq!(flap_of(4), serde_json::Value::Null, "off1 is a plain row");

    // A genuinely fresher counter folds into the surviving episode — and
    // re-unreads it, exactly as a normal new offline would.
    let outcome = append_one(&store, &facts[4], now + 4_000).expect("off5 lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-2".into())),
        "a counter above the surviving range folds into B normally"
    );
    let snap = store.snapshot(now + 4_000).expect("reads back");
    assert_eq!(snap.items.len(), 3);
    let b = snap
        .items
        .iter()
        .find(|item| item.id == InboxId("inbox-2".into()))
        .expect("B's row");
    assert_eq!(
        b.body,
        "the cluster API refused access\n2 offline episodes."
    );
    assert_eq!(b.read, false, "the fresh offline re-unread B");

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(now + 4_000)
            .expect("the reload reads back"),
        snap,
        "the standalone rows and the folded episode persist"
    );
}

// ── 6e: the same re-entry rule for a CAP-EVICTED episode ───────────────

/// Cap eviction departs an episode the same way retention expiry does:
/// with A evicted and the newer B retained (and read), B must not claim
/// A's re-entering identities — they insert their own standalone rows,
/// exact re-entries dedupe, B is untouched, and a fresher counter folds
/// into B normally.
#[test]
fn flaps_cap_evicted_episode_reentry_is_not_claimed_by_a_newer_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 5, 0);

    // Nearly-full ordinary fill, then episode A, two ordinary soak rows
    // (marked read to take the cap evictions in A's and the re-entries'
    // place), then episode B beyond A's window. All of A, the soaks and B
    // mark read; the next mint departs A, and the soaks take every later
    // eviction so read B survives untouched.
    let fill = degraded_facts(0, 1998);
    append_all(&store, &fill, NOW).expect("the fill lands");
    assert_eq!(
        append_one(&store, &facts[0], NOW + 1_000).expect("A opens"),
        AppendOutcome::Inserted(InboxId("inbox-1999".into()))
    );
    assert_eq!(
        append_one(&store, &facts[1], NOW + 2_000).expect("A folds"),
        AppendOutcome::Absorbed(InboxId("inbox-1999".into()))
    );
    let soak1 = degraded_facts(1998, 1);
    append_one(&store, &soak1[0], NOW + 3_000).expect("the first soak lands");
    let soak2 = degraded_facts(1999, 1);
    append_one(&store, &soak2[0], NOW + 4_000).expect("the second soak lands");
    assert_eq!(
        append_one(&store, &facts[2], NOW + WINDOW_MS + 1_000).expect("B opens"),
        AppendOutcome::Inserted(InboxId("inbox-2002".into()))
    );

    // A, both soaks and B mark read; the pressure mint evicts A — the
    // lowest read stamp — while B and the soaks survive.
    store
        .mark(
            &[
                InboxId("inbox-1999".into()),
                InboxId("inbox-2000".into()),
                InboxId("inbox-2001".into()),
                InboxId("inbox-2002".into()),
            ],
            true,
            NOW + WINDOW_MS + 1_000,
        )
        .expect("A, both soaks and B mark read");
    let pressure = degraded_facts(2000, 1);
    append_one(&store, &pressure[0], NOW + WINDOW_MS + 2_000).expect("the pressure row lands");
    let snap = store.snapshot(NOW + WINDOW_MS + 2_000).expect("reads back");
    let ids: std::collections::BTreeSet<String> =
        snap.items.iter().map(|item| item.id.0.clone()).collect();
    assert!(
        !ids.contains("inbox-1999"),
        "the premise: A was cap-evicted"
    );
    assert!(ids.contains("inbox-2000"), "soak 1 survived");
    assert!(ids.contains("inbox-2001"), "soak 2 survived");
    assert!(ids.contains("inbox-2002"), "B survived, read");
    let b_before = snap
        .items
        .iter()
        .find(|item| item.id == InboxId("inbox-2002".into()))
        .expect("B's row")
        .clone();

    // A's absorbed recovery re-enters: B must not claim it — it inserts
    // its own standalone row (the first soak takes the eviction).
    assert_eq!(
        append_one(&store, &facts[1], NOW + WINDOW_MS + 3_000).expect("on2 re-enters"),
        AppendOutcome::Inserted(InboxId("inbox-2004".into())),
        "a counter older than the surviving range is a standalone row"
    );
    // And A's offline re-enters standalone too (the second soak takes
    // this eviction).
    assert_eq!(
        append_one(&store, &facts[0], NOW + WINDOW_MS + 4_000).expect("off1 re-enters"),
        AppendOutcome::Inserted(InboxId("inbox-2005".into()))
    );

    // B untouched; the exact re-entries dedupe to their standalone rows.
    let snap = store.snapshot(NOW + WINDOW_MS + 4_000).expect("reads back");
    let b = snap
        .items
        .iter()
        .find(|item| item.id == InboxId("inbox-2002".into()))
        .expect("B's row");
    assert_eq!(b, &b_before, "B did not move, regroup or re-unread");
    assert_eq!(
        append_one(&store, &facts[1], NOW + WINDOW_MS + 5_000).expect("on2 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-2004".into()))
    );
    assert_eq!(
        append_one(&store, &facts[0], NOW + WINDOW_MS + 5_001).expect("off1 replays"),
        AppendOutcome::Duplicate(InboxId("inbox-2005".into()))
    );

    // A genuinely fresher counter folds into the surviving episode — and
    // re-unreads it.
    assert_eq!(
        append_one(&store, &facts[4], NOW + WINDOW_MS + 6_000).expect("off5 lands"),
        AppendOutcome::Absorbed(InboxId("inbox-2002".into()))
    );
    let snap = store.snapshot(NOW + WINDOW_MS + 6_000).expect("reads back");
    let b = snap
        .items
        .iter()
        .find(|item| item.id == InboxId("inbox-2002".into()))
        .expect("B's row");
    assert_eq!(b.kind, InboxKind::Offline);
    assert_eq!(b.read, false, "the fresh offline re-unread B");
    assert_eq!(
        b.body,
        "the cluster API refused access\n2 offline episodes."
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + WINDOW_MS + 6_000)
            .expect("the reload reads back"),
        snap,
        "the standalone rows and the folded episode persist"
    );
}

// ── 7: observation gaps split; foreign gaps do not ─────────────────────

/// A real historical gap row for a target closes that target's open
/// episode — the first post-gap offline starts a NEW row even inside the
/// window — while another target's episode folds on untouched, and the
/// gap row itself keeps its own plain semantics.
#[test]
fn flaps_observation_gap_splits_and_foreign_gap_leaves_open() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts_a = flap_facts_for(TARGET_A, 3, 0); // [offA1, onA2, offA3]
    let facts_b = flap_facts_for(TARGET_B, 3, 0); // [offB1, onB2, offB3]
    let gap = pipeline_gap_event();
    assert_eq!(
        append_one(&store, &facts_a[0], NOW).expect("A opens"),
        AppendOutcome::Inserted(InboxId("inbox-1".into()))
    );
    assert_eq!(
        append_one(&store, &facts_b[0], NOW + 30_000).expect("B opens"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    assert_eq!(
        append_one(&store, &gap, NOW + 60_000).expect("the gap row lands"),
        AppendOutcome::Inserted(InboxId("inbox-3".into())),
        "the gap row inserts with its own plain semantics"
    );
    assert_eq!(
        append_one(&store, &facts_a[2], NOW + 90_000).expect("post-gap offline lands"),
        AppendOutcome::Inserted(InboxId("inbox-4".into())),
        "the first post-gap offline starts a NEW row despite the open window"
    );
    assert_eq!(
        append_one(&store, &facts_b[2], NOW + 120_000).expect("B folds"),
        AppendOutcome::Absorbed(InboxId("inbox-2".into())),
        "target A's gap left target B's episode open"
    );

    let snap = store.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(
        snap.items.len(),
        4,
        "two episode rows, one split row, one gap"
    );
    assert_eq!(snap.unread, 3, "the gap row alone is read (B39)");
    let gap_row = snap
        .items
        .iter()
        .find(|item| item.kind == InboxKind::Gap)
        .expect("the gap row");
    assert!(gap_row.read, "the gap row is read");
    let folded_b = snap
        .items
        .iter()
        .find(|item| item.target == TARGET_B)
        .expect("B's folded row");
    assert_eq!(
        folded_b.body, "the cluster API refused access\n2 offline episodes.",
        "B folded across A's gap"
    );
    for row in snap
        .items
        .iter()
        .filter(|item| item.target == TARGET_A && item.kind != InboxKind::Gap)
    {
        assert_eq!(
            row.body, "the cluster API refused access",
            "every A offline row is a lone offline: the gap split the episode"
        );
    }

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 120_000)
            .expect("the reload reads back"),
        snap,
        "the split persists"
    );
}

// ── 7b: a found-after context splits a group without a gap row ─────────

/// A reach fact whose own input carries a found-after historical gap
/// context declares, by itself, that it follows an observation gap: it
/// closes the target's open episodes and starts its OWN row — even though
/// no explicit Gap row was ever appended, so caller ordering cannot make
/// grouping depend on one arriving first.
#[test]
fn flaps_found_after_context_splits_the_group_without_a_gap_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 4, 0); // [off1, on2, off3, on4]
    let gap = close_gap(
        TARGET_A,
        Some(NOW - 3 * CADENCE),
        NOW + 60_000,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        NOW + 60_000,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");

    // The real producer appends every emitted fact: off1 opens the
    // episode, on2 folds, THEN the gap happens and off3 is found after it.
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 30_000).expect("the recovery folds");
    let outcome = store
        .append(
            AppendInput {
                event: &facts[2],
                after_gap: Some(&gap),
                registration: None,
            },
            NOW + 60_000,
        )
        .expect("the found-after offline lands");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "the found-after context splits the group: the fact opens its own row"
    );

    let snap = store.snapshot(NOW + 60_000).expect("reads back");
    assert_eq!(snap.items.len(), 2, "the split left two episode rows");
    assert_eq!(snap.unread, 2, "the new offline row is unread");
    let old_row = &snap.items[1];
    assert_eq!(
        old_row.body, "1 offline episode.",
        "the opening episode kept its folded recovery state"
    );
    let new_row = &snap.items[0];
    assert_eq!(new_row.kind, InboxKind::Offline);
    assert!(
        new_row.body.contains("found after"),
        "the found-after wording rides the row that carries the context: {}",
        new_row.body
    );
    assert!(
        new_row.after_gap.is_some(),
        "the historical gap context rides its own row"
    );

    // A fresh fold still lands on the newest row only when its OWN input
    // carries no context — the split did not silently reopen the old one.
    append_one(&store, &facts[3], NOW + 120_000).expect("the recovery lands");
    let snap = store.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(snap.items.len(), 2, "the recovery folded, no third row");
    let newest = &snap.items[0];
    assert_eq!(
        newest.kind,
        InboxKind::BackOnline,
        "the recovery updated the found-after row's current state"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 120_000)
            .expect("the reload reads back"),
        snap,
        "the split persists"
    );
}

// ── 8: a recovery beyond the window is a plain row ─────────────────────

/// A back-online fact with no open episode — the window boundary passed —
/// stays the plain row it always was (`flap` null on the file), and a
/// later offline opens its own fresh episode row.
#[test]
fn flaps_late_recovery_is_a_plain_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 2, 0); // [off1, on2]
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    assert_eq!(
        append_one(&store, &facts[1], NOW + WINDOW_MS).expect("the late recovery lands"),
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "only an offline anchors an episode; the late recovery is a plain row"
    );
    let facts2 = flap_facts_for(TARGET_A, 1, 1); // a fresh offline (occ 3)
    assert_eq!(
        append_one(&store, &facts2[0], NOW + WINDOW_MS + 1_000).expect("the new offline lands"),
        AppendOutcome::Inserted(InboxId("inbox-3".into())),
        "the expired episode never folds; a fresh row opens"
    );

    let snap = store.snapshot(NOW + WINDOW_MS + 1_000).expect("reads back");
    assert_eq!(snap.items.len(), 3);
    assert_eq!(snap.unread, 3);
    let late = snap
        .items
        .iter()
        .find(|item| item.kind == InboxKind::BackOnline)
        .expect("the late recovery row");
    assert_eq!(late.id, InboxId("inbox-2".into()));
    assert_eq!(late.body, "", "a plain recovery row carries no fold words");

    // The plain row's private entry carries no aggregate at all.
    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    let plain = entries
        .iter()
        .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
        .find(|text| text.contains("\"sequence\":2"))
        .expect("the plain row's entry text");
    assert!(
        plain.contains("\"flap\":null"),
        "the plain recovery row carries a null aggregate: {plain}"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + WINDOW_MS + 1_000)
            .expect("the reload reads back"),
        snap,
        "the plain row and the fresh episode persist"
    );
}

// ── 9: a restart mid-episode folds into the SAME row ───────────────────

/// The aggregate is persisted with the row: after an owned-file restart
/// mid-episode, the next offline folds into the SAME row id — the anchor
/// survived the restart — and the count and bound carry on the file.
#[test]
fn flaps_restart_mid_episode_folds_into_the_same_row() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 3, 0); // [off1, on2, off3]
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");

    drop(store);
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let mid = reopened.snapshot(NOW + 60_000).expect("reads back");
    assert_eq!(mid.items.len(), 1);
    assert_eq!(mid.items[0].body, "1 offline episode.");

    let outcome = append_one(&reopened, &facts[2], NOW + 120_000).expect("the fold lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        "the restarted store folded into the SAME persisted row id"
    );
    let snap = reopened.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(snap.items.len(), 1);
    assert_eq!(snap.items[0].kind, InboxKind::Offline);
    assert_eq!(snap.unread, 1);

    let bytes = file_bytes(dir.path(), key.hex());
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let entries = oracle["entries"].as_array().expect("entry texts");
    let entry: serde_json::Value =
        serde_json::from_str(entries[0].as_str().expect("ORIGINAL entry text"))
            .expect("the oracle parses");
    assert_eq!(
        entry["flap"],
        serde_json::json!({
            "episodeCount": 2,
            "firstAt": NOW,
            "minOccurrences": 1,
            "maxOccurrences": 3,
            "open": true,
        }),
        "the anchor and bound survived the restart: {entry:#?}"
    );

    drop(reopened);
    let again = InboxStore::new(dir.path(), key.clone()).expect("reopens again");
    assert_eq!(
        again.snapshot(NOW + 120_000).expect("reads back"),
        snap,
        "the folded state reloads identically"
    );
}

// ── 9b: restart through the ACTUAL engine checkpoint seam ──────────────

/// A real restart: the engine's own checkpoint bytes go to the owned file,
/// everything drops, and a fresh engine RESTORES from those bytes (the
/// reach tracker and its occurrence counter continue — a fresh tracker's
/// constructor reset is NOT a restart). The restored engine's next real
/// offline folds into the SAME persisted row — counted, re-unread — and
/// the replayed identity no-ops.
#[test]
fn flaps_engine_checkpoint_restart_continues_the_episode() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");

    // One real cycle through an actual engine: off(1), on(2).
    let mut engine = TargetEngine::new(TARGET_A, CADENCE).expect("a positive cadence");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };
    let mut at = 1_000;
    let mut facts: Vec<CapturedEvent> = Vec::new();
    for reach in [&bad_a, &bad_b] {
        let drafts = step(
            &mut engine,
            TARGET_A,
            &read_with(TARGET_A, reach.clone()),
            at,
        );
        facts.extend(drafts.iter().map(CapturedEvent::capture));
        at += CADENCE;
    }
    let drafts = step(
        &mut engine,
        TARGET_A,
        &read_with(TARGET_A, ClusterReach::Reached),
        at,
    );
    facts.extend(drafts.iter().map(CapturedEvent::capture));
    at += CADENCE;

    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");
    store
        .mark(&[InboxId("inbox-1".into())], true, NOW + 60_000)
        .expect("the row marks read");

    // The ACTUAL restart: the engine's own checkpoint bytes persist to the
    // owned file, then engine and store handles drop.
    let checkpoint_path = dir.path().join("engine-checkpoint.json");
    std::fs::write(
        &checkpoint_path,
        engine.checkpoint().expect("a valid engine export"),
    )
    .expect("the owned checkpoint file");
    drop(store);
    drop(engine);

    // Reopen: the inbox over the same owned bytes, a FRESH engine restored
    // from the checkpoint — the reach tracker's counter continues.
    let reopened = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let mut restored = TargetEngine::new(TARGET_A, CADENCE).expect("a positive cadence");
    let bytes = std::fs::read(&checkpoint_path).expect("the owned checkpoint file");
    restored
        .restore_checkpoint(&bytes)
        .expect("the restored engine continues its state");

    // The restored engine's next real cycle confirms offline(3) — the
    // occurrence counter PROVES the restore carried the reach state.
    let mut facts: Vec<CapturedEvent> = Vec::new();
    for reach in [&bad_a, &bad_b] {
        let drafts = step(
            &mut restored,
            TARGET_A,
            &read_with(TARGET_A, reach.clone()),
            at,
        );
        facts.extend(drafts.iter().map(CapturedEvent::capture));
        at += CADENCE;
    }
    assert_eq!(facts.len(), 1, "exactly the confirmed offline fact");
    match facts[0].identity().subject() {
        identity::Subject::OccurrenceCounter { occurrences } => {
            assert_eq!(*occurrences, 3, "the restored counter continued past 2");
        }
        other => panic!("the offline subject: {other:?}"),
    }

    // The new offline folds into the SAME persisted row: counted AND
    // re-unread across the restart.
    let outcome = append_one(&reopened, &facts[0], NOW + 120_000).expect("the fold lands");
    assert_eq!(
        outcome,
        AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        "the restored episode folds into the same persisted row"
    );
    let snap = reopened.snapshot(NOW + 120_000).expect("reads back");
    assert_eq!(snap.items.len(), 1);
    assert_eq!(snap.unread, 1, "the new offline reset the read flag");
    assert_eq!(snap.items[0].kind, InboxKind::Offline);
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n2 offline episodes.",
        "the count carried across the restart"
    );

    // The replay of the folded identity no-ops on the reopened store.
    let before = snap.clone();
    assert_eq!(
        append_one(&reopened, &facts[0], NOW + 180_000).expect("the replay answers"),
        AppendOutcome::Duplicate(InboxId("inbox-1".into())),
        "the folded identity replays as a plain duplicate"
    );
    let after = reopened.snapshot(NOW + 180_000).expect("reads back");
    assert_eq!(after.items.len(), before.items.len());
    assert_eq!(after.unread, before.unread, "no re-unread on the replay");

    drop(reopened);
    let again = InboxStore::new(dir.path(), key.clone()).expect("reopens again");
    assert_eq!(
        again.snapshot(NOW + 180_000).expect("reads back"),
        after,
        "the post-restart fold persists whole"
    );
}

// ── 10: retention follows the row's latest fold ────────────────────────

/// An episode row's stamp is its LATEST fold's append stamp, so retention
/// judges the episode's latest activity; expiry still expires at exactly
/// the duration, the counter never resets, and an expired identity
/// re-enters as a NEW row.
#[test]
fn flaps_absorbed_stamp_drives_retention() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let facts = flap_facts_for(TARGET_A, 2, 0); // [off1, on2]
    append_one(&store, &facts[0], NOW).expect("the opening offline lands");
    append_one(&store, &facts[1], NOW + 60_000).expect("the recovery folds");

    // One millisecond inside the thirty days SINCE THE FOLD: retained.
    let snap = store
        .snapshot(NOW + 60_000 + THIRTY_DAYS - 1)
        .expect("the boundary-1 read answers");
    assert_eq!(
        snap.items.len(),
        1,
        "the episode's latest activity retains it"
    );
    // Exactly at the duration since the fold: expired.
    let snap = store
        .snapshot(NOW + 60_000 + THIRTY_DAYS)
        .expect("the boundary read answers");
    assert!(snap.items.is_empty(), "age at the duration expires");

    // The counter never resets; the expired identity re-enters as a NEW
    // row with a NEW sequence.
    let outcome =
        append_one(&store, &facts[0], NOW + 60_000 + THIRTY_DAYS).expect("the fresh append lands");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "the expired episode's identity re-enters with a new sequence"
    );
}

// ── 11: WI-791 entries without the flap key still load ─────────────────

/// An old-format file — entries with exactly the six WI-791 keys, no
/// `flap` key anywhere — loads unchanged and keeps its plain semantics,
/// and fresh folds mix into the same collection with the old rows.
#[test]
fn flaps_old_entries_without_flap_key_still_load_and_mix() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let approval = pipeline_approval_event();
    let event_text = String::from_utf8(approval.checkpoint().expect("a real record encodes"))
        .expect("the record text is UTF-8");
    let escaped = serde_json::to_string(&event_text).expect("the text escapes");
    // The EXACT WI-791 entry shape: six keys, no flap key — carried as an
    // ORIGINAL entry TEXT string inside the root's entries array, exactly
    // as the file format spells it.
    let entry = format!(
        r#"{{"sequence":1,"at":{NOW},"read":false,"event":{escaped},"afterGap":null,"registration":null}}"#
    );
    let entry_text = serde_json::to_string(&entry).expect("the entry text escapes");
    let _: serde_json::Value =
        serde_json::from_str(&entry).expect("the fixture entry itself is valid JSON");
    let frame = format!(
        r#"{{"version":1,"storeKey":"{}","nextSequence":1,"entries":[{entry_text}]}}"#,
        key.hex(),
    );
    let _: serde_json::Value =
        serde_json::from_str(&frame).expect("the fixture frame is valid JSON");
    let installed = install_fixture(dir.path(), key.hex(), &frame);

    let snap = store.snapshot(NOW).expect("the old-format file loads");
    assert_eq!(snap.items.len(), 1, "the WI-791 entry loads unchanged");
    assert_eq!(snap.items[0].kind, InboxKind::Approval);
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed,
        "the load wrote nothing"
    );

    // A fresh fold mixes into the same collection.
    let offline = &flap_facts_for(TARGET_A, 1, 0)[0];
    assert_eq!(
        append_one(&store, offline, NOW + 1_000).expect("the episode opens"),
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    let snap = store.snapshot(NOW + 1_000).expect("reads back");
    assert_eq!(
        snap.items.len(),
        2,
        "the old row and the episode row coexist"
    );
    assert_eq!(
        snap.items[1].kind,
        InboxKind::Approval,
        "the old row's semantics are untouched"
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("reopens");
    assert_eq!(
        reloaded
            .snapshot(NOW + 1_000)
            .expect("the reload reads back"),
        snap,
        "the mixed collection reloads whole"
    );
}

// ── 12: invalid private aggregates refuse, positives first ────────────

/// The persisted aggregate is strictly validated: zero counters, an
/// aggregate on a non-reach row, a bound that does not answer for the
/// row's own current fact, unknown keys, positional shapes and missing
/// keys inside the aggregate all refuse the WHOLE load with the installed
/// bytes unchanged — while the valid aggregate, an explicit null and a
/// closed episode load.
#[test]
fn flaps_invalid_private_aggregate_refuses_whole_with_positives_first() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let offline = &flap_facts_for(TARGET_A, 1, 0)[0];
    let approval = pipeline_approval_event();
    let offline_text =
        String::from_utf8(offline.checkpoint().expect("a real record encodes")).expect("UTF-8");
    let approval_text =
        String::from_utf8(approval.checkpoint().expect("a real record encodes")).expect("UTF-8");
    let offline_escaped = serde_json::to_string(&offline_text).expect("the text escapes");
    let approval_escaped = serde_json::to_string(&approval_text).expect("the text escapes");

    let entry = |sequence: u64, event: &str, flap: &str| {
        format!(
            r#"{{"sequence":{sequence},"at":{NOW},"read":false,"event":{event},"afterGap":null,"registration":null,"flap":{flap}}}"#
        )
    };
    let frame = |next: u64, entries: &[String]| {
        let entries = serde_json::to_string(entries).expect("the entry texts escape");
        format!(
            r#"{{"version":1,"storeKey":"{}","nextSequence":{next},"entries":{entries}}}"#,
            key.hex(),
        )
    };
    let open_flap = r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1,"open":true}"#;

    // Positive base one: the exact valid aggregate loads and renders the
    // lone offline's plain words (one episode, still offline).
    let installed = install_fixture(
        dir.path(),
        key.hex(),
        &frame(1, &[entry(1, &offline_escaped, open_flap)]),
    );
    let snap = store.snapshot(NOW).expect("the valid aggregate loads");
    assert_eq!(snap.items.len(), 1);
    assert_eq!(snap.items[0].body, "the cluster API refused access");
    assert_eq!(file_bytes(dir.path(), key.hex()), installed);

    // Positive base two: an explicit null aggregate is a plain row.
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(1, &[entry(1, &offline_escaped, "null")]),
    );
    let snap = store.snapshot(NOW).expect("the explicit null loads");
    assert_eq!(snap.items.len(), 1);

    // Positive base three: a CLOSED episode aggregate loads.
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1,"open":false}"#,
            )],
        ),
    );
    let snap = store.snapshot(NOW).expect("the closed aggregate loads");
    assert_eq!(snap.items.len(), 1);

    let refuses = |store: &InboxStore, fixture: &str, expected: InboxError, what: &str| {
        let _: serde_json::Value =
            serde_json::from_str(fixture).expect("a structural counterfactual must be valid JSON");
        let installed = install_fixture(dir.path(), key.hex(), fixture);
        let err = store.snapshot(NOW).expect_err(what);
        assert_eq!(err, expected, "{what}");
        assert_eq!(
            file_bytes(dir.path(), key.hex()),
            installed,
            "{what}: bytes unchanged"
        );
    };

    // A zero episode count is a state no store could write.
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":0,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "a zero episode count",
    );
    // A zero occurrence bound is a state no store could write.
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":0,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "a zero occurrence bound",
    );
    // An aggregate on a NON-reach row: no store could write it.
    refuses(
        &store,
        &frame(1, &[entry(1, &approval_escaped, open_flap)]),
        InboxError::InvalidState,
        "an aggregate on a plain approval row",
    );
    // A bound that does not answer for the row's own current fact.
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":2,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "a bound beyond the row's own occurrence counter",
    );
    // Unknown keys, positional shapes and missing keys inside the DTO.
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1,"open":true,"extra":1}"#,
            )],
        ),
        InboxError::InvalidEncoding,
        "an unknown key inside the aggregate",
    );
    refuses(
        &store,
        &frame(
            1,
            &[entry(1, &offline_escaped, r#"[1,1793707200000,1,1,true]"#)],
        ),
        InboxError::InvalidEncoding,
        "a positional aggregate",
    );
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1}"#,
            )],
        ),
        InboxError::InvalidEncoding,
        "an aggregate missing its open key",
    );
    // An episode count beyond the absorbed bound is unwritable: every
    // offline fold raises the bound at least as far as the count. (The
    // valid control is positive base one: count == bound == 1 loads.)
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":2,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":1,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "an episode count beyond the absorbed bound",
    );
    // An anchor stamp AFTER the row's own stamp is unwritable: folds only
    // ever stamp the row forward from its anchor. (The valid control is
    // positive base one: firstAt == the entry's own at loads.)
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200001,"minOccurrences":1,"maxOccurrences":1,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "an anchor stamp after the row's own stamp",
    );
    // Interval strictness: a zero lower bound is unwritable (the opening
    // offline's own counter anchors the interval at >= 1).
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":0,"maxOccurrences":1,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "a zero interval lower bound",
    );
    // An inverted interval is unwritable (the lower bound is the opening
    // counter, the upper the last absorbed one).
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":1,"firstAt":1793707200000,"minOccurrences":2,"maxOccurrences":1,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "an inverted absorbed interval",
    );
    // More episodes than the interval can hold are unwritable: absorbed
    // offline counters are distinct values inside the interval.
    refuses(
        &store,
        &frame(
            1,
            &[entry(
                1,
                &offline_escaped,
                r#"{"episodeCount":3,"firstAt":1793707200000,"minOccurrences":1,"maxOccurrences":2,"open":true}"#,
            )],
        ),
        InboxError::InvalidState,
        "an episode count beyond the interval's capacity",
    );
}
