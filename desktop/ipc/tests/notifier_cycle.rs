// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-810: the concrete notifier cycle's own deterministic fixtures, over
//! ACTUAL producers and owned filesystems only. The cycle leaf is mounted
//! exactly the way production wiring mounts it (`notifier.rs`'s `pub mod
//! cycle;`), beside the accepted service tree (the `notifier_record`
//! harness re-exports the engine/gaps/inputs/reader/record siblings) and
//! the read-registry tree (`read_admission`…`shared_access_worker`), so
//! every `super::`/`crate::` route of the production leaves lands here.
//! The chain is never mocked away: Core `target::list`/`provisioned` run
//! over a real owned store, the cycle drives the REAL `Registry` joins and
//! the REAL `NotifierService` commits, and only the Dispatcher is a
//! scripted fixture (the packet's allowance). Every test is named `cycle_`
//! beside the harness's own riding tests. No wall clock decides a pass
//! (GOTCHA-332): the scripted clock is injected, gates open on events with
//! a strike guard, and no native app, live cluster, credential or network
//! is involved.

#[path = "notifier_record.rs"]
pub mod record_harness;

// The mounted leaves' `super::`/`super::super::` sibling routes land HERE.
pub use record_harness::identity;
pub use record_harness::items_pipeline::{approvals, engine, gaps, inputs, items, reader};
pub use record_harness::record;
pub use record_harness::words;

#[path = "../../src-tauri/src/notifier/inbox.rs"]
pub mod inbox;

#[path = "../../src-tauri/src/notifier/instance_lock.rs"]
pub mod instance_lock;

#[path = "../../src-tauri/src/notifier/pulse.rs"]
pub mod pulse;

#[path = "../../src-tauri/src/notifier/target_toggles.rs"]
pub mod target_toggles;

#[path = "../../src-tauri/src/notifier/service.rs"]
pub mod service;

#[path = "../../src-tauri/src/notifier/cycle.rs"]
pub mod cycle;

// The read-registry tree, mounted the way native_reads.rs mounts it.
#[path = "../../src-tauri/src/access_cell.rs"]
pub mod access_cell;
#[path = "../../src-tauri/src/access_pool.rs"]
pub mod access_pool;
#[path = "../../src-tauri/src/read_admission.rs"]
pub mod read_admission;
#[path = "../../src-tauri/src/read_interest.rs"]
pub mod read_interest;
#[path = "../../src-tauri/src/read_registry.rs"]
pub mod read_registry;
#[path = "../../src-tauri/src/read_runtime.rs"]
pub mod read_runtime;
// The tool-path seam the mounted `reads.rs` consumes (`crate::env`, WI-1081): the
// real production type lives in the desktop crate's process-environment module;
// this fixture is its exact two-value contract, reading no environment.
#[path = "support/env_fixture.rs"]
pub mod env;
#[path = "../../src-tauri/src/reads.rs"]
pub mod reads;
#[path = "../../src-tauri/src/shared_access.rs"]
pub mod shared_access;
#[path = "../../src-tauri/src/shared_access_worker.rs"]
pub mod shared_access_worker;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::status::Section;
use apprafter_core::UiError;
use apprafter_desktop_ipc::{InboxId, InboxKind, NotifierState, TargetPulse};

use cycle::{CycleReport, NotifierCycle};
use read_interest::Interest;
use read_registry::Registry;
use read_runtime::{Answer, Outcome};
use reads::{Dispatcher, ReadAnswer, ReadKind};
use service::NotifierService;

/// The fixture target the single-target fixtures enumerate.
const TARGET: &str = "prod";
/// The standard effective own cadence: 60 s (the cycle's own constant).
const CADENCE: u64 = 60_000;
/// The store's validated key bytes (ASCII lower hex).
const KEY: [u8; 16] = *b"0123456789abcdef";
/// A string that must never reach the durable store (the raw-report guard).
const RAW_MARKER: &str = "raw-marker-cluster-name";
/// A clean declared refusal payload for a reach error.
fn plain_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed (forbidden): the app list".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Poll a condition with a generous strike guard: the condition decides,
/// the guard only names a stuck run (never a clock pass).
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let mut strikes = 0;
    while !ready() {
        std::thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(strikes < 4_000, "{what} — deadlock?");
    }
}

fn key() -> inbox::StoreKey {
    inbox::StoreKey::from_bytes(&KEY).expect("a declared ASCII lower-hex key")
}

fn unreachable() -> ClusterReach {
    ClusterReach::Unreachable {
        error: plain_error(),
    }
}

fn unauthorized() -> ClusterReach {
    ClusterReach::Unauthorized {
        error: plain_error(),
    }
}

/// The scripted dispatcher: per-target reach, an approval count, an
/// optional error answer, an optional clock bump at each read, and a
/// concurrency gate for the bounded-reads proof. It asserts the four-read
/// bound itself, so a violation fails deterministically.
struct Scripted {
    clock: Arc<AtomicU64>,
    calls: Mutex<Vec<String>>,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    gate: (Mutex<bool>, Condvar),
    reachs: Mutex<HashMap<String, ClusterReach>>,
    plans: Mutex<HashMap<String, bool>>,
    /// WI-977: a target's exact scripted plan set, overriding the single
    /// plan flag — the shape a real second read with new approvals takes.
    plan_sets: Mutex<HashMap<String, Vec<PendingPlan>>>,
    plans_error: Mutex<HashMap<String, UiError>>,
    /// The persistent failing-read mode: a fresh Core error per read, of
    /// the fixture's chosen classification.
    fail_kind: Mutex<Option<FailKind>>,
    fail_reads: AtomicBool,
    bump: AtomicU64,
}

/// Which Core error the failing mode answers, constructed fresh per read.
#[derive(Clone, Copy)]
enum FailKind {
    /// Core's own classification: an ordinary failed read.
    NotFound,
    /// Core's own classification: a tool refusal.
    ToolUnsupported,
}

impl FailKind {
    fn error_of(self, target: &str) -> CoreError {
        match self {
            FailKind::NotFound => CoreError::TargetNotFound {
                name: target.to_string(),
                available: Vec::new(),
            },
            FailKind::ToolUnsupported => CoreError::ToolUnsupported {
                tool: "fixture".into(),
                path: "/never/fixture".into(),
            },
        }
    }
}

impl Scripted {
    fn new(clock: Arc<AtomicU64>) -> Self {
        Self {
            clock,
            calls: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            gate: (Mutex::new(true), Condvar::new()),
            reachs: Mutex::new(HashMap::new()),
            plans: Mutex::new(HashMap::new()),
            plan_sets: Mutex::new(HashMap::new()),
            plans_error: Mutex::new(HashMap::new()),
            fail_kind: Mutex::new(None),
            fail_reads: AtomicBool::new(false),
            bump: AtomicU64::new(0),
        }
    }

    fn set_reach(&self, target: &str, reach: ClusterReach) {
        lock(&self.reachs).insert(target.to_string(), reach);
    }

    fn set_plan(&self, target: &str, waiting: bool) {
        lock(&self.plans).insert(target.to_string(), waiting);
    }

    /// WI-977: one target's exact plan set for its next reads, overriding
    /// the single-plan flag (the real cluster's own answer shape).
    fn set_plan_set(&self, target: &str, plans: Vec<PendingPlan>) {
        lock(&self.plan_sets).insert(target.to_string(), plans);
    }

    fn set_plans_error(&self, target: &str, error: UiError) {
        lock(&self.plans_error).insert(target.to_string(), error);
    }

    /// The persistent failing-read mode: a fresh Core error per read, of
    /// the fixture's chosen classification.
    fn fail_with(&self, kind: FailKind) {
        *lock(&self.fail_kind) = Some(kind);
    }

