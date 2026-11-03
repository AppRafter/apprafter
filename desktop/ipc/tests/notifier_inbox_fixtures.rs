// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-784: the genuine Rust-producer fixture channel for the unwired pure
//! Inbox UI. This file is a TEST-ONLY emitter and verifier: it mounts the
//! accepted [`items_pipeline`](self::items_pipeline) (the WI-783 item
//! projection's own test file) as a child module and reuses its ACTUAL public
//! pipeline — the real scripted reader seam, `read_sampled`, the actual
//! [`TargetEngine`](items_pipeline::engine::TargetEngine) trackers and the
//! pure Core fixture reads — so every row it publishes is real
//! [`items::render_item`](items_pipeline::items::render_item) output over an
//! actual [`EventDraft`](items_pipeline::engine::EventDraft), never a
//! hand-written business record and never a TypeScript rebuild. Mounting the
//! accepted file also runs its own fifteen item tests and the sixty-three
//! mounted redactor tests here; every test this file adds is named
//! `inbox_fixtures_*`, so the counts stay distinguishable.
//!
//! The published channel is deliberately small product test data, not a
//! generator framework: nineteen rows over two targets — the thirteen
//! pipeline kinds once each, four historical found-after rows (one per
//! captured [`GapReason`](apprafter_desktop_ipc::GapReason), applied to
//! non-gap drafts through the accepted public capture and
//! [`close_gap`](items_pipeline::gaps::close_gap)), and the second target's
//! two initial approvals produced by the actual
//! [`ApprovalTracker`](items_pipeline::approvals::ApprovalTracker) over a
//! RENAMED DECLARED Core fixture input. Ids, append stamps, read flags and
//! gap contexts are DECLARED caller fixture data, never claimed store
//! mints; no wall clock, environment, live cluster or user store is read.
//!
//! The Rust tests regenerate BOTH paired artifacts — the strict JSON pack
//! and the Biome-style TypeScript literal — from the actual typed values and
//! compare the EXACT committed bytes. On a mismatch or a missing file the
//! emitter writes its proposal ONLY under the gitignored
//! `desktop/target/wi784-fixture-proposal/` directory for inspection; the
//! proposal is applied by the harness patch (deliberate file edits), never
//! by a command, a formatter or a global generator writing the source tree.
//! No wire type, RPC, generated root, view, filter, handler or native
//! activation is added here, and no production module changes.

// The accepted WI-783 test file is mounted whole as a PUBLIC child module of
// this integration-test crate, the same way its own standalone target mounts
// the notifier modules publicly at its root: the public path keeps every
// mounted `pub` producer and re-export live, so no lint is suppressed
// anywhere. Integration-test reuse only — no production API, wire export or
// app-crate surface is created, and the mounted file itself is untouched
// beyond its authorized `pub(crate) fn pipeline` visibility.
#[path = "notifier_items.rs"]
pub mod items_pipeline;

use std::collections::{BTreeMap, HashSet};

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::status::{Section, StatusReport};
use apprafter_desktop_ipc::{GapReason, InboxId, InboxItem, InboxKind, NavigationSection};
use serde::Serialize;

use items_pipeline::approvals::ApprovalTracker;
use items_pipeline::engine::EventDraft;
use items_pipeline::gaps::{close_gap, CapturedCause, GapFact};
use items_pipeline::inputs::project_reading;
use items_pipeline::items::{render_item, RenderContext};
use items_pipeline::words;

/// The first target: the accepted pipeline's own declared target.
const PROD: &str = "fixture-prod";
/// The second target: the RENAMED declared Core fixture input's header — the
/// rename happens in the input, before any tracker or renderer runs, never
/// on a returned item.
const STAGE: &str = "fixture-stage";

/// The standard effective own cadence: 60 s, the strict 3× gap threshold.
const CADENCE: u64 = 60_000;
/// The historical span every found-after row closes: four cadences long,
/// strictly beyond the 3× threshold, ending at the row's own append stamp.
const GAP_SPAN_MS: u64 = 4 * CADENCE;

