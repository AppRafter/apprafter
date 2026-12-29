// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-809: the accepted status snapshots the registry retains for the native
//! notifier cycle, proven from outside the desktop crate over the mounted
//! production leaves and Core's own owned report fixtures. No live cluster, no
//! store, no wall clock: every read runs a scripted fixture dispatcher, every
//! wait ends on the answer, the latch, the gate or the close, and the only time
//! limit anywhere is the generous hang guard (GOTCHA-332, B85's deadlock
//! detector).
//!
//! Mounted whole, publicly, the same way the accepted harnesses mount their
//! leaves (GOTCHA-524): the registry chain beside the dispatch adapter.
//!
//! What the tests prove, one line each:
//! - an accepted foreground sample survives its interest's drop, and the snapshot
//!   query starts no read;
//! - fresh foreground facts reach the snapshot and a coalesced notifier consumer
//!   without a further read, both classes publishing the same entry idempotently;
//! - a files-store lock keeps a sample eligible while an old queued answer made
//!   behind it never publishes;
//! - a protected lock retires freshness for good — across the unlock, with no
//!   age involved — until a new acceptance replaces the eligible epoch;
//! - a notifier publishes while the files lock holds and the foreground's refused
//!   copy never does;
//! - only a made status answer publishes: cancelled, discarded, failed and
//!   non-status answers never do, quit refuses every acceptance after, and a
//!   refused registry never holds a sample at all (the cache gate is not the
//!   WI-808 permission's replacement);
//! - a report naming another target never enters the cache — the interest's key
//!   routes the feed, never the report's own header.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report as fixture_report;
use apprafter_core::fixtures::report::{fixed_now, StatusCase, FIXED_EPOCH_MS};
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use apprafter_core::UiError;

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

use read_interest::{Interest, InterestClass};
use read_registry::{JoinError, Registry, StatusSnapshot};
use read_runtime::{Answer, Outcome, HANG_GUARD};
use reads::{Dispatcher, ReadAnswer, ReadKind};

/// The registry's wait guard, named once for the fixture timeouts: how long any
/// fixture may wait before it decides the run is deadlocked and says so. Generous,
/// and the only clock in this file.
const GUARD: Duration = HANG_GUARD;

/// The fixtures' own fixed epoch (d5-a2's B76), a literal — no clock, no
/// environment — and two later instants a resample could never impersonate.
const T0: u64 = FIXED_EPOCH_MS;
const T1: u64 = FIXED_EPOCH_MS + 1_000;
const T2: u64 = FIXED_EPOCH_MS + 2_000;

/// The fixtures' literal header name (B64's synthetic header): the target these
/// fixture reports answer for, so an honest feed matches the interest's own key.
const NAME: &str = "fixture-prod";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one scripted read recorded, for the tests' event waits.
#[derive(Default)]
struct Script {
    calls: Mutex<Vec<ReadKind>>,
    wake: Condvar,
}

impl Script {
    fn record(&self, kind: ReadKind) {
        let mut calls = lock(&self.calls);
        calls.push(kind);
        self.wake.notify_all();
    }

    /// Wait until `n` calls are recorded. The count decides; the guard only catches
    /// a deadlocked worker.
    fn await_calls(&self, n: usize) {
        let mut calls = lock(&self.calls);
        let mut strikes = 0;
        while calls.len() < n {
            let (guard, timeout) = self
                .wake
                .wait_timeout(calls, GUARD)
                .unwrap_or_else(PoisonError::into_inner);
            calls = guard;
            if timeout.timed_out() {
                strikes += 1;
                assert!(
                    strikes < 2,
                    "the read's worker never recorded its call — deadlock?"
                );
            } else {
                strikes = 0;
            }
        }
    }

    fn count(&self) -> usize {
        lock(&self.calls).len()
    }
}

/// A test's release gate: the scripted read blocks on it until the test opens it,
/// or the run's cancellation lands first — whichever happens is what the test
/// waits for. A trip wakes the gate, so a cancellation lands as an event, never
/// after the guard's clock.
struct Gate {
    open: Mutex<bool>,
    wake: Arc<Condvar>,
}

impl Gate {
    fn closed() -> Arc<Self> {
        Arc::new(Gate {
            open: Mutex::new(false),
            wake: Arc::new(Condvar::new()),
        })
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.wake.notify_all();
    }