    fn release(&self) {
        *lock(&self.gate.0) = true;
        self.gate.1.notify_all();
    }
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &apprafter_core::CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        lock(&self.calls).push(target.to_string());
        let flight = self.in_flight.fetch_add(1, SeqCst) + 1;
        assert!(
            flight <= 4,
            "more than four concurrent notifier reads: {flight}"
        );
        self.max_in_flight.fetch_max(flight, SeqCst);
        let bump = self.bump.swap(0, SeqCst);
        if bump > 0 {
            self.clock.fetch_add(bump, SeqCst);
        }
        if self.fail_reads.load(SeqCst) {
            let error = match *lock(&self.fail_kind) {
                Some(kind) => kind.error_of(target),
                None => FailKind::ToolUnsupported.error_of(target),
            };
            self.in_flight.fetch_sub(1, SeqCst);
            return Err(Arc::new(error));
        }
        let (gate, wake) = &self.gate;
        let mut open = lock(gate);
        while !*open {
            open = wake.wait(open).unwrap_or_else(PoisonError::into_inner);
        }
        let mut report =
            fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
        report.target.name = target.to_string();
        report.target.cluster_name = Some(RAW_MARKER.into());
        report.reach = lock(&self.reachs)
            .get(target)
            .cloned()
            .unwrap_or(ClusterReach::Reached);
        let waiting = lock(&self.plans).get(target).copied().unwrap_or(false);
        if let Some(error) = lock(&self.plans_error).get(target) {
            report.plans = Section::NotRead {
                error: error.clone(),
            };
            report.summary.approvals = None;
        } else if let Some(plans) = lock(&self.plan_sets).get(target).cloned() {
            report.plans = Section::Read {
                value: PendingPlans { plans },
            };
        } else if waiting {
            report.plans = Section::Read {
                value: PendingPlans {
                    plans: vec![PendingPlan {
                        namespace: Some("fixture".into()),
                        name: Some("plan-1".into()),
                        classification: Some("critical".into()),
                        created: Some("2026-11-05T00:00:00Z".into()),
                    }],
                },
            };
        }
        let answer = ReadAnswer::Status {
            report: Box::new(report),
            checked_at: self.clock.load(SeqCst),
        };
        self.in_flight.fetch_sub(1, SeqCst);
        Ok(answer)
    }
}

/// One mounted world: an owned root holding BOTH the Core store and the
/// notifier store (the production shape), the scripted dispatcher, the
/// real registry and service, and the cycle over them.
struct Parts {
    dir: cli_core::owner_only::TempDir,
    store: cli_core::TargetStorePaths,
    clock: Arc<AtomicU64>,
    dispatcher: Arc<Scripted>,
    registry: Arc<Registry>,
    service: Arc<NotifierService>,
    cycle: Arc<NotifierCycle>,
}

fn mount(names: &[&str]) -> Parts {
    let dir = cli_core::owner_only::temp_dir("apprafter-wi810-").expect("an owned fixture root");
    let ctx = Context::for_desktop(dir.path().to_path_buf(), "http://unused");
    let store = ctx.store();
    for name in names {
        cli_core::save_target(
            &store,
            &cli_core::target::Target {
                name: (*name).to_string(),
                config: cli_core::target::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    region: Some("nbg1".into()),
                    default_tier: Some("solo".into()),
                    ..Default::default()
                },
                credentials: cli_core::target::TargetCredentials::default(),
            },
        )
        .expect("the fixture target saves");
    }
    let clock = Arc::new(AtomicU64::new(1_000));
    let dispatcher = Arc::new(Scripted::new(Arc::clone(&clock)));
    let registry = Registry::new(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>);
    let service = Arc::new(NotifierService::open(dir.path(), key()).expect("the service opens"));
    let cell = Arc::clone(&clock);
    let cycle = Arc::new(NotifierCycle::new(
        ctx,
        Arc::clone(&registry),
        Arc::clone(&service),
        Box::new(move || cell.load(SeqCst)),
    ));
    Parts {
        dir,
        store,
        clock,
        dispatcher,
        registry,
        service,
        cycle,
    }
}

/// A real restart on the same owned bytes: a fresh service and cycle, the
/// registry (and its cache) kept alive, as the later runtime would hold.
fn run(parts: &Parts) -> CycleReport {
    run_cycle(&parts.cycle)
}

fn run_cycle(cycle: &NotifierCycle) -> CycleReport {
    cycle.run_cycle().expect("the cycle runs")
}

fn calls_for(parts: &Parts, target: &str) -> usize {
    lock(&parts.dispatcher.calls)
        .iter()
        .filter(|each| each.as_str() == target)
        .count()
}

fn pulse_of(report: &CycleReport, target: &str) -> TargetPulse {
    report
        .info
        .targets
        .iter()
        .find(|pulse| pulse.target == target)
        .expect("the target has a pulse")
        .clone()
}

fn snapshot(parts: &Parts) -> inbox::InboxSnapshot {
    parts
        .service
        .snapshot(4_000_000)
        .expect("the snapshot answers")
}

// ── 1: the foreground-cache approval diff without another dispatch ─────

/// Cycle 1 baselines through a real read. A foreground interest then
/// accepts a newer sample carrying a pending approval plan; the next cycle
/// finds the cache young, dispatches nothing, diffs the cached sample as
/// its first observation (the durable stamp advances ONCE, to the cache's
/// exact stamp) and the approval row lands. The third cycle replays the
/// same cached view and mints no duplicate row.
#[test]
fn cycle_foreground_cache_diff_yields_one_row_without_another_dispatch() {
    let parts = mount(&[TARGET]);
    let first = run(&parts);
    assert_eq!(first.info.state, NotifierState::Running);
    assert_eq!(lock(&parts.dispatcher.calls).len(), 1, "cycle 1 read once");
    let frame = parts
        .service
        .observation(TARGET, CADENCE)
        .expect("answers")
        .expect("saved");
    assert_eq!(frame.checked_at, Some(1_000), "the baseline stamped");

    // The foreground interest: a newer sample with a pending approval plan.
    parts.clock.store(2_000, SeqCst);
    parts.dispatcher.set_plan(TARGET, true);
    let interest: Interest = parts
        .registry
        .join(TARGET, ReadKind::Status)
        .expect("joins");
    assert!(matches!(
        interest.wait(),
        Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { .. })))
    ));
    drop(interest);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        2,
        "the foreground read"
    );

    let second = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        2,
        "a young cache skips only the read"
    );
    assert_eq!(second.info.state, NotifierState::Running);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "one approval row from the cached diff");
    assert_eq!(snap.unread, 1);
    assert_eq!(snap.items[0].kind, InboxKind::Approval);
    let frame = parts
        .service
        .observation(TARGET, CADENCE)
        .expect("answers")
        .expect("saved");
    assert_eq!(
        frame.checked_at,
        Some(2_000),
        "the foreground-cache sample advanced the durable stamp once"
    );
    assert_eq!(
        pulse_of(&second, TARGET).checked_at,
        Some(2_000),
        "the pulse uses the cache's exact stamp"
    );

    let third = run(&parts);
    assert_eq!(lock(&parts.dispatcher.calls).len(), 2, "still no dispatch");
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "an accounted view never duplicates");
    assert_eq!(snap.unread, 1);
    let _ = third;
}

// ── 2: cycles and a restart never duplicate; read state and frame survive

