// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-806: the class-aware native live-read registry — foreground and notifier
//! interests in ONE shared target×kind table, the files-store lock that closes only
//! the foreground class, the protected lock and quit that close both, and the unlock
//! ordering (invalidate before admission) — proven from outside the desktop crate,
//! over the mounted production leaves, with Core's own owned report fixtures. No
//! live cluster, no store, no wall clock: every read runs a scripted fixture
//! dispatcher, every wait ends on the answer, the trip or the close, and the only
//! time limit anywhere is the generous hang guard (GOTCHA-332, B85's deadlock
//! detector).
//!
//! Mounted whole, publicly, the same way the accepted harnesses mount their leaves:
//! `read_admission` (the registry's admission half), `read_interest`,
//! `read_registry`, `read_runtime`, and `reads` with the shared access it borrows
//! through. The shell-level seam is proven in `desktop/src-tauri`'s own unit tests
//! (`d5_read_lifecycle_*`), where the fixture asks the side-effect-free admission
//! query only — never a join of a real dispatcher (supervisor NOTE-1312, R5).
//!
//! What the tests prove, one line each:
//! - foreground and notifier coalesce into ONE dispatch of ONE run and share one
//!   answer;
//! - a files-store lock cancels the foreground only and leaves the notifier run,
//!   result and admission intact;
//! - the foreground REJOINS the files-unlock run — one dispatch with the existing
//!   notifier (supervisor NOTE-1312, R1);
//! - an old foreground interest refuses a queued answer after unlock, while a NEW
//!   interest can share the notifier's retained result without another read;
//! - a later notifier joins the locked-files run;
//! - a protected lock closes both classes, invalidates once, and admits nothing;
//! - an unlock admits nothing until its invalidation has completed (NOTE1309's
//!   order), a newer close wins over a blocked resume, resumes do not overlap, and
//!   duplicate updates invalidate nothing;
//! - a reentrant invalidate takes the registry lock without deadlock;
//! - the quit is terminal;
//! - the hook's idempotent apply carries protected/files mode changes while locked,
//!   and the born-locked shapes start with the right classes shut.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report as fixture_report;
use apprafter_core::fixtures::report::{fixed_now, StatusCase, FIXED_EPOCH_MS};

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
use read_registry::{JoinError, Registry};
use read_runtime::{Answer, Outcome, HANG_GUARD};
use reads::{Dispatcher, ReadAnswer, ReadKind};

/// The registry's wait guard, named once for the fixture timeouts: how long any
/// fixture may wait before it decides the run is deadlocked and says so. Generous,
/// and the only clock in this file.
const GUARD: Duration = HANG_GUARD;

/// How long a fixture polls a condition before it decides the run is deadlocked and
/// says so. Generous, and still no clock decides a pass.
const POLL_STRIKES: u32 = 4_000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Poll a condition on a short sleep, with the generous deadlock guard: the condition
/// decides, the guard only names a stuck run.
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let mut strikes = 0;
    while !ready() {
        std::thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(strikes < POLL_STRIKES, "{what} — deadlock?");
    }
}

/// The fixture answer: Core's own owned status report, always equal for the same
/// kind — what every consumer of one read must receive.
fn answer_of(kind: ReadKind) -> ReadAnswer {
    match kind {
        ReadKind::Status => {
            let mut report =
                fixture_report::status(StatusCase::Healthy, fixed_now()).expect("a fixture report");
            report.target.name = "prod".into(); // The target this harness requests.
            ReadAnswer::Status {
                report: Box::new(report),
                checked_at: FIXED_EPOCH_MS,
            }
        }
        _ => unreachable!("the fixture joins status reads only"),
    }
}

/// What one scripted read recorded, for the tests' event waits.
#[derive(Default)]
struct Script {
    calls: Mutex<usize>,
    wake: Condvar,
}

impl Script {
    fn record(&self) {
        let mut calls = lock(&self.calls);
        *calls += 1;
        self.wake.notify_all();
    }