/// The declared fixture now: 2026-11-03T12:00:00Z, a safe JavaScript
/// integer. The root metadata carries it; nothing samples a clock.
const FIXTURE_NOW: u64 = 1_793_707_200_000;
/// The declared fixture window: thirty days back from [`FIXTURE_NOW`].
const THIRTY_DAYS: u64 = 30 * 24 * 60 * 60 * 1000;

/// The second producer's declared checked instant: 2026-11-03T10:00:00Z,
/// before both of its append stamps.
const STAGE_CHECKED_AT: u64 = 1_793_700_000_000;
/// The second producer's declared found instant, exactly as given.
const STAGE_FOUND_AT: u64 = 1_793_700_000_000;

/// The thirteen plain pipeline rows, each the caller-owned render of one
/// pipeline draft: `(kind, append stamp, read flag)`. The stamps span
/// today (2026-11-03), yesterday (2026-11-02) and two older days within
/// thirty (2026-10-20, 2026-10-16); the older-day rows are declared read.
/// The gap row's read flag is declared true and the renderer would force it
/// anyway (B39).
const PLAIN_ROWS: [(InboxKind, u64, bool); 13] = [
    (InboxKind::Approval, 1_793_706_300_000, false), // 2026-11-03T11:45Z
    (InboxKind::Degraded, 1_793_705_400_000, false), // 2026-11-03T11:30Z
    (InboxKind::Pressure, 1_793_700_300_000, false), // 2026-11-03T10:05Z
    (InboxKind::Platform, 1_793_697_300_000, false), // 2026-11-03T09:15Z
    (InboxKind::Update, 1_793_647_200_000, false),   // 2026-11-02T19:20Z
    (InboxKind::BackupFailed, 1_793_644_800_000, false), // 2026-11-02T18:40Z
    (InboxKind::IntegrityFailed, 1_793_644_740_000, false), // 2026-11-02T18:39Z
    (InboxKind::Offline, 1_793_606_700_000, false),  // 2026-11-02T08:05Z
    (InboxKind::Recovered, 1_792_505_400_000, true), // 2026-10-20T14:10Z
    (InboxKind::BackOnline, 1_792_505_340_000, true), // 2026-10-20T14:09Z
    (InboxKind::Backup, 1_792_486_800_000, true),    // 2026-10-20T09:00Z
    (InboxKind::Warn, 1_792_143_000_000, true),      // 2026-10-16T09:30Z
    (InboxKind::Gap, 1_792_137_600_000, true),       // 2026-10-16T08:00Z
];

/// The four historical found-after rows: `(kind, append stamp, cause
/// index)`, all declared read, one per captured cause in the frozen order —
/// locked, not running, store refused, notifications off. Each renders a
/// non-gap pipeline draft with its own closed [`GapFact`], so the body line
/// and the copied span come out of the accepted renderer, never formatting.
const AFTER_GAP_ROWS: [(InboxKind, u64, usize); 4] = [
    (InboxKind::Degraded, 1_792_136_700_000, 0), // 2026-10-16T07:45Z
    (InboxKind::Warn, 1_792_135_800_000, 1),     // 2026-10-16T07:30Z
    (InboxKind::BackOnline, 1_792_134_900_000, 2), // 2026-10-16T07:15Z
    (InboxKind::Platform, 1_792_134_000_000, 3), // 2026-10-16T07:00Z
];

/// The second target's append stamps, paired in order with the tracker's
/// facts (its BTreeMap orders `shop/shop-1` before `shop/shop-2`): today,
/// 2026-11-03T10:30Z and 10:29Z.
const STAGE_ROWS: [u64; 2] = [1_793_701_800_000, 1_793_701_740_000];

/// The whole frozen kind set, for the pack's own coverage guard.
const ALL_THIRTEEN: [InboxKind; 13] = [
    InboxKind::Approval,
    InboxKind::Degraded,
    InboxKind::Recovered,
    InboxKind::Platform,
    InboxKind::Pressure,
    InboxKind::Update,
    InboxKind::Backup,
    InboxKind::BackupFailed,
    InboxKind::IntegrityFailed,
    InboxKind::Warn,
    InboxKind::Offline,
    InboxKind::BackOnline,
    InboxKind::Gap,
];