/// Two bad reads open an offline row (marked read), a Reached read folds
/// the recovery, a REAL restart replays the durable frame, and two further
/// bad reads fold again with the continued count — one row throughout, the
/// read flag preserved, and the raw report's marker string nowhere in the
/// durable file.
#[test]
fn cycle_restart_avoids_duplicates_and_preserves_read_state() {
    let parts = mount(&[TARGET]);
    parts.dispatcher.set_reach(TARGET, unreachable());
    run(&parts);
    parts.clock.store(61_000, SeqCst);
    run(&parts);
    assert_eq!(snapshot(&parts).items.len(), 1);
    parts
        .service
        .mark(&[InboxId("inbox-1".into())], true, 70_000)
        .expect("the row marks read");
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    parts.clock.store(121_000, SeqCst);
    run(&parts);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "the recovery folded into the row");
    assert_eq!(snap.unread, 0, "the read flag survived the fold");

    // The REAL restart: the old writer lock holder must be dropped before
    // the fresh service opens over the same owned bytes (the registry and
    // its cache stay alive, as the runtime would hold them).
    let Parts {
        dir,
        clock,
        dispatcher,
        registry,
        service,
        cycle,
        ..
    } = parts;
    drop(service);
    drop(cycle);
    let service2 = Arc::new(NotifierService::open(dir.path(), key()).expect("the service reopens"));
    let ctx = Context::for_desktop(dir.path().to_path_buf(), "http://unused");
    let cell = Arc::clone(&clock);
    let cycle2 = Arc::new(NotifierCycle::new(
        ctx,
        Arc::clone(&registry),
        Arc::clone(&service2),
        Box::new(move || cell.load(SeqCst)),
    ));
    let snapshot2 = || service2.snapshot(4_000_000).expect("the snapshot answers");
    dispatcher.set_reach(TARGET, unreachable());
    clock.store(181_000, SeqCst);
    run_cycle(&cycle2);
    dispatcher.set_reach(TARGET, unauthorized());
    clock.store(241_000, SeqCst);
    run_cycle(&cycle2);
    let snap = snapshot2();
    assert_eq!(snap.items.len(), 1, "still the one episode row");
    assert_eq!(snap.unread, 1, "the new offline re-unread");
    assert_eq!(
        snap.items[0].body, "the cluster API refused access\n2 offline episodes.",
        "the restored counter continued across the restart"
    );

    // No raw report text ever reached the durable file.
    let file = dir
        .path()
        .join("notifier")
        .join(format!("inbox-{}.json", key().hex()));
    let bytes = std::fs::read(&file).expect("the owned store file");
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        !text.contains(RAW_MARKER),
        "the raw report's marker must never persist"
    );
}

// ── 3: at most four notifier reads run concurrently ────────────────────

/// Eight enabled targets: the gate parks each read, so exactly four run at
/// once and the fifth call cannot have started; the dispatcher's own
/// in-flight assertion makes any violation fail deterministically. After
/// release, all eight ran and the observed maximum was four.
#[test]
fn cycle_gate_proves_at_most_four_concurrent_reads() {
    let parts = mount(&["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"]);
    *lock(&parts.dispatcher.gate.0) = false;
    let cycle = Arc::clone(&parts.cycle);
    let runner = std::thread::spawn(move || run_cycle(&cycle));
    await_condition("four reads in flight", || {
        parts.dispatcher.in_flight.load(SeqCst) == 4
    });
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        4,
        "the fifth read never started while four ran"
    );
    parts.dispatcher.release();
    let report = runner.join().expect("the cycle thread");
    assert_eq!(lock(&parts.dispatcher.calls).len(), 8);
    assert_eq!(
        parts.dispatcher.max_in_flight.load(SeqCst),
        4,
        "the observed concurrency maximum"
    );
    assert_eq!(report.info.state, NotifierState::Running);
}

// ── 4: the eleventh unreachable arms backoff; the tenth and other kinds do not

/// A target answers Unreachable on ten consecutive ACTUAL checks and its
/// next_check stays the cycle deadline; the eleventh arms the five-minute
/// backoff (next_check jumps past the deadline by exactly the backoff) and
/// the twelfth cycle neither reads nor invents failures from the cached
/// view. A second target answering Unauthorized throughout never backs off.
#[test]
fn cycle_eleventh_unreachable_arms_backoff_but_tenth_and_other_kinds_do_not() {
    let parts = mount(&["ten", "auth"]);
    parts.dispatcher.set_reach("ten", unreachable());
    parts.dispatcher.set_reach("auth", unauthorized());
    for cycle_no in 1..=10u32 {
        parts.clock.fetch_add(35_000, SeqCst);
        let report = run(&parts);
        let ten = pulse_of(&report, "ten");
        assert_eq!(
            ten.next_check,
            Some(report.deadline_ms),
            "cycle {cycle_no}: at or under ten, no backoff"
        );
        assert_eq!(
            ten.checked_at,
            Some(parts.clock.load(SeqCst)),
            "an actual check ran"
        );
    }
    parts.clock.fetch_add(35_000, SeqCst);
    let eleventh = run(&parts);
    let ten = pulse_of(&eleventh, "ten");
    let found_at = parts.clock.load(SeqCst);
    assert_eq!(
        ten.next_check,
        Some(found_at + 300_000),
        "the eleventh consecutive unreachable arms the backoff"
    );
    assert!(
        ten.next_check.unwrap() > eleventh.deadline_ms,
        "the backoff passes the cycle deadline"
    );
    parts.clock.fetch_add(35_000, SeqCst);
    let twelfth = run(&parts);
    assert_eq!(
        calls_for(&parts, "ten"),
        11,
        "the armed backoff defers the read"
    );
    let ten = pulse_of(&twelfth, "ten");
    assert_eq!(
        ten.next_check,
        Some(found_at + 300_000),
        "the cached view neither read nor invented failures"
    );
    assert_eq!(ten.checked_at, Some(found_at), "the cached sample diffed");
    let auth = pulse_of(&twelfth, "auth");
    assert_eq!(
        auth.next_check,
        Some(twelfth.deadline_ms),
        "a non-unreachable kind never arms the backoff"
    );
    assert_eq!(calls_for(&parts, "auth"), 12, "auth kept checking");
}

// ── 5: the deadline is max(start+60s, end+15s) ─────────────────────────

/// A fast cycle answers the start-side term exactly; a slow cycle (its one
/// scripted read bumps the shared clock) answers the finish-side term. The
/// clock first moves past the cache-freshness bound so the slow cycle
/// really reads.
#[test]
fn cycle_deadline_is_sixty_or_end_plus_fifteen() {
    let parts = mount(&[TARGET]);
    let fast = run(&parts);
    assert_eq!(fast.deadline_ms, 1_000 + 60_000, "the fast cycle");
    parts.clock.store(40_000, SeqCst);
    parts.dispatcher.bump.store(100_000, SeqCst);
    let slow = run(&parts);
    assert_eq!(
        slow.deadline_ms,
        parts.clock.load(SeqCst) + 15_000,
        "the slow cycle's finish-side term"
    );
    assert!(slow.deadline_ms > fast.deadline_ms);
}

// ── 6: protected catch-up forces reads and a locked gap; a files lock neither

/// Cycle 1 baselines. A protected lock pauses (no reads, Paused state); the
/// protected unlock after a long silence forces one read whose caused check
/// closes exactly one locked gap row (always read); a files-store lock
/// neither pauses nor creates a gap and the cycle keeps reading.
#[test]
fn cycle_protected_catch_up_makes_a_locked_gap_and_files_lock_does_neither() {
    let parts = mount(&[TARGET]);
    let first = run(&parts);
    parts.cycle.apply_lock_state(true, true, 2_000);
    // A repeated protected-lock report must stay paused on the FIRST
    // pause's own stamp, never unpause or restamp.
    parts.cycle.apply_lock_state(true, true, 2_500);
    let paused = run(&parts);
    assert!(matches!(
        paused.info.state,
        NotifierState::Paused { since } if since == 2_000
    ));
    // The paused cycle preserves each known pulse — no fabricated
    // freshness, the last built answer with its own stamps.
    assert_eq!(paused.info.targets.len(), 1, "the known pulse is kept");
    let known = pulse_of(&paused, TARGET);
    assert_eq!(known.checked_at, Some(1_000), "the known stamp, unchanged");
    assert_eq!(known.reach, pulse_of(&first, TARGET).reach);
    assert_eq!(known.next_check, Some(61_000), "the plan it was built with");
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        1,
        "a pause reads nothing"
    );
    assert_eq!(paused.deadline_ms, 1_000 + 60_000);

    parts.clock.store(1_000_000, SeqCst);
    parts.cycle.apply_lock_state(false, true, 1_000_000);
    let catch_up = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        2,
        "the protected unlock forces the read"
    );
    assert_eq!(catch_up.info.state, NotifierState::Running);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "exactly the gap row");
    let gap = &snap.items[0];
    assert_eq!(gap.kind, InboxKind::Gap);
    assert!(gap.read, "a gap row is never created unread");
    assert!(
        gap.title.contains("locked"),
        "the captured Locked cause words: {}",
        gap.title
    );
    assert_eq!(gap.at, 1_000_000, "found_at is the observation instant");

    // A files-store lock pauses nothing and ages no snapshot into a gap.
    parts.clock.store(1_050_000, SeqCst);
    parts.cycle.apply_lock_state(true, false, 1_050_000);
    let files = run(&parts);
    assert_eq!(files.info.state, NotifierState::Running);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        3,
        "a files-store lock does not pause"
    );
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "no gap from a files lock");
}

