// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-791: the durable per-store Inbox's own integration tests, over the
//! ACTUAL producers and the ACTUAL owned filesystem only. The accepted
//! [`notifier_record.rs`](self::record_harness) harness is mounted whole as
//! a PUBLIC child module — its ninety-three `record_*` tests ride along
//! and stay distinguishable because every test this file adds is named
//! `inbox_store_*` — and the production leaves are mounted through it the
//! same way production wiring will: `inbox.rs`'s children reach the
//! notifier siblings (`record`, `gaps`, `identity`, `items`) through
//! `super::super`, which lands on this file's root re-exports.
//!
//! Every stored event comes out of the real engine seams — the all-thirteen
//! pipeline, the seeded scenario builders and the actual reach tracker's
//! offline/back-online counter — never a hand-built business fact, and
//! every guard first proves its positive, otherwise-valid base before it
//! proves a refusal. The store files live in per-test owned temp dirs;
//! hostile file shapes are installed as declared literal fixtures at
//! strict 0600, never through a serde round-trip of the value under test,
//! and bytes are compared before and after every refused call. Foreign
//! ownership uses the existing `owner_only::pretend` seam on owned paths
//! only; the group-bit refusal installs `group_alone(false)` so no host
//! account or group database is ever consulted; the post-rename fault
//! uses the existing `fsutil::testing::fail_next_dir_sync` seam, which is
//! exactly what the one authorized dev-dependency feature enables. No
//! wall clock, live cluster, credential, host account or system path is
//! read, no Cyrillic appears anywhere, and collapse (B89), toggles (B95)
//! and the writer lock (B97) are NOT claimed here.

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

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::UiError;
use apprafter_desktop_ipc::{CheckGap, GapReason, InboxId, InboxItem, InboxKind};
use items_pipeline::engine::{EventDraft, ObservationMode, TargetEngine};
use items_pipeline::gaps::{close_gap, CapturedCause, GapFact};
use items_pipeline::inputs::project_reading;
use record::CapturedEvent;

use inbox::{AppendInput, AppendOutcome, InboxError, InboxSnapshot, InboxStore, StoreKey};
use items::RenderContext;
use record_harness::items_pipeline;

/// The accepted pipeline's own declared target.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s.
const CADENCE: u64 = 60_000;
/// The declared base instant every store stamp is anchored at.
const NOW: u64 = 1_793_707_200_000;
/// The retention window: thirty days in milliseconds.
const THIRTY_DAYS: u64 = 30 * 24 * 60 * 60 * 1000;
/// The seeded degraded message's synthetic JWT and its marker.
const JWT_SEED: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJ3aTc5MTkiOnsic2VjcmV0IjoxfX0.wi791-secret-payload-tail";
const JWT_MARKER: &str = "wi791-secret-payload-tail";
/// The seeded platform reason's kubeconfig-shaped block and its marker.
const KUBE_SEED: &str = "users:\n- name: k8s\n  user:\n    client_key_data: \
    wi791kubeconfig-secret-payload-MIIBdGVzdA==";
const KUBE_MARKER: &str = "wi791kubeconfig-secret-payload";
/// The first store's validated key bytes (ASCII lower hex).
const KEY_A: [u8; 16] = *b"0123456789abcdef";
/// The second store's validated key bytes.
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

/// One full engine step over a declared read at the declared instant.
/// The WHOLE source report is Eq before and after both the actual reader
/// and the actual engine: nothing in the pipeline mutates its input.
fn step(
    engine: &mut TargetEngine,
    report: &apprafter_core::status::StatusReport,
    at: u64,
) -> Vec<EventDraft> {
    let before = report.clone();
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(report.clone()),
    };
    let sampled = items_pipeline::reader::read_sampled(&mut scripted, &mut clock, TARGET)
        .expect("the scripted reader answers for its target");
    assert_eq!(sampled.checked_at, at, "the sampled instant");
    assert_eq!(
        &before, &sampled.report,
        "the source report moved through the reader unmodified"
    );
    let drafts = engine
        .observe(
            &project_reading(&sampled.report, sampled.checked_at),
            at,
            ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
        )
        .expect("the reading answers for the engine's own target")
        .drafts;
    assert_eq!(
        &before, report,
        "the engine left the caller's source report untouched"
    );
    drafts
}

/// The healthy fixture read, its reach overridden.
fn read_with(reach: ClusterReach) -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = TARGET.to_string();
    report.reach = reach;
    report
}

/// The all-thirteen pipeline as captured records: one per frozen kind, in
/// the pipeline's own order.
fn captured_thirteen() -> Vec<CapturedEvent> {
    let drafts = items_pipeline::pipeline();
    assert_eq!(drafts.len(), 13, "one actual draft per frozen kind");
    drafts.iter().map(CapturedEvent::capture).collect()
}