    /// Wait until `n` calls are recorded. The count decides; the guard only catches
    /// a deadlocked worker.
    fn await_calls(&self, n: usize) {
        let mut calls = lock(&self.calls);
        let mut strikes = 0;
        while *calls < n {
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
        *lock(&self.calls)
    }
}

/// A test's release gate: the scripted read blocks on it until the test opens it, or
/// the run's cancellation lands first — whichever happens is what the test waits
/// for. A trip wakes the gate (its callback notifies from the tripping thread), so a
/// cancellation lands as an event, never after the guard's clock.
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

/// The scripted dispatcher: records each call, honors the test's read gate, and can
/// block and re-enter inside `invalidate` — the resume-ordering and reentrancy
/// shapes (a fixture dispatcher's default retires nothing).
struct Scripted {
    script: Arc<Script>,
    gate: Option<Arc<Gate>>,
    /// Set once the read saw its own cancellation, for the test's event wait.
    saw_cancel: Arc<AtomicBool>,
    /// How many times the dispatcher's generations retired.
    invalidations: Arc<AtomicUsize>,
    /// `Some`, and while `armed` is set: `invalidate` signals `entered`, then blocks
    /// on the gate — the blocked-RESUME shape (NOTE1309's order, as an event). The
    /// test arms it AFTER the close it means to let through, so the close's own
    /// retirement (outside every guard, quick) never blocks.
    invalidate_gate: Option<(Arc<Gate>, Arc<AtomicBool>)>,
    armed: Arc<AtomicBool>,
    /// The registry, for a reentrant `invalidate` (the lock order's proof).
    reenter: Option<Arc<OnceLock<Arc<Registry>>>>,
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        _target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.script.record();
        // The trip itself is the event the tests wait for: set before whoever
        // tripped the token can return.
        let tripped = Arc::clone(&self.saw_cancel);
        let _trip = cancel.on_cancel(move || tripped.store(true, SeqCst));
        if let Some(gate) = &self.gate {
            gate.wait_open(cancel);
        }
        if cancel.is_cancelled() {
            return Err(Arc::new(CoreError::Cancelled));
        }
        Ok(answer_of(kind))
    }

    fn invalidate(&self) {
        self.invalidations.fetch_add(1, SeqCst);
        if let Some(registry) = &self.reenter {
            // The reentrancy shape: the retirement itself asks the registry — the
            // registry's guard must be free here (the retirement runs outside every
            // guard), or the hang guard names the deadlock. The query is the
            // callback's honest shape: read-only, no close of its own.
            let registry = registry.get().expect("the registry was set");
            let _ = registry.admission_open_for(InterestClass::Notifier);
        }
        if self.armed.load(SeqCst) {
            if let Some((gate, entered)) = &self.invalidate_gate {
                entered.store(true, SeqCst);
                // Never cancelled: the test opens the gate as the event.
                gate.wait_open(&CancellationToken::new());
            }
        }
    }
}

/// A dispatcher over `script` with every extra behavior off: its calls answer at
/// once, its retirements count.
fn immediate(script: Arc<Script>) -> Arc<Scripted> {
    scripted(script, None, None, None)
}

/// Whether the dispatcher's next invalidation may block (the resume's shape).
fn armed(dispatcher: &Scripted) -> Arc<AtomicBool> {
    Arc::clone(&dispatcher.armed)
}

/// The dispatcher, whole: a read gate, a blocking-and-signaling invalidation gate, a
/// reentrancy slot — whatever the test's shape needs.
fn scripted(
    script: Arc<Script>,
    gate: Option<Arc<Gate>>,
    invalidate_gate: Option<(Arc<Gate>, Arc<AtomicBool>)>,
    reenter: Option<Arc<OnceLock<Arc<Registry>>>>,
) -> Arc<Scripted> {
    Arc::new(Scripted {
        script,
        gate,
        saw_cancel: Arc::new(AtomicBool::new(false)),
        invalidations: Arc::new(AtomicUsize::new(0)),
        invalidate_gate,
        armed: Arc::new(AtomicBool::new(false)),
        reenter,
    })
}