// ── 7: corrupt toggles are all off; unreadable targets stay named ──────

/// A target whose own store files cannot be read is enumerated NAMED, never
/// enabled and never dispatched; a corrupt toggle file answers
/// SettingsUnreadable with every pulse off and no dispatch at all.
#[test]
fn cycle_corrupt_toggles_are_all_off_and_unreadable_targets_stay_named() {
    let parts = mount(&["good", "bad"]);
    std::fs::write(parts.store.target_config_file("bad"), b"[ broken")
        .expect("the hostile fixture");
    let report = run(&parts);
    assert_eq!(report.info.state, NotifierState::Running);
    let good = pulse_of(&report, "good");
    assert!(good.enabled);
    assert_eq!(good.checked_at, Some(1_000), "only the readable target ran");
    let bad = pulse_of(&report, "bad");
    assert!(!bad.enabled, "the unreadable entry is named, never enabled");
    assert_eq!(bad.health, apprafter_core::status::Health::Unknown);
    assert_eq!(bad.reach, None);
    assert_eq!(bad.checked_at, None);
    assert_eq!(calls_for(&parts, "bad"), 0);

    let file = parts
        .dir
        .path()
        .join("notifier")
        .join(format!("targets-{}.json", key().hex()));
    std::fs::write(&file, b"wi810 corrupt bytes").expect("the hostile toggles");
    let report = run(&parts);
    assert_eq!(report.info.state, NotifierState::SettingsUnreadable);
    assert!(report.info.targets.iter().all(|pulse| !pulse.enabled));
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        1,
        "all off means no reads"
    );
}

// ── 8: failures stay explicit; a store refusal stops the batches ───────

/// Reads that fail at the dispatcher answer eight NAMED read failures and
/// never become rows. After a real baseline cycle has written genuine
/// durable frames, corrupting the frame file makes every durable read
/// refuse with one StoreRefused state over the existing desktop internal
/// code and stops the second batch mid-cycle; restoring the EXACT captured
/// original bytes (never a deleted baseline) lets the very same service
/// retry from its cache and commit real frames again.
#[cfg(unix)]
#[test]
fn cycle_failures_stay_explicit_and_store_refusal_stops_the_batches() {
    let parts = mount(&["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"]);
    parts.dispatcher.fail_reads.store(true, SeqCst);
    // A non-refusal failure: Core's own classification stays an ordinary
    // failed read, named per target, never a row.
    parts.dispatcher.fail_with(FailKind::NotFound);
    let report = run(&parts);
    assert_eq!(report.failures.len(), 8, "every failed read stays named");
    assert!(report
        .failures
        .iter()
        .all(|failure| failure.reason == cycle::FailureReason::Read));
    assert_eq!(lock(&parts.dispatcher.calls).len(), 8);
    assert!(
        snapshot(&parts).items.is_empty(),
        "a failed read never became a row"
    );

    let parts = mount(&["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"]);
    run(&parts);
    let file = parts
        .dir
        .path()
        .join("notifier")
        .join(format!("inbox-{}.json", key().hex()));
    let original = std::fs::read(&file).expect("the genuine baseline frames");
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        8,
        "the baseline read all"
    );
    std::fs::write(&file, b"wi810 corrupt bytes").expect("the hostile fixture");
    parts.clock.store(40_000, SeqCst);
    let report = run(&parts);
    assert!(
        matches!(
            &report.info.state,
            NotifierState::StoreRefused { reason }
                if reason.code.as_deref() == Some(apprafter_desktop_ipc::errors::INTERNAL)
        ),
        "one StoreRefused over the existing internal code: {:?}",
        report.info.state
    );
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        12,
        "the first batch of four ran; the refusal stopped the second"
    );
    assert!(report
        .failures
        .iter()
        .any(|failure| failure.reason == cycle::FailureReason::Store));

    // The EXACT original bytes go back — the same service then reloads and
    // the next cycle retries and commits real frames again.
    std::fs::write(&file, &original).expect("the original frames are restored");
    let retried = run(&parts);
    assert_eq!(
        retried.info.state,
        NotifierState::Running,
        "retried healthy"
    );
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        16,
        "the remaining four targets were read"
    );
    let restored = std::fs::read(&file).expect("the owned store file");
    assert_ne!(
        restored, original,
        "the retry committed real frames over the restored bytes"
    );
}

// ── 9: no enabled targets means NoTargets; disabled never read ─────────

/// Both targets toggled off: the cycle answers NoTargets, names both
/// pulses disabled, dispatches nothing and carries no failures.
#[test]
fn cycle_no_enabled_targets_means_no_targets_and_disabled_never_read() {
    let parts = mount(&["off1", "off2"]);
    parts.service.toggle_set("off1", None, false).expect("off1");
    parts.service.toggle_set("off2", None, false).expect("off2");
    let report = run(&parts);
    assert_eq!(report.info.state, NotifierState::NoTargets);
    assert_eq!(lock(&parts.dispatcher.calls).len(), 0);
    assert!(report.info.targets.iter().all(|pulse| !pulse.enabled));
    assert_eq!(report.failures, Vec::new());
}

// ── 10: the fence refuses before any target work ────────────────────────

/// A registry whose startup fence refused answers the cycle the EXACT
/// typed refusal before any enumeration or dispatch (a counting fixture
/// stays at zero) — and the same refusal rides `live_read_permission`.
#[test]
fn cycle_refused_fence_answers_the_exact_refusal_before_any_work() {
    let parts = mount(&[TARGET]);
    let expected = UiError {
        code: Some("apprafter::desktop::test-fence".into()),
        message: "the fixture fence refuses".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    };
    let dispatcher = Arc::clone(&parts.dispatcher);
    let registry = Registry::with_live_read_permission(Err(expected.clone()), dispatcher);
    let ctx = Context::for_desktop(parts.dir.path().to_path_buf(), "http://unused");
    let cell = Arc::clone(&parts.clock);
    let refused_cycle = NotifierCycle::new(
        ctx,
        Arc::clone(&registry),
        Arc::clone(&parts.service),
        Box::new(move || cell.load(SeqCst)),
    );
    match refused_cycle.run_cycle() {
        Err(cycle::CycleRefusal::Fence(got)) => {
            assert_eq!(*got, expected, "the exact refusal, never rebuilt");
        }
        other => panic!("the fence refused with {other:?}, not the exact error"),
    }
    assert!(
        lock(&parts.dispatcher.calls).is_empty(),
        "a refusal precedes every dispatch"
    );
    assert_eq!(registry.live_read_permission(), Err(expected));
}

// ── 11: the first accepted cache, before any cycle, is an actual check ─

/// The foreground interest accepts the target's FIRST sample before the
/// notifier ever cycled: the durable frame has no stamp at all. The first
/// cycle must observe that cached sample as its actual check (the durable
/// stamp advances to the cache's exact stamp, the approval row lands) and
/// the replay cycle must treat the same stamp as a ProvidedView.
#[test]
fn cycle_first_cache_before_any_cycle_is_an_actual_check_once() {
    let parts = mount(&[TARGET]);
    parts.clock.store(2_000, SeqCst);
    parts.dispatcher.set_plan(TARGET, true);
    let interest: Interest = parts
        .registry
        .join(TARGET, ReadKind::Status)
        .expect("joins");
    assert!(matches!(
        interest.wait(),
        Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { .. })))
    ));
    drop(interest);
    let frame = parts.service.observation(TARGET, CADENCE).expect("answers");
    assert!(
        frame.is_none(),
        "no notifier cycle has run: the durable stamp must not exist yet"
    );

    let first = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        1,
        "the notifier cycle itself dispatched exactly once (the foreground read)"
    );
    assert_eq!(first.info.state, NotifierState::Running);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "the first cached sample diffed once");
    assert_eq!(snap.unread, 1);
    let frame = parts
        .service
        .observation(TARGET, CADENCE)
        .expect("answers")
        .expect("saved");
    assert_eq!(
        frame.checked_at,
        Some(2_000),
        "the first cache advanced the durable stamp to its exact instant"
    );

    let replay = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        1,
        "the young cache skips only the read"
    );
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "the replay is a view, no duplicate");
    assert_eq!(snap.unread, 1);
    let _ = replay;
}