/// Real reach facts from the actual tracker: alternating confirmed
/// Offline / BackOnline facts whose occurrence counters make every
/// identity distinct. Two distinct bads confirm an offline, a reached
/// read confirms the return; the cycle repeats with fresh counters.
/// `warmup` runs that many whole cycles FIRST and discards them, so a
/// later batch's facts carry occurrence counters beyond an earlier
/// batch's — never a replayed identity.
fn flap_facts(count: usize, warmup: usize) -> Vec<CapturedEvent> {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let bad_a = ClusterReach::Unreachable {
        error: plain_error(),
    };
    let bad_b = ClusterReach::Unauthorized {
        error: plain_error(),
    };
    let mut at = 1_000;
    for _ in 0..warmup {
        for reach in [&bad_a, &bad_b] {
            step(&mut engine, &read_with(reach.clone()), at);
            at += CADENCE;
        }
        step(&mut engine, &read_with(ClusterReach::Reached), at);
        at += CADENCE;
    }
    let mut facts: Vec<CapturedEvent> = Vec::new();
    while facts.len() < count {
        for reach in [&bad_a, &bad_b] {
            let drafts = step(&mut engine, &read_with(reach.clone()), at);
            assert!(
                drafts.iter().all(|d| d.kind() == InboxKind::Offline),
                "only reach facts on a bad read: {drafts:?}"
            );
            facts.extend(drafts.iter().map(CapturedEvent::capture));
            at += CADENCE;
        }
        let drafts = step(&mut engine, &read_with(ClusterReach::Reached), at);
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

/// Real degraded producer events with distinct held occurrence marks, one
/// per declared index through the actual engine: the bulk NON-reach rows
/// the cap and outcome regressions pressure with (a fresh identity per
/// index — never a reach fact, so nothing folds under WI-797).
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

/// The declared healthy base for seeded scenarios: the healthy platform
/// stack with a quiet `Synced`, plans and apps known-empty, backups
/// enabled and working — every read's constant sections, so only the
/// seeded change emits.
fn seeded_base() -> apprafter_core::status::StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = TARGET.to_string();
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
) -> Vec<EventDraft> {
    let mut engine = TargetEngine::new(TARGET, CADENCE).expect("a positive cadence");
    let base = seeded_base();
    let silent = step(&mut engine, &base, 1_000);
    assert!(
        silent.is_empty(),
        "the first reached read baselines silently"
    );
    let mut changed = base;
    seed_report(&mut changed);
    step(&mut engine, &changed, 61_000)
}

/// The direct honest render of a captured record with the given context —
/// the accepted factory, never a reimplementation.
fn direct_render(
    captured: &CapturedEvent,
    id: &str,
    at: u64,
    read: bool,
    after_gap: Option<&GapFact>,
    registration: Option<&apprafter_core::rollup::AppRegistration>,
) -> InboxItem {
    captured
        .render(&RenderContext {
            id: InboxId(id.to_string()),
            at,
            read,
            after_gap,
            registration,
        })
        .expect("a same-target context always renders")
}

// ── Store fixtures ──────────────────────────────────────────────────────

/// A validated store key from the declared bytes.
fn key_of(bytes: &[u8; 16]) -> StoreKey {
    StoreKey::from_bytes(bytes).expect("a declared ASCII lower-hex key")
}

/// An owned fixture root, made through the existing owner-only helper:
/// owner-only from its creation on every platform (tempfile's default
/// mode is the umask's, and the store's confidentiality precheck refuses
/// any group/other bit).
fn owned_root() -> cli_core::owner_only::TempDir {
    cli_core::owner_only::temp_dir("apprafter-wi791-").expect("an owned fixture root")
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

/// The store file's permission mode (Unix-specific guard territory).
#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("the path exists")
        .permissions()
        .mode()
        & 0o777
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

/// Asserts every outcome is `Inserted` with the sequence it names.
fn assert_all_inserted(outcomes: &[AppendOutcome], first: u64, count: usize) {
    assert_eq!(outcomes.len(), count, "one outcome per input");
    for (index, outcome) in outcomes.iter().enumerate() {
        let expected = InboxId(format!("inbox-{}", first + index as u64));
        assert_eq!(
            outcome,
            &AppendOutcome::Inserted(expected),
            "row {index} is newly retained"
        );
    }
}

/// Asserts a snapshot's items equal the given expected items exactly.
fn assert_snapshot_equals(snap: &InboxSnapshot, expected: &[InboxItem]) {
    assert_eq!(&snap.items, expected, "the whole rendered store");
    assert_eq!(
        snap.unread,
        expected.iter().filter(|item| !item.read).count(),
        "the unread count is the rendered rows' own count"
    );
}

// ── 1: the thirteen-producer owned-file round trip ─────────────────────

/// Thirteen actual producer events append into a real owner-only store,
/// a fresh store reloads the same minted ids, read flags and Rust words
/// whole, and the private file carries exactly the declared frame and
/// entry keys with no wire field anywhere.
#[test]
fn inbox_store_thirteen_actual_events_round_trip_whole_through_the_owned_file() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the owned store opens");
    let events = captured_thirteen();
    assert_eq!(
        events[7].identity().kind(),
        InboxKind::Offline,
        "the eighth pipeline row is the offline fact"
    );
    assert_eq!(
        events[9].identity().kind(),
        InboxKind::BackOnline,
        "the tenth pipeline row is the return fact"
    );
    let outcomes = append_all(&store, &events, NOW).expect("the batch commits");
    // The offline and back-online facts fold into ONE persisted episode
    // row (WI-797): twelve retained rows, twelve minted sequences, one
    // outcome per input.
    assert_eq!(outcomes.len(), 13, "one outcome per input");
    for (index, outcome) in outcomes.iter().enumerate() {
        let sequence = match index {
            9 => continue, // the folded input, asserted below
            0..=8 => index as u64 + 1,
            _ => index as u64,
        };
        assert_eq!(
            outcome,
            &AppendOutcome::Inserted(InboxId(format!("inbox-{sequence}"))),
            "row {index} is newly retained"
        );
    }
    assert_eq!(
        outcomes[9],
        AppendOutcome::Absorbed(InboxId("inbox-8".into())),
        "the back-online fact folded into the offline row"
    );

    // The honest direct renders of the retained rows: the offline and
    // back-online facts folded into ONE row — the CURRENT state's own
    // accepted words (the back-online's), the opening offline's id, and
    // the one-episode count line as the whole body.
    let mut expected: Vec<InboxItem> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        if index == 7 || index == 9 {
            continue; // the folded pair, rendered together below
        }
        let sequence = match index {
            0..=8 => index as u64 + 1,
            _ => index as u64,
        };
        let read = event.identity().kind() == InboxKind::Gap;
        expected.push(direct_render(
            event,
            &format!("inbox-{sequence}"),
            NOW,
            read,
            None,
            None,
        ));
    }
    let mut merged = direct_render(&events[9], "inbox-8", NOW, false, None, None);
    merged.body = "1 offline episode.".into();
    let after_fold = expected
        .iter()
        .position(|item| item.id == InboxId("inbox-9".into()))
        .expect("the row that minted after the folded one");
    expected.insert(after_fold, merged);
    expected.reverse();

    let first = store.snapshot(NOW).expect("the store reads back");
    assert_snapshot_equals(&first, &expected);

    // A fresh store over the same owned bytes: same ids, flags and words.
    drop(store);
    let reloaded = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let second = reloaded.snapshot(NOW).expect("the reload reads back");
    assert_eq!(second, first, "the reload is the same store");
    assert_eq!(
        second.unread, 11,
        "the gap row alone is read (B39); the folded row stays unread"
    );
    assert_eq!(
        second.items.first().expect("newest first").kind,
        InboxKind::Gap,
        "newest at ties break by newer sequence"
    );

    // The private file's exact shape: the five frame keys (the combined
    // WI-803 frame carries an empty observations array on a plain batch),
    // the seven entry keys (the WI-797 aggregate on every fresh write,
    // `null` on plain rows), the original record fields — and no wire
    // field anywhere.
    let bytes = file_bytes(dir.path(), key.hex());
    let text = String::from_utf8(bytes.clone()).expect("the private file is UTF-8");
    let oracle: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the test's independent oracle parses");
    let root = oracle.as_object().expect("a map-only root");
    assert_eq!(
        root.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "version",
            "storeKey",
            "nextSequence",
            "entries",
            "observations"
        ]),
        "exactly the frame keys: {root:#?}"
    );
    assert_eq!(root["version"], 2, "the combined frame");
    assert_eq!(
        root["observations"],
        serde_json::json!([]),
        "a plain batch carries no observations"
    );
    assert_eq!(root["storeKey"], key.hex(), "the exact store key");
    assert_eq!(root["nextSequence"], 12, "the minted counter");
    let entries = root["entries"].as_array().expect("entry texts");
    assert_eq!(entries.len(), 12, "one entry per retained row");
    for entry in entries {
        let entry = entry.as_str().expect("ORIGINAL entry text");
        let parsed: serde_json::Value = serde_json::from_str(entry).expect("the oracle parses");
        let keys = parsed.as_object().expect("a map-only entry");
        assert_eq!(
            keys.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "sequence",
                "at",
                "read",
                "event",
                "afterGap",
                "registration",
                "flap",
            ]),
            "exactly the entry keys: {parsed:#?}"
        );
        let event = parsed["event"].as_str().expect("the event text");
        let event: serde_json::Value =
            serde_json::from_str(event).expect("the oracle parses the record");
        assert_eq!(
            event
                .as_object()
                .expect("a record map")
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["version", "target", "kind", "foundAt", "payload"]),
            "exactly the accepted record fields: {event:#?}"
        );
    }
    // The folded row's aggregate on disk: one episode, open, bounded.
    let merged_text = entries
        .iter()
        .map(|entry| entry.as_str().expect("ORIGINAL entry text"))
        .find(|text| text.contains("\"sequence\":8"))
        .expect("the folded row's entry text");
    let merged_oracle: serde_json::Value =
        serde_json::from_str(merged_text).expect("the oracle parses");
    assert_eq!(
        merged_oracle["flap"],
        serde_json::json!({
            "episodeCount": 1,
            "firstAt": NOW,
            "minOccurrences": 1,
            "maxOccurrences": 2,
            "open": false,
        }),
        "the episode row's bounded aggregate — the batch's own gap row (the \
         thirteenth event) already closed the episode: {merged_oracle:#?}"
    );
    for wire_field in ["\"title\"", "\"body\"", "\"section\"", "\"unread\""] {
        assert!(
            !text.contains(wire_field),
            "no wire field in the private file: {wire_field}"
        );
    }
    // No source timestamp normalization: the degraded row's raw occurrence
    // mark sits in the file verbatim.
    let drafts = items_pipeline::pipeline();
    let EventDraft::Degraded(fact) = drafts
        .iter()
        .find(|d| d.kind() == InboxKind::Degraded)
        .expect("the degraded draft")
    else {
        panic!("the degraded family");
    };
    assert!(
        text.contains(&fact.occurrence),
        "the raw occurrence mark rides verbatim: {}",
        fact.occurrence
    );
}