fn invalidations(dispatcher: &Scripted) -> usize {
    dispatcher.invalidations.load(SeqCst)
}

/// The one honest wording for "the consumer got no answer": a closed world's
/// consumer may see its own cancellation or the run's close, never a report.
fn assert_no_report(answer: Answer, where_: &str) {
    match answer {
        Answer::Made(Outcome::Made(Ok(report))) => {
            panic!("{where_}: an answer made after the close reached a consumer: {report:?}")
        }
        Answer::Made(Outcome::Made(Err(e))) => {
            panic!("{where_}: the closed run's error reached a consumer: {e}")
        }
        Answer::Made(Outcome::Failed(text)) => {
            panic!("{where_}: the closed run's failure reached a consumer: {text}")
        }
        Answer::Made(Outcome::Gone) => {
            panic!("{where_}: a gone marker reached the consumer as an answer")
        }
        Answer::Cancelled | Answer::Discarded => {}
    }
}

fn expect_refused(join: Result<Interest, JoinError>, what: &str) {
    assert!(join.is_err(), "{what}: a closed class admitted a join");
}

#[test]
fn d5_read_lifecycle_foreground_and_notifier_share_one_run_one_dispatch_one_answer() {
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let dispatcher = scripted(Arc::clone(&script), Some(Arc::clone(&gate)), None, None);
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier joins the same key");
    script.await_calls(1);
    assert_eq!(script.count(), 1, "ONE dispatch serves both classes");
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = a.wait() else {
        panic!("the foreground receives the shared answer");
    };
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the notifier receives the shared answer");
    };
    assert_eq!(script.count(), 1, "still one dispatch — one run, one pool");
    drop(a);
    drop(b);
}

#[test]
fn d5_read_lifecycle_a_files_lock_cancels_the_foreground_and_keeps_the_notifier_accepted() {
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let dispatcher = scripted(Arc::clone(&script), Some(Arc::clone(&gate)), None, None);
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier joins");
    script.await_calls(1);
    registry.close_foreground();
    // The foreground's queued place is gone; its wait never shows a report.
    assert_no_report(a.wait(), "the locked-out foreground");
    // The class admission: foreground shut, notifier open — asked, not joined.
    assert!(!registry.admission_open_for(InterestClass::Foreground));
    expect_refused(
        registry.join("prod", ReadKind::Status),
        "the locked foreground class",
    );
    assert!(registry.admission_open_for(InterestClass::Notifier));
    let c = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier class stays admitted across a files lock");
    // The read was never cancelled: the gate opens by the test's hand.
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the notifier keeps its run, answer and admission");
    };
    let Answer::Made(Outcome::Made(Ok(_))) = c.wait() else {
        panic!("the later notifier shares the same run");
    };
    assert_eq!(script.count(), 1, "the lock started no second dispatch");
    drop(b);
    drop(c);
}

#[test]
fn d5_read_lifecycle_the_foreground_rejoins_the_files_unlock_run_for_one_dispatch() {
    // NOTE-1312, R1's proof: the run's generation is SHARED, so after a files
    // lock/unlock the foreground rejoins the EXISTING notifier run — one dispatch —
    // while the made-answer/stamp fence stays with the interest (test below).
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let dispatcher = scripted(Arc::clone(&script), Some(Arc::clone(&gate)), None, None);
    let registry = Registry::new(dispatcher);
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier joins");
    script.await_calls(1);
    registry.close_foreground();
    registry.resume_foreground();
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the unlocked foreground joins");
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the notifier keeps its answer");
    };
    let Answer::Made(Outcome::Made(Ok(_))) = a.wait() else {
        panic!("the rejoined foreground shares the notifier's answer");
    };
    assert_eq!(
        script.count(),
        1,
        "the rejoin coalesced onto the existing run: ONE dispatch"
    );
    drop(a);
    drop(b);
}