    /// Block until the gate opens or the token trips; `true` once the gate opened.
    fn wait_open(&self, cancel: &CancellationToken) -> bool {
        let mut open = lock(&self.open);
        let _trip_wake = cancel.on_cancel({
            let wake = Arc::clone(&self.wake);
            move || wake.notify_all()
        });
        let mut strikes = 0;
        while !*open && !cancel.is_cancelled() {
            let (guard, timeout) = self
                .wake
                .wait_timeout(open, GUARD)
                .unwrap_or_else(PoisonError::into_inner);
            open = guard;
            if timeout.timed_out() {
                strikes += 1;
                assert!(
                    strikes < 2,
                    "the read's gate never opened and its token never tripped — deadlock?"
                );
            } else {
                strikes = 0;
            }
        }
        *open
    }
}

/// One scripted read: its answer, its optional gate, and whether it finishes
/// despite its cancellation (the late-answer case).
struct Plan {
    gate: Option<Arc<Gate>>,
    ignore_cancel: bool,
    answer: ReadAnswer,
}

/// A read that answers at once and honors its cancellation.
fn now(answer: ReadAnswer) -> Plan {
    Plan {
        gate: None,
        ignore_cancel: false,
        answer,
    }
}

/// A read that waits for the test's gate.
fn gated(gate: &Arc<Gate>, answer: ReadAnswer) -> Plan {
    Plan {
        gate: Some(Arc::clone(gate)),
        ignore_cancel: false,
        answer,
    }
}

/// A Core status fixture answer at one explicit sample instant — the exact shape
/// the registry's cache is fed from.
fn status_answer(case: StatusCase, checked_at: u64) -> ReadAnswer {
    ReadAnswer::Status {
        report: Box::new(fixture_report::status(case, fixed_now()).expect("a fixture report")),
        checked_at,
    }
}

/// The same fixture, for whole-report equality assertions.
fn status_report(case: StatusCase) -> Box<StatusReport> {
    Box::new(fixture_report::status(case, fixed_now()).expect("a fixture report"))
}

/// The scripted dispatcher: records each call, pops the next plan, honors its
/// gate, and never fabricates an answer past its plans (a panic is the worker's
/// `Failed` outcome, which no acceptance may publish).
struct Scripted {
    script: Arc<Script>,
    plans: Mutex<VecDeque<Plan>>,
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        _target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.script.record(kind);
        let plan = lock(&self.plans).pop_front();
        let Some(plan) = plan else {
            panic!("the scripted dispatcher ran past its plans");
        };
        if let Some(gate) = &plan.gate {
            gate.wait_open(cancel);
        }
        if cancel.is_cancelled() && !plan.ignore_cancel {
            return Err(Arc::new(CoreError::Cancelled));
        }
        Ok(plan.answer)
    }
}

/// A registry over `plans`, with the call recorder returned beside it.
fn pulsed(plans: Vec<Plan>) -> (Arc<Script>, Arc<Registry>) {
    let script = Arc::new(Script::default());
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        plans: Mutex::new(plans.into()),
    });
    (script, Registry::new(dispatcher))
}

/// One status read's made answer, destructured for the assertions.
fn made(answer: Answer) -> ReadAnswer {
    let Answer::Made(Outcome::Made(Ok(answer))) = answer else {
        panic!("the accepted read answers with its own outcome");
    };
    answer
}

/// The target's retained snapshot, destructured for the assertions.
fn snapshot(registry: &Registry, target: &str) -> StatusSnapshot {
    registry
        .status_snapshot(target)
        .expect("the accepted read retained a snapshot")
}

/// The startup's refusal, a literal the guarded constructor takes whole — the
/// shape the fence's verdict arrives in, pinned exactly in `native_live_fence`.
fn refused_permission() -> UiError {
    UiError {
        code: Some("live-read-refused".into()),
        message: "the startup fence refused this store".into(),
        help: None,
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}

#[test]
fn an_accepted_foregrounds_sample_survives_its_interests_drop_and_queries_start_no_read() {
    let gate = Gate::closed();
    let (script, registry) = pulsed(vec![gated(&gate, status_answer(StatusCase::Healthy, T0))]);
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    gate.open();
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { report, checked_at }))) = a.wait()
    else {
        panic!("the foreground receives its accepted answer");
    };
    assert_eq!(checked_at, T0, "the read's own sample instant");
    assert_eq!(
        report,
        status_report(StatusCase::Healthy),
        "the read's report"
    );
    drop(a);
    // The interest is gone; the accepted sample stays — and the query starts no
    // read of its own, however often the runtime asks.
    let kept = snapshot(&registry, NAME);
    assert_eq!(kept.report, status_report(StatusCase::Healthy));
    assert_eq!(kept.checked_at, T0, "the exact sample, never restamped");
    assert!(kept.fresh, "the current epoch accepted it");
    let again = snapshot(&registry, NAME);
    assert_eq!(again, kept, "one stable snapshot");
    assert_eq!(script.count(), 1, "neither query dispatched anything");
}