/// Seeded free JWT and kubeconfig bytes stay out of the owned store bytes
/// and every render; the typed-identity exception is marked by using no
/// candidate-bearing row in this scenario.
#[test]
fn inbox_store_seeded_store_bytes_and_renders_stay_clean() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the owned store opens");
    let jwt_degraded = seeded_drafts(|report| {
        report.apps = apprafter_core::status::Section::Read {
            value: apprafter_core::rollup::AppRollup {
                checked: 1,
                problems: vec![apprafter_core::rollup::ProblemApp {
                    namespace: Some("shop".into()),
                    name: Some("shop-9".into()),
                    registration: None,
                    held: Some(apprafter_core::rollup::HeldReconcile {
                        reason: "ProgressDeadlineExceeded".into(),
                        message: JWT_SEED.into(),
                        since: Some("2026-10-16T10:00:00Z".into()),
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
    let kube_platform = seeded_drafts(|report| {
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
                    reason: KUBE_SEED.into(),
                    message: "quiet".into(),
                    polarity: Some(apprafter_core::platform::ConditionPolarity::Negative),
                    not_current: false,
                    last_transition: Some("2026-02-02T00:00:00Z".into()),
                }],
                backups: apprafter_core::platform::BackupFacts {
                    enabled: true,
                    operator_reports: true,
                    last_prune: None,
                },
            }),
        };
    });
    // The raw inputs really carried the seeds.
    for (drafts, marker) in [(&jwt_degraded, JWT_MARKER), (&kube_platform, KUBE_MARKER)] {
        assert_eq!(drafts.len(), 1, "one seeded draft: {marker}");
        let raw = format!("{:?}", drafts[0]);
        // The Debug spelling escapes the seed's newlines, so the
        // distinctive single-line marker is the carried-seed proof.
        assert!(
            raw.contains(marker),
            "the raw fact carries the seed: {marker}"
        );
    }
    let events: Vec<CapturedEvent> = jwt_degraded
        .iter()
        .chain(kube_platform.iter())
        .map(CapturedEvent::capture)
        .collect();
    let outcomes = append_all(&store, &events, NOW).expect("the seeded batch commits");
    assert_all_inserted(&outcomes, 1, 2);

    let bytes = file_bytes(dir.path(), key_of(&KEY_A).hex());
    for seed in [JWT_SEED, JWT_MARKER, KUBE_SEED, KUBE_MARKER] {
        assert!(
            !bytes.windows(seed.len()).any(|w| w == seed.as_bytes()),
            "the owned store bytes carry no seed material"
        );
    }
    let snap = store.snapshot(NOW).expect("the seeded store reads back");
    for item in &snap.items {
        let serialized = serde_json::to_string(item).expect("the wire item serializes");
        let debug = format!("{item:?}");
        for seed in [JWT_SEED, JWT_MARKER, KUBE_SEED, KUBE_MARKER] {
            assert!(!serialized.contains(seed), "no seed on the wire item");
            assert!(!debug.contains(seed), "no seed in the Debug item");
        }
    }
}

// ── 2: two store keys, swapped bytes ───────────────────────────────────

/// Two store keys over one root stay disjoint, and swapping the actual
/// owned bytes between them refuses as `StoreMismatch` instead of
/// displaying another store's rows.
#[test]
fn inbox_store_two_keys_are_disjoint_and_swapped_bytes_refuse_as_store_mismatch() {
    let dir = owned_root();
    let key_a = key_of(&KEY_A);
    let key_b = key_of(&KEY_B);
    let store_a = InboxStore::new(dir.path(), key_a.clone()).expect("store A opens");
    let store_b = InboxStore::new(dir.path(), key_b.clone()).expect("store B opens");
    let events = captured_thirteen();
    let approval = &events[0];
    assert_eq!(approval.identity().kind(), InboxKind::Approval);
    let outcome = store_a
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("store A takes the row");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    let empty = store_b.snapshot(NOW).expect("store B is its own store");
    assert!(empty.items.is_empty(), "the same target, another store");
    assert_eq!(empty.unread, 0);

    // Swap the actual owned bytes: B's path now holds A's file.
    let a_bytes = file_bytes(dir.path(), key_a.hex());
    install_fixture(
        dir.path(),
        key_b.hex(),
        &String::from_utf8(a_bytes.clone()).expect("the owned file is UTF-8"),
    );
    let err = store_b
        .snapshot(NOW)
        .expect_err("another store's bytes refuse");
    assert_eq!(err, InboxError::StoreMismatch, "the coded mismatch");
    let still = store_a.snapshot(NOW).expect("store A is untouched");
    assert_eq!(still.items.len(), 1, "store A still answers its own rows");
}

// ── 3: dedupe ──────────────────────────────────────────────────────────

/// The full reconstructed identity dedupes a real episode while retained,
/// real folds never recount or re-unread, a reload keeps the folded row
/// stable, and every absorbed identity stays a duplicate across the
/// reload boundary.
#[test]
fn inbox_store_full_identity_dedupe_survives_reload_and_folds_stay_stable() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let flaps = flap_facts(4, 0);
    let first = flaps[0].clone();
    let outcome = store
        .append(
            AppendInput {
                event: &first,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the first flap lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    // The SAME actual event again: a duplicate of the retained row.
    let outcome = store
        .append(
            AppendInput {
                event: &first,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the retry dedupes");
    assert_eq!(outcome, AppendOutcome::Duplicate(InboxId("inbox-1".into())));
    // The real later flaps fold into the SAME persisted row: no new id
    // anywhere, the offline episode counted, the state moved on.
    let outcomes = append_all(&store, &flaps[1..4], NOW).expect("the folds land");
    assert_eq!(
        outcomes,
        vec![
            AppendOutcome::Absorbed(InboxId("inbox-1".into())),
            AppendOutcome::Absorbed(InboxId("inbox-1".into())),
            AppendOutcome::Absorbed(InboxId("inbox-1".into())),
        ],
        "three folds, one persisted row"
    );
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(snap.items.len(), 1, "one persisted episode row");
    assert_eq!(
        snap.unread, 1,
        "the folded offline re-unread the row; the recovery left it alone"
    );
    let row = &snap.items[0];
    assert_eq!(row.id, InboxId("inbox-1".into()), "the episode's one id");
    assert_eq!(
        row.kind,
        InboxKind::BackOnline,
        "the row speaks the CURRENT state"
    );
    assert!(
        row.body.contains("2 offline episodes."),
        "the folded episode count: {}",
        row.body
    );

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    let again = reloaded.snapshot(NOW).expect("the reload reads back");
    assert_eq!(again, snap, "the folded row reloads identically");
    // The dedupe holds across the reload boundary for the anchor AND every
    // folded event alike: no recount, no re-unread, no extra row.
    for event in flaps.iter() {
        let outcome = reloaded
            .append(
                AppendInput {
                    event,
                    after_gap: None,
                    registration: None,
                },
                NOW,
            )
            .expect("the reloaded store still dedupes");
        assert_eq!(
            outcome,
            AppendOutcome::Duplicate(InboxId("inbox-1".into())),
            "a replayed episode identity is a plain duplicate"
        );
    }
    assert_eq!(
        reloaded.snapshot(NOW).expect("reads back"),
        again,
        "the replays changed nothing"
    );
}

// ── 4: gap context, registration context ───────────────────────────────

/// A historical gap context and a render-only registration ride the real
/// append and the reload, with the accepted factory's own words — and a
/// gap row never carries a found-after of itself.
#[test]
fn inbox_store_gap_context_and_registration_ride_reload_with_rust_words() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    let offline = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::Offline)
        .expect("the pipeline's offline row");
    let recovered = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::Recovered)
        .expect("the pipeline's recovered row");
    let gap_row = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::Gap)
        .expect("the pipeline's gap row");

    let gap_to = NOW;
    let locked_cause =
        CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token");
    let gap = close_gap(
        TARGET,
        Some(gap_to - 4 * CADENCE),
        gap_to,
        CADENCE,
        Some(locked_cause),
        gap_to,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");
    let registration = apprafter_core::rollup::AppRegistration {
        application: Some("ledger-name-xy".into()),
        environment: Some("stage".into()),
    };

    let outcomes = store
        .append_batch(
            &[
                AppendInput {
                    event: offline,
                    after_gap: Some(&gap),
                    registration: None,
                },
                AppendInput {
                    event: recovered,
                    after_gap: None,
                    registration: Some(&registration),
                },
                AppendInput {
                    event: gap_row,
                    after_gap: None,
                    registration: None,
                },
            ],
            NOW,
        )
        .expect("the contextual batch commits");
    assert_all_inserted(&outcomes, 1, 3);

    // The honest direct renders of the same three contexts, in the
    // display order (one shared stamp: the newer sequence first).
    let mut expected = vec![
        direct_render(offline, "inbox-1", NOW, false, Some(&gap), None),
        direct_render(recovered, "inbox-2", NOW, false, None, Some(&registration)),
        direct_render(gap_row, "inbox-3", NOW, true, None, None),
    ];
    expected.reverse();
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_snapshot_equals(&snap, &expected);
    // Display order (one shared stamp): the gap row, the recovered row,
    // then the offline row that closes the gap.
    let offline_item = &snap.items[2];
    assert!(
        offline_item.body.contains("found after "),
        "the Rust after-gap wording rides: {}",
        offline_item.body
    );
    assert_eq!(
        offline_item.after_gap,
        Some(CheckGap {
            from: gap_to - 4 * CADENCE,
            to: gap_to,
            reason: GapReason::Locked,
        }),
        "the whole closed gap rides"
    );
    assert!(
        snap.items[1].title.contains("ledger-name-xy"),
        "the render-only registration names the display: {}",
        snap.items[1].title
    );
    let gap_item = &snap.items[0];
    assert!(gap_item.after_gap.is_none(), "no found-after of itself");
    assert!(gap_item.read, "the gap row is read (B39)");

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    let again = reloaded.snapshot(NOW).expect("the reload reads back");
    assert_eq!(again, snap, "the contexts reload whole");
}

// ── 5: mark rules ──────────────────────────────────────────────────────

/// Mark and unmark ride non-gap rows, a gap-unread request refuses the
/// whole batch with the bytes untouched, unknown ids are a documented
/// no-op, and mark-all leaves zero unread with the gap rows still read.
#[test]
fn inbox_store_mark_rules_refuse_gap_unread_atomically_and_keep_unknown_ids_noop() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    append_all(&store, &events, NOW).expect("the batch commits");
    // The offline and back-online facts folded into one row (WI-797): the
    // gap row is the twelfth minted sequence.
    let gap_id = InboxId("inbox-12".into());
    let approval_id = InboxId("inbox-1".into());

    store
        .mark(std::slice::from_ref(&approval_id), true, NOW)
        .expect("a non-gap row marks read");
    let snap = store.snapshot(NOW).expect("reads back");
    assert_eq!(snap.unread, 10, "one row read of the eleven unread rows");
    let approval = snap
        .items
        .iter()
        .find(|item| item.id == approval_id)
        .expect("the approval row");
    assert!(approval.read, "the read flag rode");

    let bytes_before = file_bytes(dir.path(), key_of(&KEY_A).hex());
    let err = store
        .mark(&[approval_id.clone(), gap_id.clone()], false, NOW)
        .expect_err("a gap row never becomes unread");
    assert_eq!(err, InboxError::GapReadOnly, "the coded refusal");
    assert_eq!(
        file_bytes(dir.path(), key_of(&KEY_A).hex()),
        bytes_before,
        "nothing was written"
    );
    let snap = store.snapshot(NOW).expect("reads back");
    let approval = snap
        .items
        .iter()
        .find(|item| item.id == approval_id)
        .expect("the approval row");
    assert!(approval.read, "no partial mark");

    store
        .mark(&[InboxId("inbox-999".into())], true, NOW)
        .expect("unknown ids are a documented no-op");
    assert_eq!(
        file_bytes(dir.path(), key_of(&KEY_A).hex()),
        bytes_before,
        "a no-op writes nothing"
    );

    store.mark_all_read(NOW).expect("everything marks read");
    let snap = store.snapshot(NOW).expect("reads back");
    assert_eq!(snap.unread, 0, "mark-all leaves zero unread");
    assert!(
        snap.items.iter().all(|item| item.read),
        "every row reads, the gap rows included"
    );
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    assert_eq!(
        reloaded.snapshot(NOW).expect("the reload reads back"),
        snap,
        "the read state persists"
    );
}

// ── 6: whole-batch prevalidation ───────────────────────────────────────

/// A late cross-target gap context refuses the WHOLE batch before any
/// write, and a gap row carrying a context refuses the same way.
#[test]
fn inbox_store_a_late_cross_target_gap_refuses_the_whole_batch() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    let approval = &events[0];
    let offline = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::Offline)
        .expect("the pipeline's offline row");
    let gap_row = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::Gap)
        .expect("the pipeline's gap row");
    let foreign_gap = close_gap(
        "fixture-stage",
        Some(NOW - 4 * CADENCE),
        NOW,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        NOW,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");
    let own_gap = close_gap(
        TARGET,
        Some(NOW - 4 * CADENCE),
        NOW,
        CADENCE,
        Some(CapturedCause::capture_not_running()),
        NOW,
    )
    .expect("the declared span closes")
    .expect("into a gap fact");

    // First row valid, second row carries the foreign gap: the whole
    // batch refuses before anything is written.
    let err = store
        .append_batch(
            &[
                AppendInput {
                    event: approval,
                    after_gap: None,
                    registration: None,
                },
                AppendInput {
                    event: offline,
                    after_gap: Some(&foreign_gap),
                    registration: None,
                },
            ],
            NOW,
        )
        .expect_err("a cross-target context refuses the batch");
    assert_eq!(err, InboxError::InvalidInput, "the coded input refusal");
    assert!(
        !file_of(dir.path(), key_of(&KEY_A).hex()).exists(),
        "no file was ever published"
    );
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert!(snap.items.is_empty(), "nothing was published");

    // A gap row itself never carries a historical gap.
    let err = store
        .append(
            AppendInput {
                event: gap_row,
                after_gap: Some(&own_gap),
                registration: None,
            },
            NOW,
        )
        .expect_err("a gap row takes no context");
    assert_eq!(err, InboxError::InvalidInput, "the coded input refusal");
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert!(snap.items.is_empty(), "still nothing published");

    // The same own-target context on the non-gap row is the positive base.
    let outcome = store
        .append(
            AppendInput {
                event: offline,
                after_gap: Some(&own_gap),
                registration: None,
            },
            NOW,
        )
        .expect("a same-target context lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));
}

// ── 7: retention ───────────────────────────────────────────────────────

/// The thirty-day boundary expires exactly at the duration, a backwards
/// clock and epoch zero retain, `u64::MAX` arithmetic never overflows,
/// the pruning persists, and the counter stays monotonic over an emptied
/// collection.
#[test]
fn inbox_store_thirty_day_boundary_future_clock_and_max_arithmetic() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    let approval = &events[0];
    let outcome = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the row lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));

    // One millisecond inside the window: retained.
    let snap = store
        .snapshot(NOW + THIRTY_DAYS - 1)
        .expect("the boundary-1 read answers");
    assert_eq!(snap.items.len(), 1, "age below the duration is retained");
    // Exactly at the duration: expired, and the pruning persists.
    let snap = store
        .snapshot(NOW + THIRTY_DAYS)
        .expect("the boundary read answers");
    assert!(snap.items.is_empty(), "age at the duration expires");
    let bytes = file_bytes(dir.path(), key_of(&KEY_A).hex());
    let oracle: serde_json::Value = serde_json::from_slice(&bytes).expect("the oracle parses");
    assert_eq!(oracle["entries"].as_array().expect("texts").len(), 0);
    assert_eq!(oracle["nextSequence"], 1, "the counter never resets");

    // A backwards clock retains the future entry; epoch zero retains it.
    let outcome = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW + 1_000,
        )
        .expect("the fresh identity re-enters with a new sequence");
    assert_eq!(
        outcome,
        AppendOutcome::Inserted(InboxId("inbox-2".into())),
        "the expired identity may re-enter, the counter continues"
    );
    let snap = store
        .snapshot(NOW + 500)
        .expect("the backwards clock read answers");
    assert_eq!(
        snap.items.len(),
        1,
        "a future entry is retained, not clamped"
    );
    let snap = store.snapshot(0).expect("the epoch-zero read answers");
    assert_eq!(snap.items.len(), 1, "everything is in the future at zero");
    // The maximum arithmetic: every checked subtraction stays checked.
    let snap = store.snapshot(u64::MAX).expect("the max read answers");
    assert!(
        snap.items.is_empty(),
        "the oldest age expires without overflow"
    );
}