/// The committed artifacts and the gitignored proposal directory, anchored
/// at this test crate's manifest (`desktop/ipc`).
const COMMITTED_JSON: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../src/ipc/mock/notifier-inbox-fixtures.json"
);
const COMMITTED_TS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../src/ipc/mock/notifier-inbox-fixtures.ts"
);
const PROPOSAL_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/wi784-fixture-proposal"
);

// ── The declared fixture producers ──────────────────────────────────────

/// The caller-owned render context of a fixture row, exactly as a later
/// inbox caller would hold it: an opaque id, an append stamp, a read flag
/// and an optional historical gap — all explicit fixture data.
fn context<'a>(id: &str, at: u64, read: bool, after_gap: Option<&'a GapFact>) -> RenderContext<'a> {
    RenderContext {
        id: InboxId(id.to_string()),
        at,
        read,
        after_gap,
        registration: None,
    }
}

/// The pipeline's one draft of the given kind, cloned whole — never edited.
fn draft_of(drafts: &[EventDraft], kind: InboxKind) -> EventDraft {
    let matches: Vec<&EventDraft> = drafts.iter().filter(|d| d.kind() == kind).collect();
    assert_eq!(matches.len(), 1, "exactly one pipeline draft of the kind");
    matches[0].clone()
}

/// The captured cause of the given frozen index, straight from the accepted
/// capture constructors — never a guessed reason.
fn captured_cause(index: usize) -> CapturedCause {
    match index {
        0 => CapturedCause::capture_lock_pause(Some(true))
            .expect("a protected pause mints the token"),
        1 => CapturedCause::capture_not_running(),
        2 => CapturedCause::capture_store_refused(),
        3 => CapturedCause::capture_target_off(),
        other => panic!("an unfrozen cause index: {other}"),
    }
}

/// The renamed declared Core fixture input for the second target: the pure
/// Core fixture read with its own header target renamed to [`STAGE`] and its
/// plans section set to two actual [`PendingPlan`]s — one classified, one
/// unclassified. The rename edits the INPUT, never a returned item.
fn stage_input() -> StatusReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.target.name = STAGE.to_string();
    report.plans = Section::Read {
        value: PendingPlans {
            plans: vec![
                PendingPlan {
                    namespace: Some("shop".to_string()),
                    name: Some("shop-1".to_string()),
                    classification: Some("destructive".to_string()),
                    created: Some("2026-10-01T09:00:00Z".to_string()),
                },
                PendingPlan {
                    namespace: Some("shop".to_string()),
                    name: Some("shop-2".to_string()),
                    classification: None,
                    created: Some("2026-11-01T09:00:00Z".to_string()),
                },
            ],
        },
    };
    report
}

/// The second target's two initial approval facts, produced by the ACTUAL
/// [`ApprovalTracker`] over the renamed input's first comparable read: both
/// facts carry B93's initial marker, and the renderer delegates their words
/// to the accepted `words::approval_words` copy.
fn stage_facts() -> Vec<items_pipeline::approvals::ApprovalFound> {
    let mut tracker = ApprovalTracker::new(STAGE);
    let batch = tracker
        .observe(
            &project_reading(&stage_input(), STAGE_CHECKED_AT),
            STAGE_FOUND_AT,
        )
        .expect("the reading answers for the tracker's own target");
    assert_eq!(
        batch.found.len(),
        STAGE_ROWS.len(),
        "both staged plans are news"
    );
    assert!(
        batch.found.iter().all(|found| found.initial),
        "the first comparable read marks its facts initial"
    );
    batch.found
}

/// One planned row: the draft to render, the caller's declared context, and
/// the optional historical gap as an index into the closed-gap table.
struct PlannedRow {
    draft: EventDraft,
    at: u64,
    read: bool,
    gap: Option<usize>,
}

