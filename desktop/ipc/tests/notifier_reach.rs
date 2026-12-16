// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The reach hysteresis leaf (WI-717), pinned from outside the app crate: one
//! caller-owned [`ReachTracker`] per store and target maps actual core
//! fixture readings — [`fixture_status`]'s [`StatusCase::Healthy`] report with
//! one declared synthetic [`ClusterReach`] — through
//! [`project_reading`][inputs::project_reading] into the real finite state
//! machine, and the two frozen facts it may emit are asserted from that run.
//! Nothing here is a running notifier or a live producer: every reach,
//! diagnostic and stamp is synthetic scripted input, and no prebuilt UI fact
//! is ever fed in.
//!
//! Pinned rules: exactly two distinct bad observations
//! ([`ClusterReach::Unreachable`] or [`ClusterReach::Unauthorized`], mixed
//! subtypes both counting) confirm one [`InboxKind::Offline`]; replaying the
//! exact same (`checked_at`, reach kind) pair never confirms, never advances
//! the occurrence counter and never emits a duplicate; a
//! [`ClusterReach::Reached`] reading emits [`InboxKind::BackOnline`] only
//! after a real offline fact, and the five other classes never emit either
//! fact, never clear a latched offline state and are never turned into an
//! offline source; `found_at` passes through exactly (`0`/`u64::MAX`
//! included) and no error seed string ever reaches the facts or the
//! tracker's debug output; a would-be counter overflow is a structured
//! [`ReachError::CounterExhausted`] that leaves the whole tracker state
//! unchanged, reached through the test-only occurrence seed.

use std::collections::BTreeMap;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::StatusReport;
use apprafter_core::UiError;
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;

use inputs::{project_reading, ReachKind};
use reach::{BackOnlineFact, OfflineFact, ReachBatch, ReachError, ReachTracker};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so a tracker and a reading agree without any invention here.
const TARGET: &str = "fixture-prod";
/// A distinctive diagnostic seed a real [`UiError`] payload would carry; the
/// class-only facts and the tracker's own state must never repeat it.
const SEED: &str = "confidential-seed-717-unreachable-words";

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean). The report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic with the given seed words, declared input.
fn seeded_error(seed: &str) -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: seed.to_string(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::new(),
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
) -> Result<ReachBatch, ReachError> {
    let reading = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// The batch's offline fact, failing loudly on absence and on any
/// back-online fact riding alongside it.
fn expect_offline(batch: ReachBatch) -> OfflineFact {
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
fn expect_back_online(batch: ReachBatch) -> BackOnlineFact {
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
fn expect_silent(why: &str, batch: ReachBatch) {
    assert!(
        batch.offline.is_none() && batch.back_online.is_none(),
        "{why} must stay silent: {batch:?}"
    );
}

/// The standard confirming read: the second distinct bad sample at stamp
/// 2 000, with `occurrences` and `initial` pinned by the caller.
fn confirm_offline(
    tracker: &mut ReachTracker,
    report: &StatusReport,
    occurrences: u64,
    initial: bool,
) -> OfflineFact {
    let fact = expect_offline(observe(tracker, report, 2_000, 2_500).expect("the confirming read"));
    assert_eq!(fact.occurrences, occurrences, "{fact:?}");
    assert_eq!(fact.initial, initial, "{fact:?}");
    fact
}

/// Two distinct bad observations — silence on the first, no confirmation
/// from any number of replays of that exact sample, one offline fact from
/// the second distinct sample (mixed bad subtypes both count bad), naming
/// the confirming kind, counter 1, and the initial marker true because the
/// streak's first bad was this tracker's very first accepted observation.
#[test]
fn two_distinct_bad_observations_confirm_one_offline_and_replays_never_confirm() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad sample",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    for _ in 0..3 {
        expect_silent(
            "the same failed sample replayed",
            observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
        );
    }

    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, true);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
    assert_eq!(fact.found_at, 2_500, "the caller's exact stamp: {fact:?}");
}