// ── 8: the cap ─────────────────────────────────────────────────────────

/// Two thousand and one real reach facts append in ONE batch: the oldest
/// row is cap-discarded inside the batch (no id shown for it), the full
/// collection persists, and a fresh store reloads all two thousand.
#[test]
fn inbox_store_cap_two_thousand_discards_within_one_batch_and_reloads_full() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    // Non-reach bulk: reach facts would fold into one row (WI-797), and
    // this test is the cap's, not the fold's.
    let facts = degraded_facts(0, 2001);
    let outcomes = append_all(&store, &facts, NOW).expect("the one batch commits");
    assert_eq!(outcomes.len(), 2001, "one outcome per input");
    assert_eq!(
        outcomes[0],
        AppendOutcome::Discarded,
        "the oldest row was cap-discarded"
    );
    for (index, outcome) in outcomes[1..].iter().enumerate() {
        let expected = InboxId(format!("inbox-{}", index + 2));
        assert_eq!(outcome, &AppendOutcome::Inserted(expected), "row retained");
    }
    let snap = store.snapshot(NOW).expect("the full store reads back");
    assert_eq!(snap.items.len(), 2000, "exactly the cap");
    assert_eq!(snap.unread, 2000, "all reach rows are unread non-gaps");
    let ids: BTreeSet<String> = snap.items.iter().map(|i| i.id.0.clone()).collect();
    assert!(!ids.contains("inbox-1"), "the discarded row is absent");
    assert_eq!(ids.len(), 2000, "every minted id is present once");

    drop(store);
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    let again = reloaded
        .snapshot(NOW)
        .expect("the full-cap reload reads back");
    assert_eq!(again, snap, "the full-cap persisted store reloads whole");
}

/// Read rows evict first, and unread Approval/BackupFailed rows outlive
/// their ordinary unread neighbours — over real producer rows only.
#[test]
fn inbox_store_read_rows_evict_first_and_unread_critical_rows_last() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    let approval = &events[0];
    let backup_failed = events
        .iter()
        .find(|e| e.identity().kind() == InboxKind::BackupFailed)
        .expect("the pipeline's backup-failed row");
    // Non-reach bulk: reach facts would fold into one row (WI-797), and
    // this test is the keep-priority's, not the fold's.
    let facts = degraded_facts(0, 2000);

    // One batch: the two critical rows first, then two thousand ordinary
    // rows. Two evictions happen inside the batch — and they take the
    // ORDINARY rows, never the critical ones.
    let mut inputs = vec![
        AppendInput {
            event: approval,
            after_gap: None,
            registration: None,
        },
        AppendInput {
            event: backup_failed,
            after_gap: None,
            registration: None,
        },
    ];
    inputs.extend(facts.iter().map(|event| AppendInput {
        event,
        after_gap: None,
        registration: None,
    }));
    let outcomes = store
        .append_batch(&inputs, NOW)
        .expect("the one batch commits");
    assert_eq!(outcomes.len(), 2002, "one outcome per input");
    assert_eq!(
        outcomes[0],
        AppendOutcome::Inserted(InboxId("inbox-1".into()))
    );
    assert_eq!(
        outcomes[1],
        AppendOutcome::Inserted(InboxId("inbox-2".into()))
    );
    assert_eq!(
        outcomes[2],
        AppendOutcome::Discarded,
        "ordinary row evicted"
    );
    assert_eq!(
        outcomes[3],
        AppendOutcome::Discarded,
        "ordinary row evicted"
    );
    let snap = store.snapshot(NOW).expect("the full store reads back");
    assert_eq!(snap.items.len(), 2000, "exactly the cap");
    let kinds: std::collections::HashSet<InboxKind> =
        snap.items.iter().map(|item| item.kind).collect();
    assert!(
        kinds.contains(&InboxKind::Approval) && kinds.contains(&InboxKind::BackupFailed),
        "the unread critical rows outlive ordinary unread rows"
    );

    // Read rows evict first: read the five hundred oldest ids, then add
    // one hundred fresh rows — the read rows leave, the unread stay.
    let read_ids: Vec<InboxId> = (5..=504)
        .map(|sequence| InboxId(format!("inbox-{sequence}")))
        .collect();
    store
        .mark(&read_ids, true, NOW)
        .expect("ordinary rows mark read");
    let more_facts = degraded_facts(2000, 100);
    let outcomes = append_all(&store, &more_facts, NOW + 1_000).expect("the next batch commits");
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, AppendOutcome::Inserted(_))),
        "fresh rows land under the cap's eviction pressure"
    );
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(snap.items.len(), 2000, "still exactly the cap");
    let read_left = snap.items.iter().filter(|item| item.read).count();
    assert_eq!(read_left, 400, "exactly the hundred oldest read rows left");
    let ids: BTreeSet<String> = snap.items.iter().map(|i| i.id.0.clone()).collect();
    for sequence in 5..=104 {
        assert!(
            !ids.contains(&format!("inbox-{sequence}")),
            "the oldest read rows left first: inbox-{sequence} remains"
        );
    }
    assert!(
        ids.contains("inbox-105"),
        "the newer read rows survived: no unread row was evicted"
    );
    for sequence in [1, 2] {
        assert!(
            ids.contains(&format!("inbox-{sequence}")),
            "the unread critical rows survive eviction pressure"
        );
    }
    drop(store);
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    assert_eq!(
        reloaded.snapshot(NOW).expect("the reload reads back"),
        snap,
        "the post-eviction store reloads whole"
    );
}

// ── 9: counter exhaustion ──────────────────────────────────────────────