/// The complete rendered rows of the fixture channel: the thirteen plain
/// pipeline renders, the four found-after renders over their own closed
/// gaps, and the second target's two initial approvals — sorted
/// newest-first (all stamps distinct) and given their declared opaque ids in
/// display order. Every row is the accepted renderer's own output.
fn fixture_items() -> Vec<InboxItem> {
    let drafts = items_pipeline::pipeline();
    assert_eq!(
        drafts.len(),
        13,
        "the accepted pipeline: one draft per kind"
    );
    let mut gaps: Vec<GapFact> = Vec::new();
    let mut planned: Vec<PlannedRow> = Vec::new();
    for (kind, at, read) in PLAIN_ROWS {
        planned.push(PlannedRow {
            draft: draft_of(&drafts, kind),
            at,
            read,
            gap: None,
        });
    }
    for (kind, at, cause_index) in AFTER_GAP_ROWS {
        let gap = close_gap(
            PROD,
            Some(at - GAP_SPAN_MS),
            at,
            CADENCE,
            Some(captured_cause(cause_index)),
            at,
        )
        .expect("the declared span closes")
        .expect("into a gap fact");
        assert_eq!(
            gap.target(),
            PROD,
            "the historical gap answers for the target"
        );
        gaps.push(gap);
        planned.push(PlannedRow {
            draft: draft_of(&drafts, kind),
            at,
            read: true,
            gap: Some(gaps.len() - 1),
        });
    }
    for (at, fact) in STAGE_ROWS.iter().copied().zip(stage_facts()) {
        planned.push(PlannedRow {
            draft: EventDraft::Approval(fact),
            at,
            read: false,
            gap: None,
        });
    }
    planned.sort_by_key(|row| std::cmp::Reverse(row.at));
    let mut items = Vec::new();
    for (index, row) in planned.iter().enumerate() {
        let id = format!("fixture-inbox-{:03}", index + 1);
        let after_gap = row.gap.map(|gap_index| &gaps[gap_index]);
        let item = render_item(&row.draft, &context(&id, row.at, row.read, after_gap))
            .expect("a declared same-target fixture context renders");
        items.push(item);
    }
    items
}

// ── The paired artifacts, from the typed values alone ───────────────────

/// The fixture pack's own root shape: the declared now, the unread count
/// computed IN RUST over the complete rendered rows, and the rows. The
/// frozen wire keys ride `serde`'s camelCase exactly; nothing else is
/// invented.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FixturePack {
    now: u64,
    unread_count: usize,
    items: Vec<InboxItem>,
}

/// The typed pack: render, compute, carry.
fn fixture_pack() -> FixturePack {
    let items = fixture_items();
    let unread_count = items.iter().filter(|item| !item.read).count();
    FixturePack {
        now: FIXTURE_NOW,
        unread_count,
        items,
    }
}

/// The strict JSON artifact: `serde_json`'s own pretty serialization of the
/// typed pack plus the conventional final newline — the same bytes the
/// committed file must carry.
fn json_bytes(pack: &FixturePack) -> Vec<u8> {
    let mut serialized = serde_json::to_string_pretty(pack).expect("the typed pack serializes");
    serialized.push('\n');
    serialized.into_bytes()
}

/// One wire string of the fixture literal, single-quoted and escaped the
/// narrow way: backslash, quote, newline, carriage return, tab and the
/// remaining control scalars; everything else rides as written.
fn ts_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{{{:x}}}", control as u32));
            }
            written => out.push(written),
        }
    }
    out.push('\'');
    out
}

/// The thirteen kinds' frozen wire spellings, exhaustively.
fn kind_wire(kind: InboxKind) -> &'static str {
    match kind {
        InboxKind::Approval => "approval",
        InboxKind::Degraded => "degraded",
        InboxKind::Recovered => "recovered",
        InboxKind::Platform => "platform",
        InboxKind::Pressure => "pressure",
        InboxKind::Update => "update",
        InboxKind::Backup => "backup",
        InboxKind::BackupFailed => "backup_failed",
        InboxKind::IntegrityFailed => "integrity_failed",
        InboxKind::Warn => "warn",
        InboxKind::Offline => "offline",
        InboxKind::BackOnline => "back_online",
        InboxKind::Gap => "gap",
    }
}