/// A first [`ClusterReach::Reached`] reading is a non-bad baseline: it sets
/// no pending streak and makes every later offline fact non-initial.
#[test]
fn a_reached_baseline_makes_the_first_confirmed_offline_not_initial() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    expect_silent(
        "the baseline reached read",
        observe(&mut tracker, &report, 500, 500).expect("a classified read"),
    );
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad after the baseline",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, false);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
}

/// After the offline fact, the confirming sample's replay and fresh bad
/// samples alike stay silent: one confirmed offline per downtime, never a
/// duplicate.
#[test]
fn steady_bad_reads_and_replays_emit_no_duplicate_offline() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);

    for (checked_at, why) in [
        (2_000, "the confirming sample replayed"),
        (3_000, "a fresh bad sample while already offline"),
    ] {
        expect_silent(
            why,
            observe(&mut tracker, &report, checked_at, checked_at).expect("a classified read"),
        );
    }
}

/// [`ClusterReach::Reached`] confirms the return exactly once — only when
/// an offline fact was actually emitted — with the counter advancing to 2,
/// `initial` false, and every repeated reached read silent.
#[test]
fn reached_after_an_emitted_offline_confirms_back_online_exactly_once() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);

    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 3_000, 3_500).expect("the return"));
    assert_eq!(back.occurrences, 2, "{back:?}");
    assert!(!back.initial, "{back:?}");
    assert_eq!(back.source, ReachKind::Reached, "{back:?}");
    assert_eq!(back.found_at, 3_500, "the caller's exact stamp: {back:?}");

    for (checked_at, why) in [
        (3_000, "the confirming return replayed"),
        (4_000, "a fresh reached read once back online"),
    ] {
        expect_silent(
            why,
            observe(&mut tracker, &report, checked_at, checked_at).expect("a classified read"),
        );
    }
}

/// A reached read without a prior emitted offline fact never fakes a
/// back-online, and it resets a pending single failure: the next downtime
/// needs its own two distinct confirmations and is not initial.
#[test]
fn a_single_failure_then_reached_resets_without_a_false_back_online() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the only bad sample",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent(
        "the reached read with nothing to confirm",
        observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
    );

    with_reach(&mut report, unauthorized_reach(SEED));
    expect_silent(
        "the next first bad",
        observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
    );
    with_reach(&mut report, unreachable_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, false);
    assert_eq!(fact.source, ReachKind::Unreachable, "{fact:?}");
}

/// The five non-Reached, non-bad classes — both `NoCluster` whys,
/// `StoreRefused`, `ToolMissing`, `NotBootstrapped` and `Failed` — never
/// emit either fact and interrupt a pending confirmation: after the
/// interruptions two distinct bads confirm the third occurrence, and the
/// following reached read confirms the fourth. Latch retention is tested
/// separately while an actual emitted offline remains latched.
#[test]
fn the_other_five_classes_interrupt_pending_confirmation_without_emitting() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    // One full flap first: offline (1), then the return confirmed (2).
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    confirm_offline(&mut tracker, &report, 1, true);
    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 2_000, 2_500).expect("the return"));
    assert_eq!(back.occurrences, 2, "{back:?}");

    // A pending first bad, then every one of the five classes in turn:
    // each stays silent, and the streak they interrupt stays interrupted.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the pending first bad",
        observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
    );
    let interruptions = [
        no_cluster_reach(NoClusterWhy::NotProvisioned),
        no_cluster_reach(NoClusterWhy::NotCached),
        ClusterReach::StoreRefused {
            error: seeded_error(SEED),
        },
        ClusterReach::ToolMissing {
            error: seeded_error(SEED),
        },
        ClusterReach::NotBootstrapped,
        ClusterReach::Failed {
            error: seeded_error(SEED),
        },
    ];
    for (at, interrupting) in interruptions.into_iter().enumerate() {
        with_reach(&mut report, interrupting);
        expect_silent(
            "a class that never emits",
            observe(&mut tracker, &report, 4_000 + at as u64, 4_000 + at as u64)
                .expect("a classified read"),
        );
    }

    // The interrupted streak counts for nothing: a fresh first bad is
    // silent, and only the next distinct bad confirms — the third
    // occurrence overall, proving the counter survived the interruptions —
    // and the reached read after it confirms the fourth.
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the fresh first bad after the interruptions",
        observe(&mut tracker, &report, 6_000, 6_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 3, false);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 7_000, 7_500).expect("the return"));
    assert_eq!(back.occurrences, 4, "{back:?}");
}

