// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-704: the desktop notifier's pure sampling seam — one injected clock instant before
//! one reader call, the report moved back intact.
//!
//! Same supervisor-approved harness as the WI-702 input tests: the app-owned module
//! `desktop/src-tauri/src/notifier/reader.rs` is included by path into this existing
//! `apprafter-core` target, so it compiles against the real public Core types without
//! wiring the desktop crate. The script, the clocks and every error below are test-only:
//! a [`Scripted`] reader plays back actual Core [`StatusReport`] values (the core's own
//! pure `fixture_status` pipeline for the ordinary reads, hand-built synthetic values for
//! the error and mismatch scripts) and refuses with its own [`ScriptError`] when the
//! queue is out. No store, auth, provider, cluster, tool, process, sleep or wall clock.
//!
//! No actual read adapter lives here: [`reader::ClusterReader`] is the planned pure seam,
//! and the first production native adapter is a separately scoped future leaf.

#![cfg(feature = "test-support")]

#[path = "../../../desktop/src-tauri/src/notifier/inputs.rs"]
mod inputs;

#[path = "../../../desktop/src-tauri/src/notifier/reader.rs"]
mod reader;

use std::collections::VecDeque;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{Health, StatusReport, StatusSummary, TargetHeader};

use reader::{read_sampled, Clock, ClusterReader, SampleError};

/// The scripted reader's own failures: queue exhaustion is explicit, never a fake
/// successful report, and the cancellation-like failure is returned unchanged.
#[derive(Debug, PartialEq)]
enum ScriptError {
    Exhausted,
    Cancelled,
}

/// One call one outcome: the caller's target the script demands, then the answer.
type ScriptEntry = (String, Result<StatusReport, ScriptError>);

/// A test-only stand-in: replays owned entries in order, records every call it saw, and
/// owns its failures — no manufactured Core error anywhere.
struct Scripted {
    script: VecDeque<ScriptEntry>,
    calls: Vec<(String, u64)>,
}

impl Scripted {
    fn new(script: ScriptEntryList) -> Self {
        Self {
            script: script.0,
            calls: Vec::new(),
        }
    }

    /// The `at` values the reader actually received, the caller's targets alongside.
    fn saw(&self) -> &[(String, u64)] {
        &self.calls
    }
}

impl ClusterReader for Scripted {
    type Error = ScriptError;

    fn read(&mut self, target: &str, at: u64) -> Result<StatusReport, Self::Error> {
        self.calls.push((target.to_string(), at));
        let (_, outcome) = self.script.pop_front().ok_or(ScriptError::Exhausted)?;
        outcome
    }
}

/// The only way to hand a script to [`Scripted`], so exhaustion is never manufactured by
/// the reader itself.
struct ScriptEntryList(VecDeque<ScriptEntry>);

/// A fixed clock that counts its calls: `u64::MAX` and `0` are legitimate instants.
struct FixedClock {
    value: u64,
    calls: usize,
}

impl FixedClock {
    fn at(value: u64) -> Self {
        Self { value, calls: 0 }
    }
}

impl Clock for FixedClock {
    fn now_millis(&mut self) -> u64 {
        self.calls += 1;
        self.value
    }
}

/// A stepping clock: each sampled instant is exact, taken from the caller's seed and step.
struct SteppingClock {
    next: u64,
    step: u64,
    calls: usize,
}

impl SteppingClock {
    fn from(next: u64, step: u64) -> Self {
        Self {
            next,
            step,
            calls: 0,
        }
    }
}

impl Clock for SteppingClock {
    fn now_millis(&mut self) -> u64 {
        self.calls += 1;
        let now = self.next;
        self.next = self.next.saturating_add(self.step);
        now
    }
}

/// A bare real-Core report the script owns: every cluster half unchecked, identity only.
fn scripted_report(name: &str, reach: ClusterReach, health: Health) -> StatusReport {
    StatusReport {
        target: TargetHeader {
            name: name.to_string(),
            cluster_name: None,
            tier: None,
            provider: None,
        },
        reach,
        platform: apprafter_core::status::Section::NotChecked,
        backups: None,
        apps: apprafter_core::status::Section::NotChecked,
        plans: apprafter_core::status::Section::NotChecked,
        summary: StatusSummary {
            health,
            approvals: None,
            problem_apps: None,
            platform_version: None,
            upgrade_available: None,
            node_disk_pressure: false,
        },
    }
}

fn ok_entry(target: &str, report: StatusReport) -> ScriptEntry {
    (target.to_string(), Ok(report))
}

fn err_entry(target: &str, error: ScriptError) -> ScriptEntry {
    (target.to_string(), Err(error))
}

fn script(entries: Vec<ScriptEntry>) -> ScriptEntryList {
    ScriptEntryList(entries.into())
}

fn fixture(case: StatusCase) -> StatusReport {
    fixture_status(case, fixed_now()).expect("the fixture read")
}