/// The nine sections' frozen wire spellings, exhaustively.
fn section_wire(section: NavigationSection) -> &'static str {
    match section {
        NavigationSection::Overview => "overview",
        NavigationSection::Apps => "apps",
        NavigationSection::Approvals => "approvals",
        NavigationSection::Backups => "backups",
        NavigationSection::Data => "data",
        NavigationSection::Network => "network",
        NavigationSection::Platform => "platform",
        NavigationSection::Nodes => "nodes",
        NavigationSection::Target => "target",
    }
}

/// The four gap reasons' frozen wire spellings, exhaustively.
fn reason_wire(reason: GapReason) -> &'static str {
    match reason {
        GapReason::Locked => "locked",
        GapReason::NotRunning => "not_running",
        GapReason::StoreRefused => "store_refused",
        GapReason::TargetOff => "target_off",
    }
}

/// One rendered row as the TypeScript literal's object, in the project's own
/// Biome style: unquoted identifier keys, single-quoted strings, trailing
/// commas, two spaces, one field per line — each object left expanded, the
/// way the narrow emitter (never a formatter) writes it.
fn push_ts_item(out: &mut String, item: &InboxItem) {
    out.push_str("    {\n");
    out.push_str(&format!("      id: {},\n", ts_string(&item.id.0)));
    out.push_str(&format!("      at: {},\n", item.at));
    out.push_str(&format!("      target: {},\n", ts_string(&item.target)));
    out.push_str(&format!(
        "      kind: {},\n",
        ts_string(kind_wire(item.kind))
    ));
    out.push_str(&format!("      title: {},\n", ts_string(&item.title)));
    out.push_str(&format!("      body: {},\n", ts_string(&item.body)));
    out.push_str(&format!("      read: {},\n", item.read));
    out.push_str(&format!(
        "      section: {},\n",
        ts_string(section_wire(item.section))
    ));
    match item.after_gap {
        Some(gap) => {
            out.push_str("      afterGap: {\n");
            out.push_str(&format!("        from: {},\n", gap.from));
            out.push_str(&format!("        to: {},\n", gap.to));
            out.push_str(&format!(
                "        reason: {},\n",
                ts_string(reason_wire(gap.reason))
            ));
            out.push_str("      },\n");
        }
        None => out.push_str("      afterGap: null,\n"),
    }
    out.push_str("    },\n");
}

/// The TypeScript artifact: the same data as a readonly literal, `as const
/// satisfies` against this file's own internal shape over the EXISTING
/// generated [`InboxItem`] — no cast, no `any`, no shadow DTO, no rebuild —
/// in the project's own Biome style, produced by this narrow emitter.
fn ts_source(pack: &FixturePack) -> String {
    let mut out = String::new();
    out.push_str("// SPDX-License-Identifier: FSL-1.1-Apache-2.0\n");
    out.push_str("// The genuine Rust-producer inbox fixture pack (WI-784): every row is the\n");
    out.push_str("// accepted renderer's own output over an actual engine fact, serialized by\n");
    out.push_str("// the `notifier_inbox_fixtures` Rust test, which byte-compares this file and\n");
    out.push_str("// the paired `.json` against the typed values. Never hand-edited and never\n");
    out.push_str("// rebuilt in TypeScript.\n");
    out.push_str("import type { InboxItem } from '../generated/InboxItem';\n");
    out.push('\n');
    out.push_str("type InboxFixturePack = {\n");
    out.push_str("  readonly now: number;\n");
    out.push_str("  readonly unreadCount: number;\n");
    out.push_str("  readonly items: readonly InboxItem[];\n");
    out.push_str("};\n");
    out.push('\n');
    out.push_str("export const NOTIFIER_INBOX_FIXTURES = {\n");
    out.push_str(&format!("  now: {},\n", pack.now));
    out.push_str(&format!("  unreadCount: {},\n", pack.unread_count));
    out.push_str("  items: [\n");
    for item in &pack.items {
        push_ts_item(&mut out, item);
    }
    out.push_str("  ],\n");
    out.push_str("} as const satisfies InboxFixturePack;\n");
    out
}