/// Each non-Reached, non-bad class is observed while an emitted offline is
/// STILL latched. The following Reached must immediately confirm BackOnline,
/// without a new bad streak in between.
#[test]
fn the_other_five_classes_preserve_an_already_emitted_offline_latch() {
    let classes = [
        no_cluster_reach(NoClusterWhy::NotProvisioned),
        no_cluster_reach(NoClusterWhy::NotCached),
        ClusterReach::StoreRefused {
            error: seeded_error(SEED),
        },
        ClusterReach::ToolMissing {
            error: seeded_error(SEED),
        },
        ClusterReach::NotBootstrapped,
        ClusterReach::Failed {
            error: seeded_error(SEED),
        },
    ];
    for class in classes {
        let mut tracker = ReachTracker::new(TARGET);
        let mut report = fixture_report();
        with_reach(&mut report, unreachable_reach(SEED));
        expect_silent(
            "first bad",
            observe(&mut tracker, &report, 1_000, 1_500).unwrap(),
        );
        with_reach(&mut report, unauthorized_reach(SEED));
        confirm_offline(&mut tracker, &report, 1, true);

        with_reach(&mut report, class.clone());
        expect_silent(
            "non-bad class while latched",
            observe(&mut tracker, &report, 3_000, 3_500).unwrap(),
        );
        with_reach(&mut report, ClusterReach::Reached);
        let back = expect_back_online(observe(&mut tracker, &report, 4_000, 4_500).unwrap());
        assert_eq!(back.occurrences, 2, "latch lost after {class:?}");
    }
}

/// [`ClusterReach::NoCluster`] and [`ClusterReach::StoreRefused`] riding
/// between bad readings each force two brand-new distinct confirmations —
/// one bad after the interruption is never enough, and no fake healthy or
/// fake zero state is invented.
#[test]
fn unknown_classes_between_bad_reads_require_two_fresh_confirmations() {
    for (why, interrupting) in [
        ("no cluster", no_cluster_reach(NoClusterWhy::NotCached)),
        (
            "store refused",
            ClusterReach::StoreRefused {
                error: seeded_error(SEED),
            },
        ),
    ] {
        let mut tracker = ReachTracker::new(TARGET);
        let mut report = fixture_report();

        with_reach(&mut report, unreachable_reach(SEED));
        expect_silent(
            "the first bad",
            observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
        );
        with_reach(&mut report, interrupting);
        expect_silent(
            why,
            observe(&mut tracker, &report, 2_000, 2_500).expect("a classified read"),
        );

        // Only one fresh bad since the interruption: still no confirmation.
        with_reach(&mut report, unauthorized_reach(SEED));
        expect_silent(
            "the first fresh bad after the interruption",
            observe(&mut tracker, &report, 3_000, 3_500).expect("a classified read"),
        );
        with_reach(&mut report, unreachable_reach(SEED));
        let fact = confirm_offline(&mut tracker, &report, 1, false);
        assert_eq!(fact.source, ReachKind::Unreachable, "{fact:?}");
    }
}