const A: &str = "fixture-prod";
const B: &str = "scripted-other";

#[test]
fn the_fixture_healthy_report_is_moved_back_with_the_injected_instant() {
    let report = fixture(StatusCase::Healthy);
    let want = report.clone();
    let mut reader = Scripted::new(script(vec![ok_entry(A, report)]));
    let mut clock = FixedClock::at(apprafter_core::fixtures::report::FIXED_EPOCH_MS);

    let sample = read_sampled(&mut reader, &mut clock, A).expect("the sample");

    assert_eq!(sample.report, want, "the report is moved back intact");
    assert_eq!(
        sample.checked_at,
        apprafter_core::fixtures::report::FIXED_EPOCH_MS
    );
    assert_eq!(clock.calls, 1, "exactly one clock sample, no hidden calls");
    assert_eq!(reader.saw(), [(A.to_string(), sample.checked_at)]);
}

#[test]
fn a_target_sequence_keeps_every_sample_exact_and_repeats_honestly() {
    // The prescribed replay: healthy -> unknown -> healthy for one target; no transition,
    // no dedupe, no recovery — the second healthy is preserved because it is a new sample.
    let first = fixture(StatusCase::Healthy);
    let unreach = fixture(StatusCase::Unreachable);
    let third = fixture(StatusCase::Healthy);
    let mut reader = Scripted::new(script(vec![
        ok_entry(A, first.clone()),
        ok_entry(A, unreach.clone()),
        ok_entry(A, third.clone()),
    ]));
    let mut clock = SteppingClock::from(0, apprafter_core::fixtures::report::FIXED_EPOCH_MS);

    let s1 = read_sampled(&mut reader, &mut clock, A).expect("sample 1");
    assert_eq!(s1.report, first);
    assert_eq!(s1.checked_at, 0);
    let s2 = read_sampled(&mut reader, &mut clock, A).expect("sample 2");
    assert_eq!(s2.report, unreach);
    assert!(matches!(s2.report.reach, ClusterReach::Unreachable { .. }));
    assert_eq!(
        s2.checked_at,
        apprafter_core::fixtures::report::FIXED_EPOCH_MS
    );
    let s3 = read_sampled(&mut reader, &mut clock, A).expect("sample 3");
    assert_eq!(s3.report, third);
    assert_eq!(s3.report, first, "the repeat is exact, not merged away");
    assert_eq!(
        s3.checked_at,
        2 * apprafter_core::fixtures::report::FIXED_EPOCH_MS
    );

    assert_eq!(clock.calls, 3, "one sample per attempt, nothing extra");
    let saw: Vec<u64> = reader.saw().iter().map(|(_, at)| *at).collect();
    assert_eq!(
        saw,
        vec![
            0,
            apprafter_core::fixtures::report::FIXED_EPOCH_MS,
            2 * apprafter_core::fixtures::report::FIXED_EPOCH_MS
        ],
        "the reader saw each instant the clock produced"
    );
}

#[test]
fn interleaved_target_samples_keep_each_report_with_its_own_target() {
    let mut a = fixture(StatusCase::Healthy);
    a.target.name = A.to_string();
    let b = scripted_report(B, ClusterReach::NotBootstrapped, Health::Unknown);
    let a_later = scripted_report(A, ClusterReach::Reached, Health::Failing);
    let mut reader = Scripted::new(script(vec![
        ok_entry(A, a.clone()),
        ok_entry(B, b.clone()),
        ok_entry(A, a_later.clone()),
    ]));
    let mut clock = SteppingClock::from(7, 1_000);

    let a1 = read_sampled(&mut reader, &mut clock, A).expect("the A sample");
    assert_eq!(a1.report.target.name, A);
    assert_eq!(a1.report, a);
    assert_eq!(a1.checked_at, 7);
    let b1 = read_sampled(&mut reader, &mut clock, B).expect("the B sample");
    assert_eq!(b1.report.target.name, B);
    assert_eq!(b1.report, b);
    assert!(matches!(b1.report.reach, ClusterReach::NotBootstrapped));
    let a2 = read_sampled(&mut reader, &mut clock, A).expect("the later A sample");
    assert_eq!(a2.report, a_later);
    assert_eq!(a2.checked_at, 2_007);

    assert_eq!(clock.calls, 3);
    let saw: Vec<String> = reader.saw().iter().map(|(t, _)| t.clone()).collect();
    assert_eq!(saw, vec![A, B, A], "each request kept its own target");
}

#[test]
fn the_platform_forbidden_fixture_sample_keeps_reached_with_attention() {
    let report = fixture(StatusCase::PlatformForbidden);
    let want = report.clone();
    let mut reader = Scripted::new(script(vec![ok_entry(A, report)]));
    let mut clock = FixedClock::at(42);

    let sample = read_sampled(&mut reader, &mut clock, A).expect("the sample");
    assert_eq!(sample.report, want);
    assert!(matches!(sample.report.reach, ClusterReach::Reached));
    assert_eq!(sample.report.summary.health, Health::Attention);
    assert_eq!(sample.checked_at, 42);
    assert_eq!(clock.calls, 1);
}