#[test]
fn fresh_foreground_facts_reach_a_coalesced_notifier_and_the_query_without_a_further_read() {
    let (script, registry) = pulsed(vec![
        now(status_answer(StatusCase::Healthy, T0)),
        now(status_answer(StatusCase::Unreachable, T1)),
    ]);
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("the foreground joins");
    let made_a = made(a.wait());
    // The notifier joins the retained run: no second dispatch, one coalesced
    // answer — and its own acceptance publishes the very same entry again,
    // idempotently. No diff, no event, no write here.
    let b = registry
        .join_class(InterestClass::Notifier, NAME, ReadKind::Status)
        .expect("the notifier joins the same key");
    assert_eq!(script.count(), 1, "the coalesced join started no read");
    assert_eq!(made(b.wait()), made_a, "one answer, shared whole");
    let kept = snapshot(&registry, NAME);
    assert_eq!(kept.report, status_report(StatusCase::Healthy), "{kept:?}");
    assert_eq!(kept.checked_at, T0);
    assert!(kept.fresh);
    assert_eq!(script.count(), 1, "the notifier's view came from the run");
    drop(a);
    drop(b);
    // A new foreground acceptance carries the fresh facts to the same target's
    // snapshot — the next notifier cycle queries them without any read.
    let c = registry
        .join(NAME, ReadKind::Status)
        .expect("the next generation joins");
    let made_c = made(c.wait());
    assert_eq!(
        made_c,
        status_answer(StatusCase::Unreachable, T1),
        "the new read's own answer"
    );
    drop(c);
    let fresh = snapshot(&registry, NAME);
    assert_eq!(fresh.report, status_report(StatusCase::Unreachable));
    assert_eq!(fresh.checked_at, T1, "the new sample, not the old");
    assert!(fresh.fresh);
    assert_eq!(script.count(), 2, "exactly the two accepted reads");
}

#[test]
fn a_files_lock_keeps_the_sample_eligible_and_a_queued_answer_behind_it_never_publishes() {
    let gate = Gate::closed();
    let (script, registry) = pulsed(vec![
        now(status_answer(StatusCase::Healthy, T0)),
        Plan {
            gate: Some(Arc::clone(&gate)),
            ignore_cancel: true,
            answer: status_answer(StatusCase::Unreachable, T1),
        },
    ]);
    let first = registry
        .join(NAME, ReadKind::Status)
        .expect("admission is open");
    assert_eq!(
        made(first.wait()),
        status_answer(StatusCase::Healthy, T0),
        "the first acceptance publishes"
    );
    drop(first);
    // The old generation's answer is QUEUED: the wait parks at its receive-entry
    // latch before its receive, the read answers into the channel, and the twin —
    // cancelled before the gate opened — proves the copy was delivered without
    // ever being accepted by anyone.
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("the old generation joins");
    let b = registry
        .join(NAME, ReadKind::Status)
        .expect("the twin holds the run");
    script.await_calls(2);
    Interest::arm_wait_gate(&a.wait_gate_handle());
    let latch = a.wait_entered_latch();
    let parked = a.wait_gate_handle();
    let (done_tx, done_rx) = channel();
    thread::spawn(move || {
        let _ = done_tx.send(a.wait());
    });
    let mut strikes = 0;
    while !latch.load(std::sync::atomic::Ordering::SeqCst) {
        thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(strikes < 4_000, "the waiter never parked — deadlock?");
    }
    b.cancel();
    gate.open();
    // The files lock lands on the QUEUED answer: acceptance under the hold must
    // refuse it — nothing publishes, however complete the answer was. Whether
    // the delivery or the close won the run's lock decides only what the wait
    // names its refusal: the delivered copy refused at acceptance (`Discarded`),
    // or the closed world's `Gone` (`Cancelled`). Neither is a report, and
    // neither publishes.
    registry.close_foreground();
    Interest::release_wait_gate(&parked);
    let refused = done_rx
        .recv_timeout(GUARD)
        .expect("the parked wait never woke — deadlock?");
    assert!(
        !matches!(refused, Answer::Made(_)),
        "a queued answer behind the lock never publishes: {refused:?}"
    );
    // The lock kept the earlier sample eligible, exactly as it was.
    let kept = snapshot(&registry, NAME);
    assert_eq!(kept.report, status_report(StatusCase::Healthy));
    assert_eq!(kept.checked_at, T0, "the locked answer never replaced it");
    assert!(kept.fresh, "a files lock never retires eligibility");
    registry.resume_foreground();
    let unlocked = snapshot(&registry, NAME);
    assert_eq!(unlocked, kept, "the unlock changed nothing");
    assert!(unlocked.fresh);
    assert_eq!(script.count(), 2, "the query dispatched nothing");
}