// ── 12: Core store refusal → frozen cursor, recovery gap, both entries ─

/// The report entry path: Core's own StoreRefused reach (its original
/// error) stops the cycle, freezes the durable cursor, captures the
/// historical store-refused cause, and keeps the target's known pulse;
/// after an outage longer than three cadences the recovery read closes
/// exactly one caused gap row. The dispatcher-error entry path (Core's own
/// classification of an `Arc<CoreError>`) behaves the same.
#[test]
fn cycle_core_store_refusal_freezes_the_cursor_and_the_recovery_closes_a_caused_gap() {
    let parts = mount(&[TARGET]);
    let refused = UiError {
        code: Some("apprafter::secrets::store_locked".into()),
        message: "the fixture target store refused use".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    };
    run(&parts);
    let baseline = pulse_of(&run(&parts), TARGET);

    parts.dispatcher.set_reach(
        TARGET,
        ClusterReach::StoreRefused {
            error: refused.clone(),
        },
    );
    for step in 1..=3u32 {
        parts.clock.fetch_add(60_000, SeqCst);
        let report = run(&parts);
        assert!(
            matches!(
                &report.info.state,
                NotifierState::StoreRefused { reason }
                    if reason.message == "the fixture target store refused use"
                        && reason.code == refused.code
            ),
            "outage {step}: Core's original error, verbatim: {:?}",
            report.info.state
        );
        assert_eq!(lock(&parts.dispatcher.calls).len(), 1 + step as usize);
        assert!(
            report
                .failures
                .iter()
                .any(|failure| failure.reason == cycle::FailureReason::Store),
            "outage {step}: the refusal stays named, never a read failure"
        );
        let frame = parts
            .service
            .observation(TARGET, CADENCE)
            .expect("answers")
            .expect("the baseline frame");
        assert_eq!(
            frame.checked_at,
            Some(1_000),
            "outage {step}: the durable cursor is frozen, no invented check"
        );
        let known = pulse_of(&report, TARGET);
        assert_eq!(
            known.checked_at, baseline.checked_at,
            "outage {step}: the known pulse is preserved without freshening"
        );
    }

    // The recovery read: longer than three cadences since the last real
    // check, the captured store-refused cause closes exactly one gap.
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    parts.clock.fetch_add(61_000, SeqCst);
    let recovery = run(&parts);
    assert_eq!(recovery.info.state, NotifierState::Running);
    assert!(
        recovery.failures.is_empty(),
        "the recovery commits with no false failure: {:?}",
        recovery.failures
    );
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "exactly the recovery gap row");
    let gap = &snap.items[0];
    assert_eq!(gap.kind, InboxKind::Gap);
    assert!(gap.read, "a gap row is never created unread");
    assert!(
        gap.title.contains("the target store could not be used"),
        "the captured store-refused cause's words: {}",
        gap.title
    );

    // The dispatcher-error entry path: Core's own classification of the
    // shared Arc<CoreError> answers the same refusal.
    let parts = mount(&[TARGET]);
    parts.dispatcher.fail_reads.store(true, SeqCst);
    parts.dispatcher.fail_with(FailKind::ToolUnsupported);
    let report = run(&parts);
    assert!(
        matches!(
            &report.info.state,
            NotifierState::StoreRefused { reason }
                if reason.code.as_deref() == Some("apprafter::env::tool_unsupported")
        ),
        "the classified tool refusal: {:?}",
        report.info.state
    );
    assert!(
        report
            .failures
            .iter()
            .all(|failure| failure.reason == cycle::FailureReason::Store),
        "a classified refusal is never an ordinary read failure"
    );
    assert!(snapshot(&parts).items.is_empty(), "no refusal became a row");
}

// ── 13: the armed backoff keeps its 300s cadence through its due read ──

/// After the eleventh unreachable arms the backoff and a deferred view
/// passes, the DUE read at expiry runs with the 300s effective cadence:
/// the span since the last real check cannot become a false gap, the check
/// commits, and a non-unreachable answer clears the backoff with a
/// truthful schedule.
#[test]
fn cycle_backoff_expiry_reads_with_the_three_hundred_second_cadence() {
    let parts = mount(&[TARGET]);
    parts.dispatcher.set_reach(TARGET, unreachable());
    for cycle_no in 1..=11u32 {
        parts
            .clock
            .fetch_add(if cycle_no == 1 { 0 } else { 35_000 }, SeqCst);
        run(&parts);
    }
    let armed_at = parts.clock.load(SeqCst);
    parts.clock.fetch_add(35_000, SeqCst);
    let deferred = run(&parts);
    assert_eq!(calls_for(&parts, TARGET), 11, "the armed backoff defers");
    assert_eq!(
        pulse_of(&deferred, TARGET).next_check,
        Some(armed_at + 300_000)
    );

    // The due read at expiry: past the backoff deadline, still armed.
    parts.clock.fetch_add(335_000, SeqCst);
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    let due = run(&parts);
    assert_eq!(calls_for(&parts, TARGET), 12, "the due read runs at expiry");
    assert!(
        due.failures.is_empty(),
        "the 300s cadence judges the expiry span honestly: {:?}",
        due.failures
    );
    assert_eq!(due.info.state, NotifierState::Running);
    let snap = snapshot(&parts);
    assert_eq!(
        snap.items
            .iter()
            .filter(|item| item.kind == InboxKind::Gap)
            .count(),
        0,
        "no false gap at expiry"
    );
    let ten = pulse_of(&due, TARGET);
    assert_eq!(
        ten.checked_at,
        Some(parts.clock.load(SeqCst)),
        "it committed"
    );
    assert_eq!(
        ten.next_check,
        Some(due.deadline_ms),
        "a non-unreachable due read clears the backoff truthfully"
    );
}

// ── 14: lock/unlock interleavings keep the newer request and cause ─────