#[test]
fn edge_instants_zero_and_max_stay_exact_without_any_arithmetic() {
    let mut reader = Scripted::new(script(vec![
        ok_entry(A, scripted_report(A, ClusterReach::Reached, Health::Ok)),
        ok_entry(A, scripted_report(A, ClusterReach::Reached, Health::Ok)),
    ]));
    let mut zero = FixedClock::at(0);
    let sample = read_sampled(&mut reader, &mut zero, A).expect("the zero sample");
    assert_eq!(sample.checked_at, 0);
    assert_eq!(reader.saw(), [(A.to_string(), 0)]);

    let mut largest = FixedClock::at(u64::MAX);
    let sample = read_sampled(&mut reader, &mut largest, A).expect("the max sample");
    assert_eq!(sample.checked_at, u64::MAX);
    assert_eq!(reader.saw().last(), Some(&(A.to_string(), u64::MAX)));
    assert_eq!(zero.calls + largest.calls, 2, "one clock sample per read");
}

#[test]
fn an_opaque_reader_failure_propagates_unchanged_with_no_sample() {
    // The cancellation-like scripted failure: returned whole, never converted into a
    // report, a reach class or any fake success — and the clock was still sampled once.
    let mut reader = Scripted::new(script(vec![err_entry(A, ScriptError::Cancelled)]));
    let mut clock = FixedClock::at(9);

    let outcome = read_sampled(&mut reader, &mut clock, A);

    assert_eq!(outcome, Err(SampleError::Reader(ScriptError::Cancelled)));
    assert_eq!(clock.calls, 1, "the failure attempt sampled the clock once");
    assert_eq!(reader.saw(), [(A.to_string(), 9)]);
}

#[test]
fn queue_exhaustion_is_the_explicit_harness_error_not_a_report() {
    let mut reader = Scripted::new(script(vec![]));
    let mut clock = FixedClock::at(5);

    let outcome = read_sampled(&mut reader, &mut clock, A);

    assert_eq!(outcome, Err(SampleError::Reader(ScriptError::Exhausted)));
    assert_eq!(clock.calls, 1);
    assert_eq!(reader.saw(), [(A.to_string(), 5)]);
}

#[test]
fn a_mismatched_target_is_refused_never_relabelled_or_retold() {
    // The scripted report answered for B while the caller asked for A: an explicit
    // mismatch with both names side by side, no sample, no retargeted follow-up.
    let report = scripted_report(B, ClusterReach::Reached, Health::Ok);
    let mut reader = Scripted::new(script(vec![ok_entry(A, report.clone())]));
    let mut clock = FixedClock::at(11);

    let outcome = read_sampled(&mut reader, &mut clock, A);

    assert_eq!(
        outcome,
        Err(SampleError::TargetMismatch {
            expected: A.to_string(),
            actual: B.to_string()
        })
    );
    assert_eq!(clock.calls, 1);
    assert_eq!(
        reader.saw(),
        [(A.to_string(), 11)],
        "the caller's target reached the reader verbatim"
    );
    // Never silently retried with the reported target.
    assert_eq!(reader.script.len(), 0);
}

#[test]
fn a_successful_sample_projects_through_the_existing_input_projection_once() {
    // The existing inputs.rs projection on the actual sampled report, unmodified: the
    // source identity and counts stay Core-owned facts, borrowed and verbatim.
    let report = fixture(StatusCase::PlatformForbidden);
    let mut reader = Scripted::new(script(vec![ok_entry(A, report.clone())]));
    let mut clock = FixedClock::at(1_234);

    let sample = read_sampled(&mut reader, &mut clock, A).expect("the sample");
    let reading = inputs::project_reading(&sample.report, sample.checked_at);

    assert!(matches!(reading.reach, inputs::ReachKind::Reached));
    assert_eq!(reading.summary.health, Health::Attention);
    assert_eq!(reading.target, A);
    // The report header's own facts, borrowed verbatim — never recomputed or relabelled.
    assert_eq!(reading.cluster_name, report.target.cluster_name.as_deref());
    assert_eq!(reading.tier, report.target.tier.as_deref());
    assert_eq!(reading.provider, report.target.provider.as_deref());
    assert_eq!(reading.platform, inputs::SectionFact::NotRead);
    assert!(reading.backups.is_none());
    assert!(matches!(
        reading.apps,
        inputs::SectionFact::Read(rollup) if rollup.problems.is_empty()
    ));
    assert!(matches!(
        reading.plans,
        inputs::SectionFact::Read(plans) if plans.plans.is_empty()
    ));
    assert_eq!(
        reading.checked_at, 1_234,
        "the same single injected instant"
    );
}