#[test]
fn d5_read_lifecycle_a_foreground_answer_made_before_the_lock_never_lands_after_the_unlock() {
    let script = Arc::new(Script::default());
    let registry = Registry::new(immediate(Arc::clone(&script)));
    // A foreground-only run loses its last interest on a files lock.
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    script.await_calls(1);
    registry.close_foreground();
    registry.resume_foreground();
    // The old interest remains invalid after unlock, whether delivery raced or not.
    assert_no_report(a.wait(), "the pre-lock foreground answer");
    // No notifier retained the old run: a new join creates a new run.
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("the unlocked foreground joins");
    script.await_calls(2);
    assert_eq!(script.count(), 2, "the empty run was removed at the lock");
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the fresh read answers its own generation");
    };
    assert_ne!(
        a.class,
        InterestClass::Notifier,
        "the fence is the foreground's"
    );
    drop(a);
    drop(b);
}

#[test]
fn d5_read_lifecycle_a_protected_lock_closes_both_invalidates_once_and_admits_nothing() {
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let dispatcher = scripted(Arc::clone(&script), Some(Arc::clone(&gate)), None, None);
    let saw_cancel = Arc::clone(&dispatcher.saw_cancel);
    let registry = Registry::new(dispatcher.clone());
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier joins");
    script.await_calls(1);
    registry.pause_and_cancel();
    assert_no_report(a.wait(), "the locked foreground");
    assert_no_report(b.wait(), "the locked notifier");
    // The underlying read's own token tripped — promptly, before the closer
    // returned (B84's completion half): the gate's own wake is the trip's event.
    await_condition("the read sees its cancellation", || saw_cancel.load(SeqCst));
    assert!(!registry.admission_open_for(InterestClass::Foreground));
    assert!(!registry.admission_open_for(InterestClass::Notifier));
    expect_refused(
        registry.join("prod", ReadKind::Status),
        "the protected lock refuses the foreground",
    );
    expect_refused(
        registry.join_class(InterestClass::Notifier, "prod", ReadKind::Status),
        "the protected lock refuses the notifier",
    );
    assert_eq!(invalidations(&dispatcher), 1, "one close retires once");
    // The unlock retires again (B83's transition), then reopens both classes.
    registry.resume();
    assert_eq!(invalidations(&dispatcher), 2, "the unlock retires too");
    assert!(registry.admission_open_for(InterestClass::Foreground));
    assert!(registry.admission_open_for(InterestClass::Notifier));
    let c = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the reopened notifier joins");
    script.await_calls(2);
    drop(c);
}

#[test]
fn d5_read_lifecycle_an_unlock_admits_nothing_until_its_invalidation_has_completed() {
    // NOTE1309's order, as an event: the unlock's invalidation runs BEFORE the
    // admission opens, so no join lands in a retired generation.
    let script = Arc::new(Script::default());
    let entered = Arc::new(AtomicBool::new(false));
    let dispatcher = scripted(
        Arc::clone(&script),
        None,
        Some((Gate::closed(), Arc::clone(&entered))),
        None,
    );
    let registry = Registry::new(dispatcher.clone());
    // The close's own retirement: quick, outside every guard (unarmed).
    registry.pause_and_cancel();
    // Arm the blocking shape for the UNLOCK's invalidation, which must run to
    // completion BEFORE any join is admitted (NOTE1309's order).
    armed(&dispatcher).store(true, SeqCst);
    let done = Arc::new(AtomicBool::new(false));
    {
        let registry = Arc::clone(&registry);
        let done = Arc::clone(&done);
        thread::spawn(move || {
            registry.resume();
            done.store(true, SeqCst);
        });
    }
    let (gate, _) = dispatcher.invalidate_gate.as_ref().expect("the gate");
    await_condition("the invalidation started and blocked", || {
        entered.load(SeqCst)
    });
    // Blocked inside the retirement: no admission may open, no join may land.
    expect_refused(
        registry.join("prod", ReadKind::Status),
        "the unlock has not opened admission yet",
    );
    expect_refused(
        registry.join_class(InterestClass::Notifier, "prod", ReadKind::Status),
        "the unlock has not opened admission yet",
    );
    gate.open();
    await_condition("the resume completes", || done.load(SeqCst));
    assert!(registry.admission_open_for(InterestClass::Foreground));
    assert!(registry.admission_open_for(InterestClass::Notifier));
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the opened world joins");
    script.await_calls(1);
    drop(a);
}