/// While a gated cycle's reads are parked, a protected unlock distributes a
/// NEWER forced request and Locked causes. The old cycle's completion must
/// not erase either: the catch-up fires exactly once after it, and the
/// surviving cause closes the long span's gap. A rapid lock/unlock and a
/// protected→files transition behave per their own contracts.
#[test]
fn cycle_lifecycle_interleaving_keeps_the_newer_request_and_cause() {
    let parts = mount(&["t0", "t1"]);
    run(&parts);
    parts.clock.store(40_000, SeqCst);
    *lock(&parts.dispatcher.gate.0) = false;
    let cycle = Arc::clone(&parts.cycle);
    let runner = std::thread::spawn(move || run_cycle(&cycle));
    await_condition("two reads parked", || {
        parts.dispatcher.in_flight.load(SeqCst) == 2
    });
    // The unlock lands while the old cycle's reads are parked, before any
    // of its observations can consume a cause.
    parts.cycle.apply_lock_state(true, true, 45_000);
    parts.cycle.apply_lock_state(false, true, 50_000);
    parts.dispatcher.release();
    let _ = runner.join().expect("the old cycle thread");
    let old_dispatches = lock(&parts.dispatcher.calls).len();

    // The newer forced request survived the old cycle's completion: the
    // immediate next cycle reads both targets despite their young cache.
    run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        old_dispatches + 2,
        "the newer forced request was not erased"
    );
    // The catch-up is spent once: the next cycle's young cache defers.
    // The forced read consumed the mid-flight cause on its own successful
    // check — the honest engine contract — so the following long span has
    // no cause to cite and its would-be gap stays UNCLASSIFIED, having
    // persisted nothing.
    let once = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        old_dispatches + 2,
        "one catch-up, not two"
    );
    assert_eq!(once.info.state, NotifierState::Running);
    parts.clock.store(260_000, SeqCst);
    let unclassified = run(&parts);
    assert_eq!(
        unclassified
            .failures
            .iter()
            .filter(|failure| failure.reason == cycle::FailureReason::Engine)
            .count(),
        2,
        "a cause-less long span is the engine's own honest refusal"
    );
    for target in ["t0", "t1"] {
        let frame = parts
            .service
            .observation(target, CADENCE)
            .expect("answers")
            .expect("the frame from the forced read");
        assert_eq!(
            frame.checked_at,
            Some(40_000),
            "the unclassified gap attempt persisted nothing"
        );
    }

    // The cause-survival oracle: a SECOND gated cycle, parked mid-reads,
    // takes a mid-flight unlock whose causes land in the emptied slots;
    // the old cycle completes without consuming them, and the long span's
    // recovery read closes both gaps with the surviving locked cause.
    parts.clock.store(291_000, SeqCst);
    *lock(&parts.dispatcher.gate.0) = false;
    let cycle = Arc::clone(&parts.cycle);
    let runner = std::thread::spawn(move || run_cycle(&cycle));
    await_condition("two reads parked again", || {
        parts.dispatcher.in_flight.load(SeqCst) == 2
    });
    parts.cycle.apply_lock_state(true, true, 292_000);
    parts.cycle.apply_lock_state(false, true, 293_000);
    parts.dispatcher.release();
    let _ = runner.join().expect("the second cycle thread");
    parts.clock.store(482_000, SeqCst);
    parts.dispatcher.set_reach("t0", ClusterReach::Reached);
    parts.dispatcher.set_reach("t1", ClusterReach::Reached);
    let recovery = run(&parts);
    assert!(
        recovery.failures.is_empty(),
        "the surviving causes judge the span: {:?}",
        recovery.failures
    );
    let snap = snapshot(&parts);
    assert_eq!(
        snap.items
            .iter()
            .filter(|item| item.kind == InboxKind::Gap)
            .count(),
        2,
        "both targets' surviving causes closed their spans"
    );
    for item in snap.items.iter().filter(|item| item.kind == InboxKind::Gap) {
        assert!(item.title.contains("locked"), "{}", item.title);
    }

    // A rapid lock/unlock is one catch-up request.
    parts.cycle.apply_lock_state(true, true, 455_000);
    parts.cycle.apply_lock_state(false, true, 455_000);
    parts.clock.store(455_000, SeqCst);
    run(&parts);
    let after_catch_up = lock(&parts.dispatcher.calls).len();
    assert_eq!(
        after_catch_up,
        old_dispatches + 10,
        "the rapid pair still forces both reads"
    );
    let quiet = run(&parts);
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        after_catch_up,
        "the catch-up fired once"
    );
    let _ = quiet;

    // A protected→files transition while still locked ends the pause and
    // resumes the class without a forced catch-up.
    parts.cycle.apply_lock_state(true, true, 460_000);
    parts.cycle.apply_lock_state(true, false, 460_000);
    parts.clock.store(457_000, SeqCst);
    let resumed = run(&parts);
    assert_eq!(
        resumed.info.state,
        NotifierState::Running,
        "the protected pause did not survive the transition"
    );
    assert_eq!(
        lock(&parts.dispatcher.calls).len(),
        after_catch_up,
        "resumed, but no forced catch-up: the young cache defers"
    );
    let paused_check = {
        parts.cycle.apply_lock_state(true, true, 470_000);
        let report = run(&parts);
        parts.cycle.apply_lock_state(false, true, 470_000);
        report
    };
    assert!(matches!(
        paused_check.info.state,
        NotifierState::Paused { since } if since == 470_000
    ));
}

// ── 15: the plans section names the unknown approvals' diagnostic ──────

/// A sample whose PLANS section carries Core's own not-read error and no
/// approval count answers the pulse with Core's sanitized sentence as the
/// actual section diagnostic — the apps section is never blamed.
#[test]
fn cycle_unknown_approvals_name_the_plans_sections_own_diagnostic() {
    let parts = mount(&[TARGET]);
    parts.dispatcher.set_plans_error(
        TARGET,
        UiError {
            code: Some("apprafter::cluster::kube_failed".into()),
            message: "the fixture plans get failed".into(),
            help: None,
            causes: vec![],
            fields: std::collections::BTreeMap::new(),
        },
    );
    let report = run(&parts);
    let pulse = pulse_of(&report, TARGET);
    assert_eq!(pulse.approvals, None);
    assert_eq!(
        pulse.approvals_unknown_reason.as_deref(),
        Some("the fixture plans get failed"),
        "Core's own plans diagnostic, verbatim"
    );
}

// ── 16: a cached Core refusal cannot bypass the read guard ─────────────

/// A foreground interest accepts Core's own StoreRefused report into the
/// cache before any cycle. The first cycle's cached path must classify it
/// at the common observation boundary — the cycle stops with Core's
/// original error, names the target, and NEVER commits the refused sample
/// (the durable stamp stays absent). The recovery read then commits.
#[test]
fn cycle_cached_core_refusal_cannot_commit() {
    let parts = mount(&[TARGET]);
    let refused = UiError {
        code: Some("apprafter::secrets::store_locked".into()),
        message: "the fixture store refused the cached read".into(),
        help: None,
        causes: vec![],
        fields: std::collections::BTreeMap::new(),
    };
    parts.dispatcher.set_reach(
        TARGET,
        ClusterReach::StoreRefused {
            error: refused.clone(),
        },
    );
    let interest: Interest = parts
        .registry
        .join(TARGET, ReadKind::Status)
        .expect("joins");
    assert!(matches!(
        interest.wait(),
        Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { .. })))
    ));
    drop(interest);

    let report = run(&parts);
    assert_eq!(lock(&parts.dispatcher.calls).len(), 1);
    assert!(
        matches!(
            &report.info.state,
            NotifierState::StoreRefused { reason }
                if reason.message == "the fixture store refused the cached read"
                    && reason.code == refused.code
        ),
        "Core's original refusal through the cache path: {:?}",
        report.info.state
    );
    assert_eq!(
        report.failures,
        vec![cycle::TargetFailure {
            target: TARGET.to_string(),
            reason: cycle::FailureReason::Store,
        }]
    );
    assert!(
        parts
            .service
            .observation(TARGET, CADENCE)
            .expect("answers")
            .is_none(),
        "the refused sample was never observed, never stamped"
    );
    assert!(snapshot(&parts).items.is_empty());

    // The recovery read commits normally.
    parts.clock.store(40_000, SeqCst);
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    let recovery = run(&parts);
    assert_eq!(recovery.info.state, NotifierState::Running);
    assert_eq!(calls_for(&parts, TARGET), 2, "the recovery read ran");
    let frame = parts
        .service
        .observation(TARGET, CADENCE)
        .expect("answers")
        .expect("saved");
    assert_eq!(frame.checked_at, Some(40_000), "the recovery stamped");
}

// ── 17: a Core enumeration failure captures the outage's cause ─────────

/// After a real baseline, a corrupt global config makes Core's
/// enumeration refuse: the cycle answers Core's own error, and the
/// outage's store-refused history is captured. Restoring the exact bytes
/// lets the recovery read close the long span with that cause.
#[test]
fn cycle_enumeration_failure_captures_the_recovery_cause() {
    let parts = mount(&[TARGET]);
    run(&parts);
    let file = parts.store.global_config_file();
    let original = std::fs::read(&file).ok();
    std::fs::write(&file, b"wi810 corrupt global").expect("the hostile fixture");
    parts.clock.store(210_000, SeqCst);
    match parts.cycle.run_cycle() {
        Err(cycle::CycleRefusal::Core(_)) => {}
        other => panic!("Core's enumeration refusal: {other:?}"),
    }
    match original {
        Some(bytes) => std::fs::write(&file, bytes).expect("the original bytes"),
        None => std::fs::remove_file(&file).expect("the fixture file was absent originally"),
    }

    // The recovery read closes the >3-cadence span with the captured
    // store-refused cause — proof the outage's history survived the
    // enumeration failure.
    parts.clock.store(220_000, SeqCst);
    let recovery = run(&parts);
    assert_eq!(recovery.info.state, NotifierState::Running);
    assert!(recovery.failures.is_empty(), "{:?}", recovery.failures);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "exactly the recovery gap row");
    assert_eq!(snap.items[0].kind, InboxKind::Gap);
    assert!(
        snap.items[0]
            .title
            .contains("the target store could not be used"),
        "the captured cause's words: {}",
        snap.items[0].title
    );
}