/// The same stamp with a changed kind is a distinct observation (mixed bad
/// subtypes both count), while the identical pair replays silently however
/// often it returns — the pair is replay bookkeeping, never an event
/// identity or an age key.
#[test]
fn same_stamp_changed_kind_is_distinct_and_identical_pairs_replay() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "unreachable at the shared stamp",
        observe(&mut tracker, &report, 5_000, 5_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = expect_offline(observe(&mut tracker, &report, 5_000, 5_500).expect("the confirm"));
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
    assert_eq!(fact.found_at, 5_500, "the same caller stamp: {fact:?}");

    let mut replayed = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first sample",
        observe(&mut replayed, &report, 5_000, 5_500).expect("a classified read"),
    );
    for _ in 0..4 {
        expect_silent(
            "the identical pair replayed",
            observe(&mut replayed, &report, 5_000, 5_500).expect("a classified read"),
        );
    }
    with_reach(&mut report, unreachable_reach("a second seed"));
    let fact = expect_offline(
        observe(&mut replayed, &report, 6_000, 6_500).expect("the distinct confirm"),
    );
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    assert!(fact.initial, "{fact:?}");
}

/// A changed pair is accepted even when its stamp goes backwards: the
/// sampling clock is opaque and no ordered-staleness rule exists here.
#[test]
fn a_backwards_stamp_is_accepted_when_the_pair_changes() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the later-stamped first bad",
        observe(&mut tracker, &report, 9_000, 9_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, true);
    assert_eq!(fact.found_at, 2_500, "{fact:?}");
}

/// `found_at` reaches every fact exactly as the caller passed it — `0` and
/// [`u64::MAX`] included — never a sample stamp and never a guessed failure
/// time.
#[test]
fn found_at_passes_through_exactly_including_zero_and_max() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut tracker, &report, 1_000, 0).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = expect_offline(observe(&mut tracker, &report, 2_000, 0).expect("the confirm"));
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    assert!(fact.initial, "{fact:?}");
    assert_eq!(fact.found_at, 0, "the exact caller stamp: {fact:?}");
    assert_ne!(fact.found_at, 2_000, "never the sample stamp: {fact:?}");

    with_reach(&mut report, ClusterReach::Reached);
    let back =
        expect_back_online(observe(&mut tracker, &report, 3_000, u64::MAX).expect("the return"));
    assert_eq!(back.found_at, u64::MAX, "the exact caller stamp: {back:?}");
    assert!(!back.initial, "{back:?}");
}

/// A reading for another target is refused as a structured error and
/// changes nothing: the pending streak and the replay record are exactly as
/// they were, so the next real bad confirms the pending one directly.
#[test]
fn a_mismatched_target_is_refused_and_changes_nothing() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the pending first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );

    let mut other = StatusReport::clone(&report);
    other.target.name = "another-cluster".to_string();
    let mismatched = project_reading(&other, 1_000);
    let error = tracker
        .observe(&mismatched, 1_500)
        .expect_err("a foreign reading");
    assert_eq!(
        error,
        ReachError::TargetMismatch {
            expected: TARGET.to_string(),
            actual: "another-cluster".to_string(),
        },
        "{error:?}"
    );

    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, 1, true);
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");
}

/// Two trackers are isolated instances: one's downtime, counter and latch
/// never reach the other's — the second tracker confirms its own downtime
/// as occurrence 1, whatever the first tracker's counter already said.
#[test]
fn instances_are_isolated_per_target_tracker() {
    let mut first = ReachTracker::new(TARGET);
    let mut second = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first tracker's first bad",
        observe(&mut first, &report, 1_000, 1_500).expect("a classified read"),
    );
    expect_silent(
        "the second tracker's first bad",
        observe(&mut second, &report, 1_000, 1_500).expect("a classified read"),
    );

    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut first, &report, 1, true);
    assert_eq!(fact.occurrences, 1, "{fact:?}");
    let own = confirm_offline(&mut second, &report, 1, true);
    assert_eq!(own.occurrences, 1, "the second counts its own: {own:?}");
}