#[test]
fn d5_read_lifecycle_a_newer_lock_wins_over_a_blocked_resume_and_resumes_do_not_overlap() {
    let script = Arc::new(Script::default());
    let entered = Arc::new(AtomicBool::new(false));
    let dispatcher = scripted(
        Arc::clone(&script),
        None,
        Some((Gate::closed(), Arc::clone(&entered))),
        None,
    );
    let registry = Registry::new(dispatcher.clone());
    // The close retires unarmed and quick.
    registry.pause_and_cancel();
    // Arm the blocking shape for the blocked-resume shape only.
    armed(&dispatcher).store(true, SeqCst);
    let done = Arc::new(AtomicBool::new(false));
    {
        let registry = Arc::clone(&registry);
        let done = Arc::clone(&done);
        thread::spawn(move || {
            registry.resume();
            done.store(true, SeqCst);
        });
    }
    let (gate, _) = dispatcher.invalidate_gate.as_ref().expect("the gate");
    await_condition("the invalidation started and blocked", || {
        entered.load(SeqCst)
    });
    // A second resume overlapping the blocked one returns at once — no second
    // invalidation piles up (NOTE-1312, R4).
    registry.resume();
    assert_eq!(
        invalidations(&dispatcher),
        2,
        "the blocked resume owns this transition: no overlapping retirement (pause + resume)"
    );
    // A newer lock lands while the resume is still blocked: it wins — the blocked
    // resume's stamp has been overtaken and it must not reopen. (Its own retirement
    // is disarmed: nothing is open to retire, and the close must return.)
    armed(&dispatcher).store(false, SeqCst);
    registry.pause_and_cancel();
    gate.open();
    await_condition("the blocked resume finishes", || done.load(SeqCst));
    assert!(
        !registry.admission_open_for(InterestClass::Foreground),
        "the newer close wins: no reopen"
    );
    assert!(!registry.admission_open_for(InterestClass::Notifier));
    // A fresh unlock afterwards still opens the world.
    registry.resume();
    assert!(registry.admission_open_for(InterestClass::Foreground));
    drop(registry);
}

#[test]
fn d5_read_lifecycle_a_reentrant_invalidate_takes_the_registry_lock_without_deadlock() {
    let script = Arc::new(Script::default());
    let reenter: Arc<OnceLock<Arc<Registry>>> = Arc::new(OnceLock::new());
    let dispatcher = scripted(Arc::clone(&script), None, None, Some(Arc::clone(&reenter)));
    let registry = Registry::new(dispatcher.clone());
    if reenter.set(Arc::clone(&registry)).is_err() {
        panic!("the registry sets once");
    }
    // The retirement re-enters the registry (a close_foreground and a query) from
    // inside `invalidate`: both closes and the resume must complete — the hang
    // guard names a deadlock, nothing else times anything.
    registry.pause_and_cancel();
    registry.resume();
    assert_eq!(invalidations(&dispatcher), 2);
    assert!(registry.admission_open_for(InterestClass::Foreground));
    drop(registry);
}