// ── 18: causes without an intervening check retain the first reason ────

/// A pause/unlock captures a Locked cause; an outage cycle then captures
/// a newer store-refused cause while the first is still pending. No check
/// succeeded between them, so recovery must retain the first reason.
#[test]
fn cycle_first_cause_survives_later_refusals_without_a_successful_check() {
    let parts = mount(&[TARGET]);
    run(&parts);
    parts.cycle.apply_lock_state(true, true, 1_100);
    parts.cycle.apply_lock_state(false, true, 1_100);

    let file = parts
        .dir
        .path()
        .join("notifier")
        .join(format!("inbox-{}.json", key().hex()));
    let original = std::fs::read(&file).expect("the baseline frames");
    std::fs::write(&file, b"wi810 corrupt bytes").expect("the hostile fixture");
    parts.dispatcher.set_reach(
        TARGET,
        ClusterReach::StoreRefused {
            error: UiError {
                code: Some("apprafter::secrets::store_locked".into()),
                message: "the fixture store refused the outage".into(),
                help: None,
                causes: vec![],
                fields: std::collections::BTreeMap::new(),
            },
        },
    );
    parts.clock.store(211_000, SeqCst);
    let outage = run(&parts);
    assert!(
        matches!(
            &outage.info.state,
            NotifierState::StoreRefused { reason }
                if reason.message == "the fixture store refused the outage"
        ),
        "the outage refusal: {:?}",
        outage.info.state
    );

    std::fs::write(&file, &original).expect("the original frames are restored");
    parts.clock.store(221_000, SeqCst);
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    let recovery = run(&parts);
    assert_eq!(recovery.info.state, NotifierState::Running);
    assert!(recovery.failures.is_empty(), "{:?}", recovery.failures);
    let snap = snapshot(&parts);
    assert_eq!(snap.items.len(), 1, "exactly the recovery gap row");
    assert!(
        snap.items[0].title.contains("locked"),
        "the FIRST cause's words survive the later outage: {}",
        snap.items[0].title
    );
}

/// The old read has already been accepted when a protected pause arrives,
/// but its durable commit has not run. That commit consumes the earlier
/// store-refused span; the pause belongs to the next span, not either
/// an overwrite of the first reason or a cause erased by the old commit.
#[test]
fn cycle_a_post_acceptance_pause_survives_a_commit_with_an_older_cause() {
    let mut parts = mount(&[TARGET]);
    let armed = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let clock = Arc::clone(&parts.clock);
    let registry = Arc::clone(&parts.registry);
    let arm = Arc::clone(&armed);
    let signal = Arc::clone(&entered);
    let wait = Arc::clone(&gate);
    parts.cycle = Arc::new(NotifierCycle::new(
        Context::for_desktop(parts.dir.path().to_path_buf(), "http://unused"),
        Arc::clone(&parts.registry),
        Arc::clone(&parts.service),
        Box::new(move || {
            if arm.load(SeqCst)
                && registry
                    .status_snapshot(TARGET)
                    .is_some_and(|sample| sample.checked_at == 301_000)
                && arm.swap(false, SeqCst)
            {
                // This is observe_sample's found_at clock, after accepted
                // delivery and before service.observe, with no guard held.
                signal.store(true, SeqCst);
                let mut open = lock(&wait.0);
                while !*open {
                    open = wait.1.wait(open).unwrap_or_else(PoisonError::into_inner);
                }
            }
            clock.load(SeqCst)
        }),
    ));
    run(&parts);
    parts.clock.store(61_000, SeqCst);
    parts.dispatcher.set_reach(
        TARGET,
        ClusterReach::StoreRefused {
            error: plain_error(),
        },
    );
    assert!(matches!(
        run(&parts).info.state,
        NotifierState::StoreRefused { .. }
    ));

    parts.clock.store(301_000, SeqCst);
    parts.dispatcher.set_reach(TARGET, ClusterReach::Reached);
    armed.store(true, SeqCst);
    let cycle = Arc::clone(&parts.cycle);
    let runner = std::thread::spawn(move || run_cycle(&cycle));
    await_condition("old sample accepted, commit not started", || {
        entered.load(SeqCst)
    });
    parts.registry.apply_lock_state(true, true);
    parts.cycle.apply_lock_state(true, true, 310_000);
    parts.clock.store(323_000, SeqCst);
    parts.registry.apply_lock_state(false, true);
    parts.cycle.apply_lock_state(false, true, 323_000);
    *lock(&gate.0) = true;
    gate.1.notify_all();
    let old = runner.join().expect("the old commit completes");
    assert!(old.failures.is_empty(), "{:?}", old.failures);
    let first = snapshot(&parts);
    assert_eq!(first.items.len(), 1);
    assert!(first.items[0]
        .title
        .contains("the target store could not be used"));
    assert_eq!(
        parts
            .service
            .observation(TARGET, CADENCE)
            .unwrap()
            .unwrap()
            .checked_at,
        Some(301_000)
    );

    // The next actual check closes the later span with its own FIRST
    // cause, even though the prior commit completed after that capture.
    parts.clock.store(600_000, SeqCst);
    let next = run(&parts);
    assert!(next.failures.is_empty(), "{:?}", next.failures);
    let rows = snapshot(&parts);
    assert_eq!(rows.items.len(), 2);
    assert_eq!(
        rows.items
            .iter()
            .filter(|row| row.title.contains("locked"))
            .count(),
        1
    );
    assert_eq!(
        rows.items
            .iter()
            .filter(|row| row.title.contains("the target store could not be used"))
            .count(),
        1
    );

    // Neither consumed cause may leak into a third, unexplained span.
    parts.clock.store(900_001, SeqCst);
    let unexplained = run(&parts);
    assert_eq!(unexplained.failures.len(), 1);
    assert_eq!(unexplained.failures[0].reason, cycle::FailureReason::Engine);
    assert_eq!(snapshot(&parts).items.len(), 2);
    assert_eq!(
        parts
            .service
            .observation(TARGET, CADENCE)
            .unwrap()
            .unwrap()
            .checked_at,
        Some(600_000)
    );
}

// ── 19: one protected unlock catches up every enabled target exactly once