/// The occurrence counter never wraps, saturates or panics: at
/// [`u64::MAX`] a confirming read is a structured
/// [`ReachError::CounterExhausted`], the whole tracker state — replay
/// record, streak, latch, counter — is unchanged, a retry errs again, the
/// non-emitting reads still classify, and nothing is latched that never
/// happened.
#[test]
fn counter_overflow_leaves_the_whole_state_unchanged() {
    let mut tracker = ReachTracker::seed_occurrences(TARGET, u64::MAX);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad emits nothing and still commits",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    assert_eq!(
        observe(&mut tracker, &report, 2_000, 2_500),
        Err(ReachError::CounterExhausted),
        "the confirming read must refuse to wrap"
    );
    assert_eq!(
        observe(&mut tracker, &report, 2_000, 2_500),
        Err(ReachError::CounterExhausted),
        "the retry errs again: no state moved"
    );
    with_reach(&mut report, unreachable_reach(SEED));
    assert_eq!(
        observe(&mut tracker, &report, 3_000, 3_500),
        Err(ReachError::CounterExhausted),
        "the streak is still pending, so this confirms into the overflow"
    );

    with_reach(&mut report, no_cluster_reach(NoClusterWhy::NotCached));
    expect_silent(
        "a class that never emits still classifies",
        observe(&mut tracker, &report, 4_000, 4_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    expect_silent(
        "a fresh first bad still classifies",
        observe(&mut tracker, &report, 5_000, 5_500).expect("a classified read"),
    );

    // Nothing ever emitted, so nothing may be latched: a reached read must
    // stay silent rather than confirm a return that never went out.
    with_reach(&mut report, ClusterReach::Reached);
    expect_silent(
        "reached with nothing ever emitted",
        observe(&mut tracker, &report, 6_000, 6_500).expect("a classified read"),
    );
}

/// The back-online emission hits the same boundary: at a full counter the
/// return is refused, the offline latch and the whole state stay as they
/// were, and the already-offline bad read emits no new fact and no error.
#[test]
fn back_online_overflow_preserves_the_offline_latch() {
    let mut tracker = ReachTracker::seed_occurrences(TARGET, u64::MAX - 1);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let fact = confirm_offline(&mut tracker, &report, u64::MAX, true);
    assert_eq!(fact.occurrences, u64::MAX, "the last representable event");

    with_reach(&mut report, ClusterReach::Reached);
    assert_eq!(
        observe(&mut tracker, &report, 3_000, 3_500),
        Err(ReachError::CounterExhausted),
        "the return must refuse to wrap"
    );
    assert_eq!(
        observe(&mut tracker, &report, 4_000, 4_500),
        Err(ReachError::CounterExhausted),
        "a different stamp errs again: no state moved"
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    expect_silent(
        "the already-offline bad read",
        observe(&mut tracker, &report, 5_000, 5_500).expect("a classified read"),
    );
    with_reach(&mut report, ClusterReach::Reached);
    assert_eq!(
        observe(&mut tracker, &report, 6_000, 6_500),
        Err(ReachError::CounterExhausted),
        "the latch survived, so the next return still tries to emit"
    );
}

/// The diagnostic payloads stay behind: the seeded error words appear
/// nowhere in a fact batch or in the tracker's own debug output — the facts
/// carry classes, counters and stamps only — and nothing here serializes.
#[test]
fn error_seed_words_never_reach_the_facts_or_the_tracker_debug() {
    let mut tracker = ReachTracker::new(TARGET);
    let mut report = fixture_report();

    with_reach(&mut report, unreachable_reach(SEED));
    expect_silent(
        "the first bad",
        observe(&mut tracker, &report, 1_000, 1_500).expect("a classified read"),
    );
    with_reach(&mut report, unauthorized_reach(SEED));
    let batch = observe(&mut tracker, &report, 2_000, 2_500).expect("the confirm");
    let fact = expect_offline(batch.clone());
    assert_eq!(fact.source, ReachKind::Unauthorized, "{fact:?}");

    let batch_debug = format!("{batch:?}");
    let tracker_debug = format!("{tracker:?}");
    assert!(
        !batch_debug.contains(SEED),
        "the batch leaked diagnostics: {batch_debug}"
    );
    assert!(
        !tracker_debug.contains(SEED),
        "the tracker leaked diagnostics: {tracker_debug}"
    );
    assert_eq!(
        batch.target, TARGET,
        "the batch names only the target: {batch:?}"
    );
}