/// A counter at `u64::MAX` refuses the very next append, and a batch that
/// would exhaust mid-way refuses WHOLE before publishing its earlier
/// candidates — the installed bytes stay exactly as they were.
#[test]
fn inbox_store_counter_max_refuses_whole_batch_before_anything_publishes() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");

    // The positive base: a real event's ORIGINAL entry text, embedded in
    // an otherwise-valid file.
    let approval = CapturedEvent::capture(
        items_pipeline::pipeline()
            .iter()
            .find(|d| d.kind() == InboxKind::Approval)
            .expect("the approval draft"),
    );
    let event_text = String::from_utf8(approval.checkpoint().expect("a real record encodes"))
        .expect("the record text is UTF-8");
    let escaped = serde_json::to_string(&event_text).expect("the text escapes");
    let entry = |sequence: u64| {
        format!(
            r#"{{"sequence":{sequence},"at":{NOW},"read":false,"event":{escaped},"afterGap":null,"registration":null}}"#
        )
    };
    let frame = |next: u64, entries: &[String], version: u64, store: &str| {
        let entries = serde_json::to_string(entries).expect("the entry texts escape");
        format!(
            r#"{{"version":{version},"storeKey":"{store}","nextSequence":{next},"entries":{entries}}}"#
        )
    };
    let valid = frame(u64::MAX - 1, &[entry(1)], 1, key.hex());
    let installed = install_fixture(dir.path(), key.hex(), &valid);
    let snap = store.snapshot(NOW).expect("the positive base loads");
    assert_eq!(
        snap.items.len(),
        1,
        "the otherwise-valid base preconditions hold"
    );

    // One mint reaches MAX; the SECOND mint overflows and refuses the
    // whole batch before anything is published. Two distinct NON-reach
    // events: neither folds, so both must mint.
    let events = captured_thirteen();
    let facts = [&events[1], &events[2]];
    let inputs: Vec<AppendInput> = facts
        .iter()
        .map(|event| AppendInput {
            event,
            after_gap: None,
            registration: None,
        })
        .collect();
    let err = store
        .append_batch(&inputs, NOW)
        .expect_err("the counter exhausts mid-batch");
    assert_eq!(err, InboxError::SequenceOverflow, "the coded exhaustion");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed,
        "the installed bytes are untouched"
    );
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(snap.items.len(), 1, "no candidate of the batch published");

    // A single append at the very top refuses the same way.
    let top = frame(u64::MAX, &[], 1, key.hex());
    let installed = install_fixture(dir.path(), key.hex(), &top);
    let err = store
        .append(
            AppendInput {
                event: &approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("the counter is exhausted");
    assert_eq!(err, InboxError::SequenceOverflow, "the coded exhaustion");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed,
        "bytes untouched"
    );
}

// ── 10: corrupt and foreign files ──────────────────────────────────────