/// Two enabled targets and one disabled one, stored through the service's
/// own toggle API: the baseline reads only the enabled pair, once each. A
/// protected pause reads nothing and keeps every known pulse. The
/// protected unlock while the baseline is still FRESH (age 9s < 30s — the
/// young cached view an ordinary cycle defers) must override the cache and
/// force exactly one read per enabled target, never the disabled one. The
/// short pause (span ≤ three cadences) is no gap and mints no row; the
/// spent catch-up never repeats: the young caches defer, the frames stand.
#[test]
fn cycle_protected_unlock_catches_up_every_enabled_target_once() {
    let parts = mount(&["t0", "t1", "off"]);
    parts.service.toggle_set("off", None, false).expect("off");

    // The accepted baseline: each enabled target read exactly once.
    let first = run(&parts);
    assert_eq!(first.info.state, NotifierState::Running);
    assert_eq!(calls_for(&parts, "t0"), 1, "the baseline read t0");
    assert_eq!(calls_for(&parts, "t1"), 1, "the baseline read t1");
    assert_eq!(
        calls_for(&parts, "off"),
        0,
        "a disabled target is never dispatched"
    );
    for target in ["t0", "t1"] {
        let frame = parts
            .service
            .observation(target, CADENCE)
            .expect("answers")
            .expect("the baseline frame");
        assert_eq!(
            frame.checked_at,
            Some(1_000),
            "{target}: the baseline stamped"
        );
    }
    assert!(
        parts
            .service
            .observation("off", CADENCE)
            .expect("answers")
            .is_none(),
        "the disabled target was never observed"
    );

    // The protected pause: no reads, Paused on its own stamp, every known
    // pulse preserved verbatim — the disabled one still named, still off.
    parts.cycle.apply_lock_state(true, true, 2_000);
    let paused = run(&parts);
    assert!(matches!(
        paused.info.state,
        NotifierState::Paused { since } if since == 2_000
    ));
    assert_eq!(paused.info.targets.len(), 3, "all three known pulses kept");
    assert!(!pulse_of(&paused, "off").enabled);
    assert_eq!(pulse_of(&paused, "t0").checked_at, Some(1_000));
    assert_eq!(pulse_of(&paused, "t1").checked_at, Some(1_000));
    assert_eq!(calls_for(&parts, "t0"), 1, "a pause reads nothing");
    assert_eq!(calls_for(&parts, "t1"), 1);
    assert_eq!(calls_for(&parts, "off"), 0);

    // The protected unlock while the baseline is still fresh: the catch-up
    // overrides the young cached views and reads EVERY enabled target
    // exactly once; the disabled one stays unread.
    parts.clock.store(10_000, SeqCst);
    parts.cycle.apply_lock_state(false, true, 10_000);
    let catch_up = run(&parts);
    assert_eq!(catch_up.info.state, NotifierState::Running);
    assert_eq!(calls_for(&parts, "t0"), 2, "one forced catch-up read");
    assert_eq!(calls_for(&parts, "t1"), 2, "one forced catch-up read");
    assert_eq!(calls_for(&parts, "off"), 0, "still never read");
    assert!(catch_up.failures.is_empty(), "{:?}", catch_up.failures);
    for target in ["t0", "t1"] {
        let frame = parts
            .service
            .observation(target, CADENCE)
            .expect("answers")
            .expect("the catch-up frame");
        assert_eq!(
            frame.checked_at,
            Some(10_000),
            "{target}: the catch-up stamped"
        );
        assert_eq!(pulse_of(&catch_up, target).checked_at, Some(10_000));
    }
    // The short pause's span is no gap whatever the captured cause: no row
    // is invented, and the disabled target stays unobserved.
    assert!(snapshot(&parts).items.is_empty());
    assert!(parts
        .service
        .observation("off", CADENCE)
        .expect("answers")
        .is_none());

    // The next cycle at the unchanged clock: the catch-up was spent once,
    // the young cached views defer, nothing repeats and nothing restamps.
    let quiet = run(&parts);
    assert_eq!(quiet.info.state, NotifierState::Running);
    assert_eq!(calls_for(&parts, "t0"), 2, "no repeated catch-up");
    assert_eq!(calls_for(&parts, "t1"), 2, "no repeated catch-up");
    assert_eq!(calls_for(&parts, "off"), 0);
    assert!(quiet.failures.is_empty(), "{:?}", quiet.failures);
    assert!(
        snapshot(&parts).items.is_empty(),
        "the ProvidedView duplicates nothing"
    );
    for target in ["t0", "t1"] {
        let frame = parts
            .service
            .observation(target, CADENCE)
            .expect("answers")
            .expect("the frame stands");
        assert_eq!(frame.checked_at, Some(10_000), "{target}: never restamped");
        assert_eq!(pulse_of(&quiet, target).checked_at, Some(10_000));
    }
    assert!(!pulse_of(&quiet, "off").enabled);
    assert_eq!(pulse_of(&quiet, "off").checked_at, None);
}

// ── 20: WI-977 — the commit's carried approval notices ─────────────────

/// One scripted plan (a complete B36 identity; its classification is a fact
/// that must never reach the carried notice).
fn plan(namespace: &str, name: &str, created: &str) -> PendingPlan {
    PendingPlan {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        classification: Some("critical".to_string()),
        created: Some(created.to_string()),
    }
}

/// The REAL observation → durable commit → cycle carry: each target's first
/// comparable read puts its approvals in the Inbox ONLY; a later read whose
/// commit genuinely newly persists two plans for prod carries ONE generic
/// candidate with count 2 beside staging's own single notice — per target,
/// never mixed, no plan field anywhere; a repeated read, a repeated cached
/// view and a failed read carry nothing at all.
#[test]
fn cycle_commit_carries_generic_approval_notices_per_target() {
    let parts = mount(&[TARGET, "staging"]);
    parts.dispatcher.set_plan_set(
        TARGET,
        vec![plan("fixture", "plan-1", "2026-11-05T00:00:00Z")],
    );
    parts.dispatcher.set_plan_set(
        "staging",
        vec![plan("fixture", "staging-1", "2026-11-05T00:00:00Z")],
    );

    // Cycle 1: each target's FIRST comparable read — initial markers are
    // inbox-only facts, so the Inbox grows and no notice is carried.
    let first = run(&parts);
    assert!(
        first.approval_notices.is_empty(),
        "initial facts notify nobody"
    );
    let snap = snapshot(&parts);
    assert_eq!(
        snap.items.len(),
        2,
        "both initial approvals went to the Inbox"
    );
    assert!(snap
        .items
        .iter()
        .all(|item| item.kind == InboxKind::Approval));

    // Cycle 2 re-reads (the cache is stale): prod genuinely gains two new
    // plans in one commit, staging one of its own.
    parts.clock.store(61_000, SeqCst);
    parts.dispatcher.set_plan_set(
        TARGET,
        vec![
            plan("fixture", "plan-1", "2026-11-05T00:00:00Z"),
            plan("fixture", "plan-2", "2026-11-10T00:00:00Z"),
            plan("fixture", "plan-3", "2026-11-15T00:00:00Z"),
        ],
    );
    parts.dispatcher.set_plan_set(
        "staging",
        vec![
            plan("fixture", "staging-1", "2026-11-05T00:00:00Z"),
            plan("fixture", "staging-2", "2026-11-10T00:00:00Z"),
        ],
    );
    let second = run(&parts);
    assert_eq!(second.info.state, NotifierState::Running);
    assert_eq!(
        second.approval_notices.len(),
        2,
        "one notice per target, never mixed"
    );
    assert_eq!(second.approval_notices[0].target, TARGET);
    assert_eq!(
        second.approval_notices[0].eligible, 2,
        "prod's two new plans are ONE candidate with count 2"
    );
    assert_eq!(second.approval_notices[0].title, "Approval needed");
    assert_eq!(
        second.approval_notices[0].body,
        "prod: 2 changes wait for your approval"
    );
    assert_eq!(second.approval_notices[1].target, "staging");
    assert_eq!(second.approval_notices[1].eligible, 1);
    assert_eq!(second.approval_notices[1].title, "Approval needed");
    assert_eq!(
        second.approval_notices[1].body,
        "staging: 1 change waits for your approval"
    );
    assert_eq!(
        snapshot(&parts).items.len(),
        5,
        "the three genuinely new rows joined the Inbox"
    );

    // Cycle 3 re-reads the SAME plans: nothing is newly persisted, nothing
    // is carried, nothing duplicates.
    parts.clock.store(121_000, SeqCst);
    let third = run(&parts);
    assert!(
        third.approval_notices.is_empty(),
        "a repeated observation cannot re-notify"
    );
    assert_eq!(snapshot(&parts).items.len(), 5);

    // A young cached view replays the same sample as a provided view:
    // still nothing, and no fresh dispatch either.
    parts.clock.store(125_000, SeqCst);
    let fourth = run(&parts);
    assert!(
        fourth.approval_notices.is_empty(),
        "a cached replay cannot speculate"
    );
    assert_eq!(lock(&parts.dispatcher.calls).len(), 6, "no dispatch");
    assert_eq!(snapshot(&parts).items.len(), 5);

    // A failed read never observes, so it cannot commit or carry anything.
    parts.clock.store(185_000, SeqCst);
    parts.dispatcher.fail_reads.store(true, SeqCst);
    parts.dispatcher.fail_with(FailKind::NotFound);
    let fifth = run(&parts);
    assert_eq!(fifth.failures.len(), 2, "both failed reads stay named");
    assert!(
        fifth.approval_notices.is_empty(),
        "a failed observation cannot speculate"
    );
    assert_eq!(snapshot(&parts).items.len(), 5);
}