#[test]
fn d5_read_lifecycle_quit_is_terminal_and_a_late_unlock_cannot_reopen() {
    let script = Arc::new(Script::default());
    let dispatcher = immediate(Arc::clone(&script));
    let registry = Registry::new(dispatcher.clone());
    registry.quit();
    expect_refused(
        registry.join("prod", ReadKind::Status),
        "the quit refused the foreground",
    );
    expect_refused(
        registry.join_class(InterestClass::Notifier, "prod", ReadKind::Status),
        "the quit refused the notifier",
    );
    registry.resume();
    registry.resume_foreground();
    registry.apply_lock_state(false, false);
    expect_refused(
        registry.join("prod", ReadKind::Status),
        "a late unlock cannot reopen the foreground",
    );
    expect_refused(
        registry.join_class(InterestClass::Notifier, "prod", ReadKind::Status),
        "a late unlock cannot reopen the notifier",
    );
    assert_eq!(
        invalidations(&dispatcher),
        1,
        "the quit retired the open world once"
    );
}

#[test]
fn d5_read_lifecycle_the_lock_state_apply_is_idempotent_and_hears_mode_changes() {
    let script = Arc::new(Script::default());
    let dispatcher = immediate(Arc::clone(&script));
    let registry = Registry::new(dispatcher.clone());

    // A files lock, twice (a transition and a duplicate update): no retirement.
    registry.apply_lock_state(true, false);
    registry.apply_lock_state(true, false);
    assert!(!registry.admission_open_for(InterestClass::Foreground));
    assert!(registry.admission_open_for(InterestClass::Notifier));
    assert_eq!(invalidations(&dispatcher), 0);

    // The store turns protected while locked: both shut, one retirement.
    registry.apply_lock_state(true, true);
    assert!(!registry.admission_open_for(InterestClass::Notifier));
    assert_eq!(invalidations(&dispatcher), 1);
    // The same state again: an idempotent re-close retires nothing twice.
    registry.apply_lock_state(true, true);
    assert_eq!(invalidations(&dispatcher), 1);

    // The store turns back to files while STILL locked: the foreground stays shut,
    // the notifier class reopens — and a later join starts no dispatch (nothing
    // reads for a locked app until a consumer joins).
    registry.apply_lock_state(true, false);
    assert!(registry.admission_open_for(InterestClass::Notifier));
    assert!(!registry.admission_open_for(InterestClass::Foreground));

    // The unlock: the notifier class is open, so the files unlock just reopens the
    // foreground — no retirement. A duplicate unlocked update retires nothing.
    registry.apply_lock_state(false, false);
    assert_eq!(invalidations(&dispatcher), 1);
    registry.resume();
    assert_eq!(
        invalidations(&dispatcher),
        1,
        "an already-open resume is a no-op"
    );
    registry.apply_lock_state(false, false);
    assert_eq!(invalidations(&dispatcher), 1);
    assert!(registry.admission_open_for(InterestClass::Foreground));

    // The unlock after a protected cycle: the notifier class is shut, so the whole
    // registry resumes — invalidate first, then both classes.
    registry.apply_lock_state(true, true);
    assert_eq!(invalidations(&dispatcher), 2);
    registry.apply_lock_state(false, true);
    assert_eq!(invalidations(&dispatcher), 3);
    assert!(registry.admission_open_for(InterestClass::Foreground));
    assert!(registry.admission_open_for(InterestClass::Notifier));
}

#[test]
fn d5_read_lifecycle_the_born_locked_shapes_start_with_the_right_classes_shut() {
    let script = Arc::new(Script::default());
    // Born locked on a files store: the startup's own close_foreground — the
    // foreground class shut, the notifier's admitted (O-d1).
    let files = Registry::new(immediate(Arc::clone(&script)));
    files.close_foreground();
    assert!(!files.admission_open_for(InterestClass::Foreground));
    assert!(files.admission_open_for(InterestClass::Notifier));
    expect_refused(
        files.join("prod", ReadKind::Status),
        "born-locked files refuses the foreground",
    );
    let b = files
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("born-locked files admits the notifier");
    script.await_calls(1);
    drop(b);

    // Born locked on a protected store: the startup's own close — BOTH classes shut.
    let protected = Registry::new(immediate(Arc::clone(&script)));
    protected.pause_and_cancel();
    assert!(!protected.admission_open_for(InterestClass::Foreground));
    assert!(!protected.admission_open_for(InterestClass::Notifier));
    expect_refused(
        protected.join_class(InterestClass::Notifier, "prod", ReadKind::Status),
        "born-locked protected refuses the notifier",
    );
}