/// Every structural refusal — corrupt roots, corrupt entries, missing
/// required-nullable keys, backwards gaps, unknown versions, foreign
/// stores, duplicates and oversize — answers its coded unit with the
/// installed bytes unchanged and never an empty store; each refusal's
/// positive base is proven first.
#[test]
fn inbox_store_corrupt_and_foreign_files_refuse_whole_with_positive_base_first() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let approval = CapturedEvent::capture(
        items_pipeline::pipeline()
            .iter()
            .find(|d| d.kind() == InboxKind::Approval)
            .expect("the approval draft"),
    );
    let gap_event = CapturedEvent::capture(
        items_pipeline::pipeline()
            .iter()
            .find(|d| d.kind() == InboxKind::Gap)
            .expect("the gap draft"),
    );
    let event_text = String::from_utf8(approval.checkpoint().expect("a real record encodes"))
        .expect("the record text is UTF-8");
    let gap_text = String::from_utf8(gap_event.checkpoint().expect("a real record encodes"))
        .expect("the record text is UTF-8");
    let escaped = serde_json::to_string(&event_text).expect("the text escapes");
    let gap_escaped = serde_json::to_string(&gap_text).expect("the text escapes");

    let entry = |sequence: u64, event: &str, gap: Option<&str>, reg: Option<&str>| {
        let gap = gap.unwrap_or("null");
        let reg = reg.unwrap_or("null");
        format!(
            r#"{{"sequence":{sequence},"at":{NOW},"read":false,"event":{event},"afterGap":{gap},"registration":{reg}}}"#
        )
    };
    let frame = |next: u64, entries: &[String], version: u64, store: &str| {
        let entries = serde_json::to_string(entries).expect("the entry texts escape");
        format!(
            r#"{{"version":{version},"storeKey":"{store}","nextSequence":{next},"entries":{entries}}}"#
        )
    };
    let good_gap = r#"{"from":5,"to":10,"reason":"locked"}"#;
    let backward_gap = r#"{"from":10,"to":5,"reason":"locked"}"#;
    let good_reg = r#"{"application":"shop-1","environment":null}"#;
    let reg_missing_key = r#"{"application":"shop-1"}"#;

    // The positive base first: the exact frame shape loads.
    let installed_base = install_fixture(
        dir.path(),
        key.hex(),
        &frame(1, &[entry(1, &escaped, None, None)], 1, key.hex()),
    );
    let snap = store.snapshot(NOW).expect("the positive base loads");
    assert_eq!(snap.items.len(), 1, "the valid file's one row");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed_base,
        "the positive base reads its own bytes"
    );

    let keyed = |body: &str| body.replace("KEY", key.hex());
    let refuses = |store: &InboxStore, fixture: &str, expected: InboxError, what: &str| {
        let _: serde_json::Value =
            serde_json::from_str(fixture).expect("a structural counterfactual must be valid JSON");
        let installed = install_fixture(dir.path(), key.hex(), fixture);
        let err = store.snapshot(NOW).expect_err(what);
        assert_eq!(err, expected, "{what}");
        let actual_error = format!("{err:?}");
        assert!(
            !actual_error.contains(JWT_MARKER) && !actual_error.contains(KUBE_MARKER),
            "the actual coded error echoes no seeded payload"
        );
        assert_eq!(
            file_bytes(dir.path(), key.hex()),
            installed,
            "{what}: bytes unchanged"
        );
    };

    // Deliberately malformed input is separate from valid-JSON schema
    // counterfactuals, so it cannot masquerade as a strictness proof.
    let malformed = install_fixture(dir.path(), key.hex(), "not-json-at-all");
    let err = store.snapshot(NOW).expect_err("malformed JSON refuses");
    assert_eq!(err, InboxError::InvalidEncoding);
    assert_eq!(file_bytes(dir.path(), key.hex()), malformed);
    refuses(&store, "[]", InboxError::InvalidEncoding, "an array root");
    let positional_root = format!(
        r#"[1,"{}",1,{}]"#,
        key.hex(),
        serde_json::to_string(&vec![entry(1, &escaped, None, None)])
            .expect("the otherwise-valid entry texts escape")
    );
    refuses(
        &store,
        &positional_root,
        InboxError::InvalidEncoding,
        "a full otherwise-valid positional root",
    );
    let positional_entry = format!(r#"[1,{NOW},false,{escaped},null,null]"#);
    let array_oracle: serde_json::Value =
        serde_json::from_str(&positional_entry).expect("the full entry array is valid JSON");
    assert_eq!(array_oracle.as_array().expect("an array").len(), 6);
    refuses(
        &store,
        &frame(1, &[positional_entry], 1, key.hex()),
        InboxError::InvalidEncoding,
        "a full otherwise-valid positional entry",
    );
    refuses(
        &store,
        &keyed(r#"{"version":1,"storeKey":"KEY","nextSequence":1}"#),
        InboxError::InvalidEncoding,
        "a missing key",
    );
    refuses(
        &store,
        &keyed(r#"{"version":1,"storeKey":"KEY","nextSequence":1,"entries":[],"extra":1}"#),
        InboxError::InvalidEncoding,
        "an unknown key",
    );
    let base = frame(1, &[entry(1, &escaped, None, None)], 1, key.hex());
    let mut seeded_root = base.clone();
    seeded_root.insert_str(
        seeded_root.len() - 1,
        &format!(
            ",{}:{}",
            serde_json::to_string(JWT_SEED).expect("the synthetic unknown key escapes"),
            serde_json::to_string(KUBE_SEED).expect("the synthetic value escapes")
        ),
    );
    let mut seeded_oracle: serde_json::Value =
        serde_json::from_str(&seeded_root).expect("the seeded fixture must be valid JSON");
    assert_eq!(
        seeded_oracle
            .as_object_mut()
            .expect("a named root")
            .remove(JWT_SEED),
        Some(serde_json::Value::String(KUBE_SEED.to_string())),
        "the actual input carries both synthetic seeds"
    );
    assert_eq!(
        seeded_oracle,
        serde_json::from_str::<serde_json::Value>(&base).expect("the positive base is valid"),
        "all ordinary fields stay unchanged"
    );
    refuses(
        &store,
        &seeded_root,
        InboxError::InvalidEncoding,
        "a seeded unknown key in an otherwise-valid root",
    );
    refuses(
        &store,
        &keyed(r#"{"version":1,"version":1,"storeKey":"KEY","nextSequence":1,"entries":[]}"#),
        InboxError::InvalidEncoding,
        "a duplicate key",
    );
    refuses(
        &store,
        &frame(1, &[], 3, key.hex()),
        InboxError::UnsupportedVersion,
        "an unknown version",
    );
    // The combined frame's own exact shape (WI-803): a version 2 root
    // carries its observations array — missing and null refuse as the
    // coded encoding refusal.
    refuses(
        &store,
        &keyed(r#"{"version":2,"storeKey":"KEY","nextSequence":1,"entries":[]}"#),
        InboxError::InvalidEncoding,
        "a version 2 root without observations",
    );
    refuses(
        &store,
        &keyed(
            r#"{"version":2,"storeKey":"KEY","nextSequence":1,"entries":[],"observations":null}"#,
        ),
        InboxError::InvalidEncoding,
        "a version 2 root with null observations",
    );
    refuses(
        &store,
        &keyed(r#"{"version":1,"storeKey":"KEY","nextSequence":1,"entries":[],"observations":[]}"#),
        InboxError::InvalidEncoding,
        "a version 1 root carrying an observations key",
    );
    refuses(
        &store,
        &frame(1, &[], 1, "ffffffffffffffff"),
        InboxError::StoreMismatch,
        "a foreign store key",
    );
    refuses(
        &store,
        &frame(1, &["x".to_string()], 1, key.hex()),
        InboxError::InvalidEncoding,
        "an entry text that is not JSON",
    );
    refuses(
        &store,
        &frame(1, &[entry(0, &escaped, None, None)], 1, key.hex()),
        InboxError::InvalidState,
        "a zero sequence",
    );
    refuses(
        &store,
        &frame(1, &[entry(2, &escaped, None, None)], 1, key.hex()),
        InboxError::InvalidState,
        "a sequence beyond the counter",
    );
    let corrupt_event_text = serde_json::to_string("{}").expect("the corrupt child text escapes");
    let corrupt_event_entry = entry(1, &corrupt_event_text, None, None);
    let corrupt_event_oracle: serde_json::Value =
        serde_json::from_str(&corrupt_event_entry).expect("the outer entry is valid JSON");
    assert_eq!(
        corrupt_event_oracle["event"].as_str(),
        Some("{}"),
        "the corrupt child fixture must keep event a String"
    );
    refuses(
        &store,
        &frame(1, &[corrupt_event_entry], 1, key.hex()),
        InboxError::InvalidEncoding,
        "a corrupt event text",
    );
    refuses(
        &store,
        &frame(
            2,
            &[
                entry(1, &escaped, None, None),
                entry(1, &escaped, None, None),
            ],
            1,
            key.hex(),
        ),
        InboxError::InvalidState,
        "a duplicate sequence",
    );
    refuses(
        &store,
        &frame(
            2,
            &[
                entry(1, &escaped, None, None),
                entry(2, &escaped, None, None),
            ],
            1,
            key.hex(),
        ),
        InboxError::InvalidState,
        "a duplicate identity",
    );

    // The gap-context positive base, then its refusals. A gap context
    // rides a NON-GAP row (read:true is not required for it), and the
    // entry's afterGap field carries the gap DTO as an escaped JSON
    // string, exactly as the file carries it.
    let with_gap = |sequence: u64, read: bool, event: &str, gap: &str| {
        let gap = serde_json::to_string(gap).expect("the gap text escapes");
        format!(
            r#"{{"sequence":{sequence},"at":{NOW},"read":{read},"event":{event},"afterGap":{gap},"registration":null}}"#
        )
    };
    let installed_gap_base = install_fixture(
        dir.path(),
        key.hex(),
        &frame(2, &[with_gap(1, false, &escaped, good_gap)], 1, key.hex()),
    );
    let snap = store.snapshot(NOW).expect("the gap positive base loads");
    assert_eq!(snap.items.len(), 1, "the valid gap context's one row");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed_gap_base,
        "the positive base reads its own bytes"
    );
    refuses(
        &store,
        &frame(
            2,
            &[with_gap(1, false, &escaped, r#"[5,10,"locked"]"#)],
            1,
            key.hex(),
        ),
        InboxError::InvalidEncoding,
        "a full otherwise-valid positional gap context",
    );
    refuses(
        &store,
        &frame(
            2,
            &[with_gap(1, false, &escaped, backward_gap)],
            1,
            key.hex(),
        ),
        InboxError::InvalidState,
        "a backwards gap",
    );
    refuses(
        &store,
        &frame(
            2,
            &[with_gap(
                1,
                false,
                &escaped,
                r#"{"from":5,"to":10,"reason":"why"}"#,
            )],
            1,
            key.hex(),
        ),
        InboxError::InvalidEncoding,
        "an unknown gap reason label",
    );
    let no_gap_key = format!(
        r#"{{"sequence":1,"at":{NOW},"read":false,"event":{escaped},"registration":null}}"#
    );
    refuses(
        &store,
        &frame(2, &[no_gap_key], 1, key.hex()),
        InboxError::InvalidEncoding,
        "a missing required-nullable key",
    );
    let no_registration_key =
        format!(r#"{{"sequence":1,"at":{NOW},"read":false,"event":{escaped},"afterGap":null}}"#);
    refuses(
        &store,
        &frame(1, &[no_registration_key], 1, key.hex()),
        InboxError::InvalidEncoding,
        "a missing required-nullable registration key",
    );

    // The registration positive base, then its refusal; the registration
    // text rides as an escaped JSON string, exactly as the file carries it.
    let reg_text = serde_json::to_string(good_reg).expect("the registration text escapes");
    let reg_entry = entry(1, &escaped, None, Some(&reg_text));
    let installed_reg_base =
        install_fixture(dir.path(), key.hex(), &frame(1, &[reg_entry], 1, key.hex()));
    let snap = store.snapshot(NOW).expect("the registration base loads");
    assert_eq!(snap.items.len(), 1, "the valid registration's one row");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed_reg_base,
        "the positive base reads its own bytes"
    );
    let reg_bad_text = serde_json::to_string(reg_missing_key).expect("the text escapes");
    let reg_bad = entry(1, &escaped, None, Some(&reg_bad_text));
    refuses(
        &store,
        &frame(1, &[reg_bad], 1, key.hex()),
        InboxError::InvalidEncoding,
        "a registration missing its nullable key",
    );
    let no_application = serde_json::to_string(r#"{"environment":null}"#)
        .expect("the missing-application text escapes");
    refuses(
        &store,
        &frame(
            1,
            &[entry(1, &escaped, None, Some(&no_application))],
            1,
            key.hex(),
        ),
        InboxError::InvalidEncoding,
        "a registration missing its required-nullable application",
    );
    let positional_registration =
        serde_json::to_string(r#"["shop-1",null]"#).expect("the full registration array escapes");
    refuses(
        &store,
        &frame(
            1,
            &[entry(1, &escaped, None, Some(&positional_registration))],
            1,
            key.hex(),
        ),
        InboxError::InvalidEncoding,
        "a full otherwise-valid positional registration",
    );

    // An unread gap row, and a gap row with a found-after of itself
    // (read as the gap semantics would force, yet still refused).
    let unread_gap = format!(
        r#"{{"sequence":1,"at":{NOW},"read":false,"event":{gap_escaped},"afterGap":null,"registration":null}}"#
    );
    refuses(
        &store,
        &frame(1, &[unread_gap], 1, key.hex()),
        InboxError::InvalidState,
        "an unread gap row",
    );
    let gap_with_gap = with_gap(1, true, &gap_escaped, good_gap);
    refuses(
        &store,
        &frame(2, &[gap_with_gap], 1, key.hex()),
        InboxError::InvalidState,
        "a gap row carrying a found-after of itself",
    );

    // The technical ceiling: the bounded read refuses before any parse.
    let oversized = format!("a{}", "b".repeat(64 * 1024 * 1024));
    let installed = install_fixture(dir.path(), key.hex(), &oversized);
    let err = store.snapshot(NOW).expect_err("the ceiling refuses");
    assert_eq!(err, InboxError::TooLarge, "the coded ceiling");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed,
        "bytes unchanged"
    );
}

// ── 11: owned paths ────────────────────────────────────────────────────

/// The owned paths stay owner-only through creation and replace, a wide
/// file refuses although `is_private` would say true, a foreign owner and
/// an owned symlink refuse without touching what they point at, and an
/// unknown notifier child is validated, never healed. Mode/symlink
/// specifics are Unix; the portable parent shapes have their own test.
#[cfg(unix)]
#[test]
fn inbox_store_owned_paths_stay_owner_only_and_refuse_wide_foreign_or_linked() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    assert_eq!(mode_of(dir.path()), 0o700, "the root stayed 0700");
    let notifier = dir.path().join("notifier");
    assert_eq!(
        mode_of(&notifier),
        0o700,
        "the notifier child is owner-only"
    );

    let events = captured_thirteen();
    append_all(&store, &events, NOW).expect("the batch commits");
    let path = file_of(dir.path(), key.hex());
    assert_eq!(mode_of(&path), 0o600, "the file is owner-only");
    append_all(&store, &events[..1], NOW + 1).expect("the replace commits");
    assert_eq!(
        mode_of(&path),
        0o600,
        "the replace keeps the file owner-only"
    );

    // A wide file: refused although Control::is_private answers true.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
        .expect("the test widens the owned file");
    {
        let _shared_group = cli_core::owner_only::pretend::group_alone(false);
        let control = cli_core::owner_only::control(&path).expect("the control reads");
        assert!(
            control.is_private(),
            "the test's premise: is_private says true at 0644"
        );
        let before = file_bytes(dir.path(), key.hex());
        let err = store.snapshot(NOW).expect_err("a wide file refuses");
        assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
        assert_eq!(file_bytes(dir.path(), key.hex()), before, "bytes unchanged");
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("the test restores the mode");

    // A foreign owner (the existing pretend seam, on the owned path only).
    {
        let _foreign = cli_core::owner_only::pretend::foreign_owner(&path);
        let before = file_bytes(dir.path(), key.hex());
        let err = store.snapshot(NOW).expect_err("a foreign owner refuses");
        assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
        assert_eq!(file_bytes(dir.path(), key.hex()), before, "bytes unchanged");
    }

    // An owned symlink to an owned file, both inside the fixture root.
    let decoy = notifier.join("decoy.json");
    std::fs::write(&decoy, b"decoy-bytes").expect("the owned decoy");
    std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o600))
        .expect("the decoy stays confidential");
    std::fs::remove_file(&path).expect("the test moves the store file aside");
    std::os::unix::fs::symlink(&decoy, &path).expect("the owned symlink");
    let err = store.snapshot(NOW).expect_err("a symlink leaf refuses");
    assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
    assert_eq!(
        std::fs::read(&decoy).expect("the decoy untouched"),
        b"decoy-bytes",
        "the pointed-at file was never read or modified"
    );
    drop(store);

    // A pre-existing wide notifier child is refused, never healed.
    let dir2 = owned_root();
    std::fs::create_dir(dir2.path().join("notifier")).expect("the test's wide child");
    std::fs::set_permissions(
        dir2.path().join("notifier"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("the test widens its own child");
    let err = InboxStore::new(dir2.path(), key.clone())
        .err()
        .expect("a wide notifier child refuses the open");
    assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
    assert_eq!(
        mode_of(&dir2.path().join("notifier")),
        0o755,
        "nothing was tightened or deleted"
    );

    // A notifier child that is a plain file refuses; so does a file or a
    // symlink in the trusted root's place.
    let dir3 = owned_root();
    std::fs::write(dir3.path().join("notifier"), b"a file").expect("the plain file");
    let err = InboxStore::new(dir3.path(), key.clone())
        .err()
        .expect("a plain file in the notifier's place refuses");
    assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
    let dir4 = tempfile::tempdir().expect("a plain fixture root");
    std::fs::write(dir4.path().join("as-file"), b"a file").expect("the plain file");
    let err = InboxStore::new(&dir4.path().join("as-file"), key.clone())
        .err()
        .expect("a file in the root's place refuses");
    assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
}

// ── 12: the post-rename fault ──────────────────────────────────────────

/// The existing directory-sync seam fails an actual append AFTER the
/// rename published the bytes: the error answers, a fresh store sees the
/// valid commit, the same event's retry dedupes to the same id, and the
/// next unique event mints the next sequence. (The seam is Unix-only.)
#[cfg(unix)]
#[test]
fn inbox_store_post_rename_sync_error_publishes_then_fresh_reload_dedupes() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let facts = flap_facts(3, 0);
    let outcome = store
        .append(
            AppendInput {
                event: &facts[0],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the first append commits");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));

    cli_core::fsutil::testing::fail_next_dir_sync();
    let err = store
        .append(
            AppendInput {
                event: &facts[1],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, InboxError::Io(ErrorKind::Other)),
        "the typed helper error: {err:?}"
    );

    // A fresh store over the same owned bytes: the published commit is
    // exactly what is there — no rollback, no lost row. The back-online
    // fact had already FOLDED into the persisted episode row (WI-797), so
    // the durable bytes carry the fold: one row, the current state on it.
    drop(store);
    let fresh = InboxStore::new(dir.path(), key.clone()).expect("the store reopens");
    let snap = fresh.snapshot(NOW).expect("the fresh reload reads back");
    assert_eq!(snap.items.len(), 1, "the folded episode row is there");
    assert_eq!(snap.items[0].id, InboxId("inbox-1".into()));
    assert_eq!(
        snap.items[0].kind,
        InboxKind::BackOnline,
        "the published current state rode the fold"
    );

    // The retry of the SAME actual event dedupes to the same row — the
    // absorbed replay never recounts, re-unreads or doubles the fold.
    let outcome = fresh
        .append(
            AppendInput {
                event: &facts[1],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the retry answers");
    assert_eq!(outcome, AppendOutcome::Duplicate(InboxId("inbox-1".into())));
    assert_eq!(
        fresh.snapshot(NOW).expect("reads back").items.len(),
        1,
        "no extra row"
    );

    // The next unique NON-reach event mints the next sequence.
    let mut events = captured_thirteen();
    let approval = events.remove(0);
    let outcome = fresh
        .append(
            AppendInput {
                event: &approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the unique event lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-2".into())));
}

/// A failing write is a coded error — never a known-empty fallback: the
/// previous collection still answers whole from the owned bytes. The
/// chmod'd-closed folder is Unix territory.
#[cfg(unix)]
#[test]
fn inbox_store_a_failed_write_is_an_error_never_a_known_empty_fallback() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let events = captured_thirteen();
    append_all(&store, &events, NOW).expect("the batch commits");
    let before = store.snapshot(NOW).expect("reads back");
    assert_eq!(
        before.items.len(),
        12,
        "the folded thirteen are twelve rows"
    );

    let notifier = dir.path().join("notifier");
    std::fs::set_permissions(&notifier, std::fs::Permissions::from_mode(0o555))
        .expect("the test closes its own folder");
    let fresh = flap_facts(1, 7);
    let err = store
        .append(
            AppendInput {
                event: &fresh[0],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("the write fails against the closed folder");
    assert!(
        matches!(err, InboxError::NotConfidential),
        "the per-operation parent precheck refuses first: {err:?}"
    );
    std::fs::set_permissions(&notifier, std::fs::Permissions::from_mode(0o700))
        .expect("the test reopens its own folder");
    let after = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(
        after.items.len(),
        12,
        "the previous collection still answers"
    );
    assert_eq!(after, before, "unchanged by the failed write");
}

// ── 17: round-1 correction regressions ─────────────────────────────────

/// All four captured gap reasons store and reload as real historical
/// after-gap contexts on real producer rows — one distinct row per
/// reason, every span produced by the accepted capture/closer, never a
/// fabricated record or today's mode.
#[test]
fn inbox_store_all_four_gap_reasons_store_and_reload_on_real_rows() {
    let dir = owned_root();
    let store = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("the store opens");
    let events = captured_thirteen();
    // Four NON-reach rows (reach facts would fold into one row, WI-797),
    // each closing its own real captured gap.
    let chosen = [&events[0], &events[1], &events[2], &events[8]];
    let causes = [
        CapturedCause::capture_lock_pause(Some(true)).expect("a protected pause mints the token"),
        CapturedCause::capture_not_running(),
        CapturedCause::capture_store_refused(),
        CapturedCause::capture_target_off(),
    ];
    let reasons = [
        GapReason::Locked,
        GapReason::NotRunning,
        GapReason::StoreRefused,
        GapReason::TargetOff,
    ];
    let gaps: Vec<GapFact> = causes
        .iter()
        .zip(reasons)
        .map(|(cause, reason)| {
            let gap = close_gap(
                TARGET,
                Some(NOW - 4 * CADENCE),
                NOW,
                CADENCE,
                Some(*cause),
                NOW,
            )
            .expect("the declared span closes")
            .expect("into a gap fact");
            assert_eq!(gap.gap().reason, reason, "the captured reason");
            gap
        })
        .collect();
    let inputs: Vec<AppendInput> = chosen
        .iter()
        .zip(gaps.iter())
        .map(|(event, gap)| AppendInput {
            event,
            after_gap: Some(gap),
            registration: None,
        })
        .collect();
    let outcomes = store
        .append_batch(&inputs, NOW)
        .expect("the four contextual rows land");
    assert_all_inserted(&outcomes, 1, 4);
    let snap = store.snapshot(NOW).expect("the store reads back");
    assert_eq!(snap.items.len(), 4, "one row per reason context");
    let mut seen = std::collections::HashSet::new();
    for item in &snap.items {
        let gap = item.after_gap.expect("every row closes a gap");
        assert_eq!(gap.to - gap.from, 4 * CADENCE, "the declared span");
        seen.insert(gap.reason);
    }
    assert_eq!(seen.len(), 4, "exactly the four captured reasons");
    drop(store);
    let reloaded = InboxStore::new(dir.path(), key_of(&KEY_A)).expect("reopens");
    assert_eq!(
        reloaded.snapshot(NOW).expect("the reload reads back"),
        snap,
        "all four reasons reload whole"
    );
}

/// A private file already holding more than the cap refuses whole: the
/// two-thousand-entry positive base loads real producer records (valid
/// unique identities, timestamps and counter), and the two-thousand-and-
/// first valid entry refuses the load with the installed bytes unchanged —
/// no eviction repair, no truncation, no empty fallback.
#[test]
fn inbox_store_loaded_over_cap_refuses_and_positive_full_cap_loads() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let facts = flap_facts(2001, 0);
    let escaped: Vec<String> = facts
        .iter()
        .map(|event| {
            let text = String::from_utf8(event.checkpoint().expect("a real record encodes"))
                .expect("the record text is UTF-8");
            serde_json::to_string(&text).expect("the text escapes")
        })
        .collect();
    let entry = |sequence: usize, event: &str| {
        format!(
            r#"{{"sequence":{sequence},"at":{NOW},"read":false,"event":{event},"afterGap":null,"registration":null}}"#
        )
    };
    let frame = |next: u64, count: usize| {
        let entries: Vec<String> = (1..=count)
            .map(|sequence| entry(sequence, &escaped[sequence - 1]))
            .collect();
        let entries = serde_json::to_string(&entries).expect("the entry texts escape");
        format!(
            r#"{{"version":1,"storeKey":"{}","nextSequence":{next},"entries":{entries}}}"#,
            key.hex(),
        )
    };
    install_fixture(dir.path(), key.hex(), &frame(2000, 2000));
    let snap = store
        .snapshot(NOW)
        .expect("the positive full-cap base loads");
    assert_eq!(snap.items.len(), 2000, "two thousand valid rows load");
    let installed = install_fixture(dir.path(), key.hex(), &frame(2001, 2001));
    let err = store
        .snapshot(NOW)
        .expect_err("the two-thousand-and-first valid entry refuses the load");
    assert_eq!(err, InboxError::InvalidState, "the coded over-cap refusal");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        installed,
        "bytes unchanged"
    );
}

/// After a handle exists, the ROOT and notifier parent are revalidated
/// before EVERY load and persist: a later-widened root refuses every
/// operation, and a notifier child replaced by a symlink to ANOTHER owned
/// fixture's valid store (same key, different rows) refuses, both owned
/// files unchanged — no healing, no fallback empty. Mode/symlink
/// specifics are Unix; the portable parent shapes are a separate test.
#[cfg(unix)]
#[test]
fn inbox_store_unix_parents_revalidated_after_handle_exists() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let events = captured_thirteen();
    let approval = &events[0];
    store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the row lands");
    let before = file_bytes(dir.path(), key.hex());

    // A later-widened root — a WRITE widening to every account, the shape
    // any other account could exploit to plant or swap the child — refuses
    // every operation, nothing is healed. (WI-968: a root that is merely
    // readable and traversable stays supported; a root without the owner
    // traverse bit is the system's own denial, not this refusal.)
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777))
        .expect("the test widens its own root");
    let err = store
        .snapshot(NOW)
        .expect_err("a wide root refuses the read");
    assert_eq!(err, InboxError::NotConfidential);
    let err = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("a wide root refuses the write");
    assert_eq!(err, InboxError::NotConfidential);
    let err = store
        .mark(std::slice::from_ref(&InboxId("inbox-1".into())), true, NOW)
        .expect_err("a wide root refuses the mark");
    assert_eq!(err, InboxError::NotConfidential);
    let err = store
        .mark_all_read(NOW)
        .expect_err("a wide root refuses mark-all");
    assert_eq!(err, InboxError::NotConfidential);
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
        .expect("the test restores its own root");

    // The notifier child replaced by a symlink to ANOTHER owned fixture's
    // notifier child (same key, valid different rows) refuses; the
    // original store file (renamed aside) and the pointed-at store's file
    // both stay untouched.
    let other = owned_root();
    let other_store = InboxStore::new(other.path(), key.clone()).expect("the other store opens");
    other_store
        .append(
            AppendInput {
                event: &events[1],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the other row lands");
    let other_before = file_bytes(other.path(), key.hex());
    std::fs::rename(
        dir.path().join("notifier"),
        dir.path().join("notifier-moved"),
    )
    .expect("the test moves its own child aside");
    std::os::unix::fs::symlink(other.path().join("notifier"), dir.path().join("notifier"))
        .expect("the owned symlink");
    let err = store
        .snapshot(NOW)
        .expect_err("a symlinked notifier child refuses the read");
    assert_eq!(err, InboxError::NotConfidential);
    let err = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("a symlinked notifier child refuses the write");
    assert_eq!(err, InboxError::NotConfidential);
    assert_eq!(
        std::fs::read(
            dir.path()
                .join("notifier-moved")
                .join(format!("inbox-{}.json", key.hex()))
        )
        .expect("the original store file exists"),
        before,
        "the original store file was never touched"
    );
    assert_eq!(
        file_bytes(other.path(), key.hex()),
        other_before,
        "the pointed-at store was never touched"
    );
}

/// The portable parent shapes: a notifier child removed, or replaced by a
/// plain file, refuses every operation with the owned store file
/// untouched and no healing on ordinary operations.
#[test]
fn inbox_store_parent_removal_or_wrong_type_refuses_without_fallback() {
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let events = captured_thirteen();
    let approval = &events[0];
    store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the row lands");

    std::fs::remove_dir_all(dir.path().join("notifier")).expect("the test removes its own child");
    let err = store
        .snapshot(NOW)
        .expect_err("a missing notifier parent refuses the read");
    assert!(
        matches!(err, InboxError::Io(ErrorKind::NotFound)),
        "the typed missing-parent refusal: {err:?}"
    );
    let err = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("a missing notifier parent refuses the write");
    assert!(matches!(err, InboxError::Io(ErrorKind::NotFound)));
    let err = store
        .mark(std::slice::from_ref(&InboxId("inbox-1".into())), true, NOW)
        .expect_err("a missing notifier parent refuses the mark");
    assert!(matches!(err, InboxError::Io(ErrorKind::NotFound)));
    let err = store
        .mark_all_read(NOW)
        .expect_err("a missing notifier parent refuses mark-all");
    assert!(matches!(err, InboxError::Io(ErrorKind::NotFound)));
    assert!(
        !dir.path().join("notifier").exists(),
        "no healing on ordinary operations"
    );

    std::fs::write(dir.path().join("notifier"), b"a plain file")
        .expect("the test's own fixture file");
    let err = store
        .snapshot(NOW)
        .expect_err("a wrong-typed notifier parent refuses the read");
    assert_eq!(err, InboxError::NotConfidential, "the coded type refusal");
    let err = store
        .append(
            AppendInput {
                event: approval,
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect_err("the wrong-typed parent refuses the write too");
    assert_eq!(err, InboxError::NotConfidential);
}

/// Batch outcomes reflect the COMMITTED retained rows: a duplicate whose
/// referenced row is cap-evicted within the same batch — whether the row
/// was pre-existing or inserted earlier in the batch — reports
/// Discarded, never a dangling id absent from the committed snapshot; a
/// WI-797 fold answers the same way when its episode row evicts.
#[test]
fn inbox_store_duplicate_outcomes_track_committed_rows() {
    // In-batch: [real A, duplicate A, 2000 distinct ordinary rows].
    let dir = owned_root();
    let key = key_of(&KEY_A);
    let store = InboxStore::new(dir.path(), key.clone()).expect("the store opens");
    let a = degraded_facts(0, 1);
    let rest = degraded_facts(1, 2000);
    let mut inputs = vec![
        AppendInput {
            event: &a[0],
            after_gap: None,
            registration: None,
        },
        AppendInput {
            event: &a[0],
            after_gap: None,
            registration: None,
        },
    ];
    inputs.extend(rest.iter().map(|event| AppendInput {
        event,
        after_gap: None,
        registration: None,
    }));
    let outcomes = store
        .append_batch(&inputs, NOW)
        .expect("the one batch commits");
    assert_eq!(outcomes.len(), 2002, "one outcome per input");
    assert_eq!(outcomes[0], AppendOutcome::Discarded, "A not retained");
    assert_eq!(
        outcomes[1],
        AppendOutcome::Discarded,
        "the duplicate of an evicted row carries no dangling id"
    );
    let snap = store.snapshot(NOW).expect("the committed store reads back");
    assert_eq!(snap.items.len(), 2000, "exactly the cap");
    let ids: std::collections::BTreeSet<String> =
        snap.items.iter().map(|item| item.id.0.clone()).collect();
    assert!(!ids.contains("inbox-1"), "the evicted row is absent");
    for (index, outcome) in outcomes.iter().enumerate() {
        if let AppendOutcome::Inserted(id) = outcome {
            assert!(
                ids.contains(&id.0),
                "outcome {index} names a retained row: {}",
                id.0
            );
        }
    }

    // A FOLD whose episode row is cap-evicted within the same batch
    // carries no dangling id either (WI-797): the offline opens the last
    // slot, the back-online folds into it, and two thousand further mints
    // push the episode row itself out.
    let dir3 = owned_root();
    let store3 = InboxStore::new(dir3.path(), key_of(&KEY_A)).expect("the store opens");
    let fill = degraded_facts(2001, 2000);
    append_all(&store3, &fill, NOW).expect("the full collection lands");
    let episode = flap_facts(2, 0);
    let tail = degraded_facts(4001, 2000);
    let mut inputs3 = vec![
        AppendInput {
            event: &episode[0],
            after_gap: None,
            registration: None,
        },
        AppendInput {
            event: &episode[1],
            after_gap: None,
            registration: None,
        },
    ];
    inputs3.extend(tail.iter().map(|event| AppendInput {
        event,
        after_gap: None,
        registration: None,
    }));
    let outcomes = store3
        .append_batch(&inputs3, NOW)
        .expect("the pressure batch commits");
    assert_eq!(outcomes.len(), 2002, "one outcome per input");
    assert_eq!(
        outcomes[0],
        AppendOutcome::Discarded,
        "the opening offline's episode row was cap-evicted"
    );
    assert_eq!(
        outcomes[1],
        AppendOutcome::Discarded,
        "the fold of an evicted row carries no dangling id"
    );
    let snap = store3
        .snapshot(NOW)
        .expect("the committed store reads back");
    assert_eq!(snap.items.len(), 2000, "exactly the cap");
    let ids: BTreeSet<String> = snap.items.iter().map(|i| i.id.0.clone()).collect();
    assert!(
        !ids.contains("inbox-2001"),
        "the evicted episode row is absent: {:?}",
        ids.contains("inbox-2001")
    );
    for (index, outcome) in outcomes.iter().enumerate() {
        if let AppendOutcome::Inserted(id) | AppendOutcome::Absorbed(id) = outcome {
            assert!(
                ids.contains(&id.0),
                "outcome {index} names a retained row: {}",
                id.0
            );
        }
    }

    // Pre-existing A duplicated, then pressure-evicted by a fresh batch.
    let dir2 = owned_root();
    let store2 = InboxStore::new(dir2.path(), key_of(&KEY_B)).expect("the store opens");
    let outcome = store2
        .append(
            AppendInput {
                event: &a[0],
                after_gap: None,
                registration: None,
            },
            NOW,
        )
        .expect("the pre-existing row lands");
    assert_eq!(outcome, AppendOutcome::Inserted(InboxId("inbox-1".into())));
    let mut inputs2 = vec![AppendInput {
        event: &a[0],
        after_gap: None,
        registration: None,
    }];
    inputs2.extend(rest.iter().map(|event| AppendInput {
        event,
        after_gap: None,
        registration: None,
    }));
    let outcomes = store2
        .append_batch(&inputs2, NOW)
        .expect("the pressure batch commits");
    assert_eq!(
        outcomes[0],
        AppendOutcome::Discarded,
        "a pre-existing row's duplicate is not retained when the row evicts"
    );
    let snap = store2
        .snapshot(NOW)
        .expect("the committed store reads back");
    assert_eq!(snap.items.len(), 2000, "exactly the cap");
    let ids: std::collections::BTreeSet<String> =
        snap.items.iter().map(|item| item.id.0.clone()).collect();
    assert!(!ids.contains("inbox-1"), "the evicted row is absent");
    drop(store2);
    let reloaded = InboxStore::new(dir2.path(), key_of(&KEY_B)).expect("reopens");
    assert_eq!(
        reloaded.snapshot(NOW).expect("the reload reads back"),
        snap,
        "the committed outcomes reload whole"
    );
}