#[test]
fn a_protected_lock_retires_freshness_for_good_until_a_new_acceptance_replaces_it() {
    let (script, registry) = pulsed(vec![
        now(status_answer(StatusCase::Healthy, T0)),
        now(status_answer(StatusCase::Unreachable, T1)),
    ]);
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("admission is open");
    assert_eq!(made(a.wait()), status_answer(StatusCase::Healthy, T0));
    drop(a);
    // The protected close advances the shared run epoch; the unlock cannot
    // revive it. No sleep, no age: the verdict is the epoch's alone, so it
    // holds even seconds after the sample — far inside any fresh window.
    registry.pause_and_cancel();
    registry.resume();
    let retired = snapshot(&registry, NAME);
    assert_eq!(retired.report, status_report(StatusCase::Healthy));
    assert_eq!(
        retired.checked_at, T0,
        "the old fact stays for an honest last-seen"
    );
    assert!(!retired.fresh, "a protected close retires freshness");
    let still = snapshot(&registry, NAME);
    assert!(!still.fresh, "no query revives it either");
    // The next acceptance writes the new, eligible epoch over the old entry.
    let b = registry
        .join(NAME, ReadKind::Status)
        .expect("the unlock admits a fresh generation");
    assert_eq!(made(b.wait()), status_answer(StatusCase::Unreachable, T1));
    drop(b);
    let replaced = snapshot(&registry, NAME);
    assert_eq!(replaced.report, status_report(StatusCase::Unreachable));
    assert_eq!(replaced.checked_at, T1);
    assert!(replaced.fresh, "the new acceptance is eligible again");
    assert_eq!(script.count(), 2, "the queries dispatched nothing");
}

#[test]
fn a_notifier_publishes_while_files_locked_and_the_foregrounds_refused_copy_never_does() {
    let gate = Gate::closed();
    let (script, registry) = pulsed(vec![gated(&gate, status_answer(StatusCase::Healthy, T0))]);
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("the foreground joins");
    let b = registry
        .join_class(InterestClass::Notifier, NAME, ReadKind::Status)
        .expect("the notifier joins the same read");
    script.await_calls(1);
    // The files lock: the foreground's interest is refused, the notifier's world
    // is untouched, and the read answers once for both.
    registry.close_foreground();
    gate.open();
    let foreground = a.wait();
    assert!(
        !matches!(foreground, Answer::Made(_)),
        "the locked foreground never shows an answer: {foreground:?}"
    );
    assert!(
        registry.status_snapshot(NAME).is_none(),
        "the refused copy published nothing"
    );
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { checked_at, .. }))) = b.wait() else {
        panic!("the notifier's admission survived the files lock");
    };
    assert_eq!(checked_at, T0);
    // Still locked: the notifier's acceptance holds a fresh snapshot for the
    // next cycle.
    let kept = snapshot(&registry, NAME);
    assert_eq!(kept.report, status_report(StatusCase::Healthy));
    assert_eq!(kept.checked_at, T0);
    assert!(kept.fresh, "a files lock never retires eligibility");
    registry.resume_foreground();
    assert_eq!(
        snapshot(&registry, NAME),
        kept,
        "the unlock changed nothing"
    );
    assert_eq!(script.count(), 1, "one read throughout, none from queries");
}