/// The TypeScript artifact's exact bytes.
fn ts_bytes(pack: &FixturePack) -> Vec<u8> {
    ts_source(pack).into_bytes()
}

// ── The fixture protocol: regenerate, compare exact bytes ───────────────

/// Writes the proposed bytes under the gitignored proposal directory, for
/// inspection and application by the harness patch — the only output this
/// emitter ever produces on disk, and only when the committed artifact is
/// missing or differs.
fn propose(name: &str, bytes: &[u8]) {
    std::fs::create_dir_all(PROPOSAL_DIR).expect("the gitignored proposal directory");
    let path = format!("{PROPOSAL_DIR}/{name}");
    std::fs::write(&path, bytes).expect("the proposal file is written");
    println!("proposal written: {path}");
}

/// The whole fixture protocol: the regenerated bytes must equal the
/// committed artifact exactly. A missing or differing file is the declared
/// RED — the proposal is written for inspection and the test names the
/// workflow; it is never a business-source mutant kill.
fn assert_committed_bytes(name: &str, committed_path: &str, actual: &[u8]) {
    match std::fs::read(committed_path) {
        Ok(committed) if committed == actual => {}
        Ok(_) => {
            propose(name, actual);
            panic!(
                "the committed {name} differs from the regenerated genuine fixture data; \
                 inspect the proposal under target/wi784-fixture-proposal and apply it through \
                 the harness patch — never a command, a formatter or a generator write"
            );
        }
        Err(_) => {
            propose(name, actual);
            panic!(
                "the committed {name} is missing; inspect the proposal under \
                 target/wi784-fixture-proposal and apply it through the harness patch — never \
                 a command, a formatter or a generator write"
            );
        }
    }
}

/// The JSON pack regenerates byte-exact from the actual typed rows.
#[test]
fn inbox_fixtures_json_regenerates_byte_exact() {
    let pack = fixture_pack();
    assert_committed_bytes(
        "notifier-inbox-fixtures.json",
        COMMITTED_JSON,
        &json_bytes(&pack),
    );
}

/// The TypeScript literal regenerates byte-exact from the actual typed rows.
#[test]
fn inbox_fixtures_ts_regenerates_byte_exact() {
    let pack = fixture_pack();
    assert_committed_bytes("notifier-inbox-fixtures.ts", COMMITTED_TS, &ts_bytes(&pack));
}

/// The channel is deterministic: two full rebuilds of both artifacts produce
/// identical bytes — fixed clock, fixed stamps, no environment input.
#[test]
fn inbox_fixtures_rebuilds_are_byte_identical() {
    assert_eq!(
        json_bytes(&fixture_pack()),
        json_bytes(&fixture_pack()),
        "JSON"
    );
    assert_eq!(ts_bytes(&fixture_pack()), ts_bytes(&fixture_pack()), "TS");
}

/// The pack's declared shape: nineteen rows, thirteen kinds, both targets in
/// their declared counts, sequential opaque ids, unreadCount equal to the
/// unread rows, and every stamp strictly newest-first inside the thirty-day
/// window below the declared now.
#[test]
fn inbox_fixtures_pack_shape_counts_kinds_order_and_window_hold() {
    let pack = fixture_pack();
    assert_eq!(pack.items.len(), 19, "the declared nineteen rows");
    assert_eq!(pack.now, FIXTURE_NOW, "the declared now");
    assert_eq!(
        pack.unread_count,
        pack.items.iter().filter(|item| !item.read).count(),
        "unreadCount is the complete rows' own count"
    );
    let kinds: HashSet<InboxKind> = pack.items.iter().map(|item| item.kind).collect();
    assert_eq!(kinds.len(), 13, "all thirteen kinds appear");
    for kind in ALL_THIRTEEN {
        assert!(kinds.contains(&kind), "the frozen kind set: {kind:?}");
    }
    let mut targets: BTreeMap<&str, usize> = BTreeMap::new();
    for item in &pack.items {
        *targets.entry(item.target.as_str()).or_default() += 1;
    }
    assert_eq!(targets.get(PROD), Some(&17), "the pipeline target's rows");
    assert_eq!(targets.get(STAGE), Some(&2), "the renamed input's rows");
    assert_eq!(targets.len(), 2, "exactly the two declared targets");
    for (index, item) in pack.items.iter().enumerate() {
        assert_eq!(
            item.id.0,
            format!("fixture-inbox-{:03}", index + 1),
            "the declared id"
        );
    }
    let mut previous = u64::MAX;
    let oldest = FIXTURE_NOW - THIRTY_DAYS;
    for item in &pack.items {
        assert!(item.at < previous, "the rows are strictly newest-first");
        previous = item.at;
        assert!(
            (oldest..=FIXTURE_NOW).contains(&item.at),
            "the stamp sits in the declared thirty-day window"
        );
    }
}