#[test]
fn d5_read_lifecycle_a_queued_old_interest_refuses_but_new_interests_share_the_retained_result() {
    let script = Arc::new(Script::default());
    let read_gate = Gate::closed();
    let dispatcher = scripted(
        Arc::clone(&script),
        Some(Arc::clone(&read_gate)),
        None,
        None,
    );
    let registry = Registry::new(dispatcher.clone());
    let foreground = registry.join("prod", ReadKind::Status).unwrap();
    let notifier = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .unwrap();
    script.await_calls(1);
    let wait_gate = foreground.wait_gate_handle();
    let entered = foreground.wait_entered_latch();
    Interest::arm_wait_gate(&wait_gate);
    let (send, receive) = channel();
    let waiting = thread::spawn(move || send.send(foreground.wait()).unwrap());
    await_condition("the old foreground parked before receiving", || {
        entered.load(SeqCst)
    });
    read_gate.open();
    assert!(matches!(
        notifier.wait(),
        Answer::Made(Outcome::Made(Ok(_)))
    ));
    // Both joined before publication. The worker sends in registration order, so
    // this notifier receipt proves the foreground answer is already queued.
    registry.close_foreground();
    registry.resume_foreground();
    Interest::release_wait_gate(&wait_gate);
    assert_no_report(
        receive.recv_timeout(GUARD).unwrap(),
        "the actually queued old interest",
    );
    waiting.join().unwrap();

    for _ in 0..3 {
        let new_foreground = registry.join("prod", ReadKind::Status).unwrap();
        assert!(matches!(
            new_foreground.wait(),
            Answer::Made(Outcome::Made(Ok(_)))
        ));
        drop(new_foreground);
        registry.close_foreground();
        registry.resume_foreground();
    }
    assert_eq!(
        script.count(),
        1,
        "files locks do not age the notifier's retained result"
    );
    assert_eq!(invalidations(&dispatcher), 0);
    drop(notifier);
}

#[test]
fn d5_read_lifecycle_close_then_unlock_cannot_overtake_an_older_invalidation() {
    for quit in [false, true] {
        let entered = Arc::new(AtomicBool::new(false));
        let gate = Gate::closed();
        let dispatcher = scripted(
            Arc::new(Script::default()),
            None,
            Some((Arc::clone(&gate), Arc::clone(&entered))),
            None,
        );
        let registry = Registry::new(dispatcher.clone());
        registry.pause_and_cancel();
        armed(&dispatcher).store(true, SeqCst);
        let reopening = Arc::clone(&registry);
        let (send, receive) = channel();
        let worker = thread::spawn(move || {
            reopening.resume();
            send.send(()).unwrap();
        });
        await_condition("the first resume is inside invalidation", || {
            entered.load(SeqCst)
        });
        armed(&dispatcher).store(false, SeqCst);
        if quit {
            registry.quit();
        } else {
            registry.pause_and_cancel();
        }
        registry.resume();
        registry.resume();
        assert!(!registry.admission_open_for(InterestClass::Foreground));
        assert!(!registry.admission_open_for(InterestClass::Notifier));
        assert_eq!(
            invalidations(&dispatcher),
            2,
            "no second retirement can overtake the first"
        );
        gate.open();
        receive.recv_timeout(GUARD).unwrap();
        worker.join().unwrap();
        assert_eq!(
            registry.admission_open_for(InterestClass::Foreground),
            !quit
        );
        assert_eq!(registry.admission_open_for(InterestClass::Notifier), !quit);
    }
}