#[test]
fn only_an_accepted_status_answer_publishes() {
    let gate = Gate::closed();
    let (script, registry) = pulsed(vec![gated(&gate, status_answer(StatusCase::Healthy, T0))]);
    let a = registry
        .join(NAME, ReadKind::Status)
        .expect("admission is open");
    // Wait until the worker records the join's single dispatch before running
    // synchronous accept_for/quit checks; the closed gate holds the worker so
    // it cannot publish ahead of the snapshot assertions below.
    script.await_calls(1);
    let (key, class, stamp) = (&a.key, a.class, a.stamp);
    let token = a.token().clone();
    // Made answers that are not a made status report never fabricate a sample.
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(ReadAnswer::Top(TopRead::NoNodes)))
        ),
        Answer::Made(_)
    ));
    assert!(
        registry.status_snapshot(NAME).is_none(),
        "a top answer publishes nothing"
    );
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Err(Arc::new(CoreError::Cancelled)))
        ),
        Answer::Made(_)
    ));
    assert!(
        registry.status_snapshot(NAME).is_none(),
        "a failed read publishes nothing"
    );
    assert!(matches!(
        registry.accept_for(key, class, stamp, &token, Outcome::Failed("lost".into())),
        Answer::Made(_)
    ));
    assert!(
        registry.status_snapshot(NAME).is_none(),
        "a run failure publishes nothing"
    );
    // The control: the same acceptance path does publish a real status answer.
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(status_answer(StatusCase::UpgradeAvailable, T1)))
        ),
        Answer::Made(_)
    ));
    let kept = snapshot(&registry, NAME);
    assert_eq!(kept.report, status_report(StatusCase::UpgradeAvailable));
    assert_eq!(kept.checked_at, T1);
    assert!(kept.fresh);
    // A cancelled interest's answer is its cancellation — no publish.
    token.cancel();
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(status_answer(StatusCase::Unreachable, T2)))
        ),
        Answer::Cancelled
    ));
    assert_eq!(snapshot(&registry, NAME), kept);
    // The lock refuses the old stamp, the unlock does not rehabilitate it, and
    // the quit refuses every acceptance after — the retained fact stays exactly
    // as accepted, never fresh again.
    registry.close_foreground();
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(status_answer(StatusCase::Unreachable, T2)))
        ),
        Answer::Discarded
    ));
    registry.resume_foreground();
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(status_answer(StatusCase::Unreachable, T2)))
        ),
        Answer::Discarded
    ));
    assert_eq!(snapshot(&registry, NAME), kept);
    registry.quit();
    assert!(matches!(
        registry.accept_for(
            key,
            class,
            stamp,
            &token,
            Outcome::Made(Ok(status_answer(StatusCase::Unreachable, T2)))
        ),
        Answer::Discarded
    ));
    let after = snapshot(&registry, NAME);
    assert_eq!(after.report, status_report(StatusCase::UpgradeAvailable));
    assert_eq!(after.checked_at, T1, "the quit published nothing");
    assert!(!after.fresh, "a quit retires freshness for good");
    drop(a);
    assert_eq!(script.count(), 1, "the join's one dispatch, nothing else");
}

#[test]
fn a_refused_registry_never_holds_a_sample() {
    let script = Arc::new(Script::default());
    // The scripted fixture, never reached: a refused registry admits no class and
    // never receives a status answer to retain.
    let dispatcher: Arc<dyn Dispatcher> = Arc::new(Scripted {
        script: Arc::clone(&script),
        plans: Mutex::new(VecDeque::new()),
    });
    let refusal = refused_permission();
    let registry = Registry::with_live_read_permission(Err(refusal.clone()), dispatcher);
    for class in [InterestClass::Foreground, InterestClass::Notifier] {
        match registry.join_class(class, "prod", ReadKind::Status) {
            Err(JoinError::Refused(got)) => assert_eq!(got, refusal, "the exact refusal"),
            Err(other) => panic!("class {class:?} refused with {other:?}, not the fence"),
            Ok(_) => panic!("class {class:?} admitted a live read"),
        }
    }
    assert!(
        registry.status_snapshot("prod").is_none(),
        "a refused registry never receives a status"
    );
    // The stable cache gate is not the WI-808 permission's replacement: lock,
    // unlock, protected close, reopen — the fence stands, the cache stays empty.
    registry.close_foreground();
    registry.resume_foreground();
    registry.pause_and_cancel();
    registry.resume();
    match registry.join("prod", ReadKind::Status) {
        Err(JoinError::Refused(got)) => assert_eq!(got, refusal),
        Err(other) => panic!("the unlock answered {other:?}, not the fence"),
        Ok(_) => panic!("a lock cycle rehabilitated a refused store"),
    }
    assert!(registry.status_snapshot("prod").is_none());
    assert_eq!(script.count(), 0, "no read anywhere, no sample anywhere");
}

#[test]
fn a_status_for_another_target_or_kind_is_not_delivered_or_cached() {
    for (target, kind) in [("other", ReadKind::Status), ("fixture-prod", ReadKind::Top)] {
        let (script, registry) = pulsed(vec![now(status_answer(StatusCase::Healthy, T0))]);
        let interest = registry.join(target, kind).expect("admission is open");
        script.await_calls(1);
        assert!(
            matches!(interest.wait(), Answer::Discarded),
            "a mismatched status must not reach its consumer"
        );
        drop(interest);
        assert!(registry.status_snapshot(target).is_none());
        assert!(registry.status_snapshot("fixture-prod").is_none());
        assert_eq!(script.count(), 1, "the queries dispatched nothing");
    }
}