/// The gap integrity: the gap-kind row is read with no found-after of
/// itself, the four historical rows carry exactly the four captured reasons
/// with spans ending at their own append stamps, their bodies end in the
/// Rust after-gap wording, and every other row's span stays null.
#[test]
fn inbox_fixtures_gap_rows_stay_read_and_found_after_rows_carry_their_spans() {
    let pack = fixture_pack();
    let mut plain = 0;
    for item in &pack.items {
        if item.kind == InboxKind::Gap {
            assert!(item.read, "a gap row is never created unread (B39)");
            assert!(item.after_gap.is_none(), "no found-after of itself");
        }
        if item.after_gap.is_none() {
            plain += 1;
        }
    }
    assert_eq!(plain, 15, "only the four historical rows carry a span");
    let found_after: Vec<&InboxItem> = pack
        .items
        .iter()
        .filter(|item| item.after_gap.is_some())
        .collect();
    assert_eq!(found_after.len(), 4, "the four historical gap contexts");
    let mut reasons: HashSet<GapReason> = HashSet::new();
    for item in found_after {
        let gap = item.after_gap.as_ref().expect("filtered to span rows");
        assert!(item.read, "the historical rows are the caller's read rows");
        assert_eq!(
            gap.to, item.at,
            "the span ends at the row's own append stamp"
        );
        assert_eq!(
            gap.to - gap.from,
            GAP_SPAN_MS,
            "the declared four-cadence span"
        );
        assert!(
            item.body.contains("found after "),
            "the Rust after-gap wording rides"
        );
        reasons.insert(gap.reason);
    }
    assert_eq!(reasons.len(), 4, "exactly the four captured reasons");
    for reason in [
        GapReason::Locked,
        GapReason::NotRunning,
        GapReason::StoreRefused,
        GapReason::TargetOff,
    ] {
        assert!(
            reasons.contains(&reason),
            "the frozen reason set: {reason:?}"
        );
    }
}

/// The second target: both rows are the actual tracker's initial facts, the
/// renderer delegates their whole words to the accepted initial copy (B93),
/// and the pipeline's own approval row keeps the plain non-initial copy.
#[test]
fn inbox_fixtures_second_target_carries_the_initial_approval_copy() {
    let pack = fixture_pack();
    let stage: Vec<&InboxItem> = pack
        .items
        .iter()
        .filter(|item| item.target == STAGE)
        .collect();
    assert_eq!(stage.len(), 2, "the renamed input's two initial approvals");
    let facts = stage_facts();
    for (item, fact) in stage.iter().zip(&facts) {
        assert!(fact.initial, "B93's initial marker");
        assert_eq!(
            fact.target, STAGE,
            "the fact answers for the renamed target"
        );
        let expected = words::approval_words(fact);
        assert_eq!(item.title, expected.title, "the delegated initial title");
        assert_eq!(item.body, expected.body, "the delegated initial body");
        assert!(
            item.body
                .contains("already the case when AppRafter started checking"),
            "the initial copy rides the body"
        );
        assert!(!item.read, "the caller declared the fresh approvals unread");
    }
    let pipeline_approval = pack
        .items
        .iter()
        .find(|item| item.target == PROD && item.kind == InboxKind::Approval)
        .expect("the pipeline approval row");
    assert!(
        !pipeline_approval.body.contains("already the case"),
        "the pipeline's own approval keeps the plain non-initial copy"
    );
}
