// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-801: the shared-access algorithm the native reads run on (B83), over the
//! mounted production leaves with owned Drop/file fixtures — a real materialisation
//! probes process metadata and is prohibited, so no kubectl/file runtime proof is
//! claimed here. Proofs: simultaneous borrowers share one open and one file; first
//! lease retains, last removes, a fresh borrow reopens; targets isolate; the ONE
//! failed wave answers every joined waiter the same `Arc` error and a later read
//! opens normally; a first cancel while B survives leaves B the resource, and first
//! then last cancel trips the open promptly with both waiters returning; a waiter
//! queued before the invalidation wakes without the answer and a crossing result is
//! refused; a lost worker (panic, refused spawn) wakes everyone typed with no
//! orphaned slot; the opener's reentry into the invalidation does not deadlock; a
//! precancelled borrow opens nothing; the registry invalidates outside its guard;
//! and the adapter answers with the shared error whole. Event-driven: only hang
//! guards bound anything (GOTCHA-332).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::cluster::NoClusterWhy;
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::FIXED_EPOCH_MS;
use tempfile::TempDir;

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

use access_cell::BorrowError;
use read_registry::Registry;
use read_runtime::{trip_all, HANG_GUARD};
use reads::{CoreReads, Dispatcher, ReadKind};
use shared_access::ResourceCell;

/// Generous fixture guard; the only clock in this file (GOTCHA-332).
const GUARD: Duration = HANG_GUARD;
const POLL_STRIKES: u32 = 4_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The condition decides; the guard only names a stuck run.
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let mut strikes = 0;
    while !ready() {
        std::thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(strikes < POLL_STRIKES, "{what} — deadlock?");
    }
}

/// What the fake materialiser recorded, for event waits.
#[derive(Default)]
struct Script {
    calls: Mutex<Vec<String>>,
    wake: Condvar,
    exits: Mutex<usize>,
    exit_wake: Condvar,
}

impl Script {
    fn record(&self, target: &str) {
        lock(&self.calls).push(target.to_string());
        self.wake.notify_all();
    }

    fn record_exit(&self) {
        *lock(&self.exits) += 1;
        self.exit_wake.notify_all();
    }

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
                assert!(strikes < 2, "the opener never recorded its call");
            } else {
                strikes = 0;
            }
        }
    }

    fn await_exits(&self, n: usize) {
        let mut exits = lock(&self.exits);
        let mut strikes = 0;
        while *exits < n {
            let (guard, timeout) = self
                .exit_wake
                .wait_timeout(exits, GUARD)
                .unwrap_or_else(PoisonError::into_inner);
            exits = guard;
            if timeout.timed_out() {
                strikes += 1;
                assert!(strikes < 2, "the opener never exited");
            } else {
                strikes = 0;
            }
        }
    }

    fn count(&self) -> usize {
        lock(&self.calls).len()
    }
}

/// A per-open release gate: blocks until the test opens it or the open's token
/// trips (a trip wakes the gate, so a cancellation lands as an event).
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

    fn wait_open(&self, cancel: &CancellationToken) -> bool {
        let mut open = lock(&self.open);
        let _w = cancel.on_cancel({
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
                assert!(strikes < 2, "the gate never opened nor tripped");
            } else {
                strikes = 0;
            }
        }
        *open && !cancel.is_cancelled()
    }
}

/// How many opens ran; a file's Drop is its removal, like a materialised
/// kubeconfig's.
#[derive(Default)]
struct Ledger {
    opens: AtomicUsize,
    removed: AtomicUsize,
}

struct File {
    _name: String,
    fixture: tempfile::NamedTempFile,
    ledger: Arc<Ledger>,
}

impl Drop for File {
    fn drop(&mut self) {
        self.ledger.removed.fetch_add(1, SeqCst);
    }
}

type FakeOpen = Box<dyn Fn(&str, &CancellationToken) -> Result<Arc<File>, CoreError> + Send + Sync>;
type FakeCell = ResourceCell<Arc<File>, CoreError, FakeOpen>;
type Hook = Box<dyn Fn() + Send + Sync>;

fn refuse(target: &str) -> CoreError {
    CoreError::NoCluster {
        target: target.to_string(),
        why: NoClusterWhy::NotCached,
    }
}

/// The cell over its fake materialiser: recorded opens, per-target gates, a
/// flippable failure, a panicking opener, an opener that may ignore its own
/// cancellation, and an optional once-only reentry hook.
fn cell_fixture(
    fail: Arc<AtomicBool>,
    panic_opener: Arc<AtomicBool>,
    ignore_cancel: bool,
    gates: Vec<(&str, Arc<Gate>)>,
    reenter: Option<Arc<OnceLock<Hook>>>,
) -> (Arc<FakeCell>, Arc<Script>, Arc<Ledger>) {
    let script = Arc::new(Script::default());
    let ledger = Arc::new(Ledger::default());
    let gates: Vec<(String, Arc<Gate>)> =
        gates.into_iter().map(|(t, g)| (t.to_string(), g)).collect();
    let (s, l) = (Arc::clone(&script), Arc::clone(&ledger));
    let open: FakeOpen = Box::new(move |target, cancel| {
        struct ExitGuard(Arc<Script>);
        impl Drop for ExitGuard {
            fn drop(&mut self) {
                self.0.record_exit();
            }
        }
        let _exit = ExitGuard(Arc::clone(&s));
        s.record(target);
        l.opens.fetch_add(1, SeqCst);
        if let Some((_, gate)) = gates.iter().find(|(name, _)| name == target) {
            if !gate.wait_open(cancel) && !ignore_cancel {
                return Err(CoreError::Cancelled);
            }
        }
        if let Some(hook) = reenter.as_ref().and_then(|slot| slot.get()) {
            hook();
        }
        if panic_opener.load(SeqCst) {
            panic!("the fake materialiser exploded");
        }
        if fail.load(SeqCst) {
            return Err(refuse(target));
        }
        Ok(Arc::new(File {
            _name: target.to_string(),
            fixture: tempfile::NamedTempFile::new().expect("an owned resource file"),
            ledger: Arc::clone(&l),
        }))
    });
    (Arc::new(ResourceCell::new(open)), script, ledger)
}

fn failing() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

fn succeeding() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn calm() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// One borrow on its own thread; a borrow includes the whole wait, so the driving
/// test cannot sit inside it.
fn borrow_on(
    cell: &Arc<FakeCell>,
    target: &str,
    cancel: &CancellationToken,
) -> Receiver<BorrowAnswer> {
    let (sender, receiver) = channel();
    let (cell, cancel, target) = (Arc::clone(cell), cancel.clone(), target.to_string());
    thread::spawn(move || {
        let _ = sender.send(cell.access(&target, &cancel));
    });
    receiver
}

type BorrowAnswer = Result<access_cell::CellLease<Arc<File>, CoreError>, BorrowError<CoreError>>;

fn recv(receiver: Receiver<BorrowAnswer>) -> BorrowAnswer {
    match receiver.recv_timeout(GUARD) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => panic!("the borrower never answered — deadlock?"),
        Err(RecvTimeoutError::Disconnected) => panic!("the borrower's thread went away"),
    }
}

/// Simultaneous borrowers of one target — different read kinds in production —
/// share ONE open and ONE file.
#[test]
fn two_borrowers_share_one_open_and_one_file() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    assert_eq!(script.count(), 1, "one open for two borrowers");
    gate.open();
    let a = recv(a).expect("the first borrower leases");
    let b = recv(b).expect("the second borrower leases");
    assert!(Arc::ptr_eq(a.resource(), b.resource()));
    assert_eq!(ledger.removed.load(SeqCst), 0);
}

/// First lease going retains the file; last removes it; a borrow after the last
/// opens again — no idle strong resource, no reused slot.
#[test]
fn the_last_lease_removes_the_file_and_a_fresh_generation_reopens() {
    let (cell, script, ledger) = cell_fixture(succeeding(), calm(), false, vec![], None);
    let cancel = CancellationToken::new();
    let a = cell.access("prod", &cancel).expect("the first borrow");
    let b = cell.access("prod", &cancel).expect("the second borrow");
    assert!(Arc::ptr_eq(a.resource(), b.resource()));
    drop(a);
    assert_eq!(ledger.removed.load(SeqCst), 0, "the first going retains");
    drop(b);
    assert_eq!(ledger.removed.load(SeqCst), 1, "the last going removes");
    let again = cell.access("prod", &cancel).expect("the fresh borrow");
    assert_eq!(script.count(), 2, "the retired slot is never joined again");
    drop(again);
    assert_eq!(ledger.removed.load(SeqCst), 2);
}

/// Different targets isolate: one target's parked open never serializes another's.
#[test]
fn different_targets_open_and_answer_without_serializing() {
    let gate = Gate::closed();
    let (cell, script, _ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let parked = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    let other = borrow_on(&cell, "other", &cancel);
    let other = recv(other).expect("the unrelated borrow answers while prod parks");
    assert_eq!(script.count(), 2);
    gate.open();
    let prod = recv(parked).expect("the gated borrow finishes");
    assert!(!Arc::ptr_eq(prod.resource(), other.resource()));
}

/// The ONE failed wave answers every joined borrower the same `Arc` error — identity
/// whole — and a LATER independent read opens normally, without rerunning the wave
/// under its borrowers.
#[test]
fn a_failed_wave_shares_one_error_and_a_later_read_opens_normally() {
    let gate = Gate::closed();
    let fail = failing();
    let (cell, script, ledger) = cell_fixture(
        Arc::clone(&fail),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    gate.open();
    let (Err(BorrowError::Failed(ea)), Err(BorrowError::Failed(eb))) = (recv(a), recv(b)) else {
        panic!("both borrowers get the shared failure");
    };
    assert!(Arc::ptr_eq(&ea, &eb), "the same shared error");
    assert!(
        matches!(&*ea, CoreError::NoCluster { target, why: NoClusterWhy::NotCached } if target == "prod")
    );
    assert_eq!(script.count(), 1, "one open answered both");
    assert_eq!(ledger.removed.load(SeqCst), 0);
    drop(ea);
    drop(eb);
    // A later independent read, after the failed slot retired: its own open.
    let Err(BorrowError::Failed(_)) = cell.access("prod", &cancel) else {
        panic!("the later read opens normally, on its own");
    };
    assert_eq!(script.count(), 2);
}

/// A first cancel while B survives leaves B the resource: the open was not
/// poisoned, and the cancelled borrower woke on its own cancellation.
#[test]
fn a_first_cancel_while_b_survives_leaves_b_the_resource() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let a_cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &a_cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &CancellationToken::new());
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    trip_all(vec![a_cancel]);
    match recv(a) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the cancelled waiter answers its own cancellation: {other:?}"),
    }
    gate.open();
    let b = recv(b).expect("the survivor gets the resource");
    assert_eq!(script.count(), 1, "the cancelled waiter did not re-open");
    assert_eq!(ledger.removed.load(SeqCst), 0);
    drop(b);
    assert_eq!(ledger.removed.load(SeqCst), 1);
}

/// First then last waiter cancel: the open trips promptly and BOTH return — no open
/// outlives its last interested borrower, and no copy is ever made.
#[test]
fn first_then_last_cancel_trips_the_open_and_both_return() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let a_cancel = CancellationToken::new();
    let b_cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &a_cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &b_cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    trip_all(vec![a_cancel]);
    match recv(a) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the first cancel returns: {other:?}"),
    }
    trip_all(vec![b_cancel]);
    match recv(b) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the last cancel returns: {other:?}"),
    }
    script.await_exits(1);
    assert_eq!(script.count(), 1);
    assert_eq!(ledger.removed.load(SeqCst), 0, "no copy was ever made");
}

/// A waiter queued before the invalidation wakes without the answer — the
/// queued-before-invalidate regression on the real join path, the gate staying
/// closed so nothing decides on the clock.
#[test]
fn a_waiter_queued_before_the_invalidation_wakes_without_the_answer() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    cell.invalidate();
    match recv(b) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the retired waiter refuses the closed generation: {other:?}"),
    }
    match recv(a) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the retired opener refuses too: {other:?}"),
    }
    script.await_exits(1);
    assert_eq!(ledger.removed.load(SeqCst), 0);
}

/// An in-flight result racing the invalidation is refused: the late result drops,
/// its copy with it, and the next borrow opens in the new generation.
#[test]
fn an_inflight_result_crossing_the_invalidation_is_refused() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        true,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    cell.invalidate();
    gate.open();
    match recv(a) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the closed generation's answer never arrives: {other:?}"),
    }
    // The worker's landing (its late result dropping) is its own event; the
    // waiter's wake came from the invalidation, not from the worker.
    await_condition("the late result lands", || ledger.removed.load(SeqCst) == 1);
    let b = cell
        .access("prod", &cancel)
        .expect("the new generation opens");
    assert_eq!(script.count(), 2);
    drop(b);
    assert_eq!(ledger.removed.load(SeqCst), 2);
}

/// The opening worker re-entering the invalidation (`on_missing` reaches the
/// store's lock through the vault) does not deadlock, and the reentered generation
/// never receives the opener's result.
#[test]
fn the_opening_thread_reentering_the_invalidation_does_not_deadlock() {
    let reenter = Arc::new(OnceLock::new());
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![],
        Some(Arc::clone(&reenter)),
    );
    let cancel = CancellationToken::new();
    let fired = Arc::new(AtomicBool::new(false));
    let (hook_cell, hook_fired) = (Arc::clone(&cell), Arc::clone(&fired));
    if reenter
        .set(Box::new(move || {
            if !hook_fired.swap(true, SeqCst) {
                hook_cell.invalidate();
            }
        }))
        .is_err()
    {
        panic!("the reentry hook sets once");
    }
    match cell.access("prod", &cancel) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("the reentered open answers its own cancellation: {other:?}"),
    }
    assert_eq!(script.count(), 1);
    // The worker's landing (its late result dropping) is its own event; the
    // creator's wake came from the invalidation, not from the worker.
    await_condition("the lost result lands", || ledger.removed.load(SeqCst) == 1);
    let again = cell.access("prod", &cancel).expect("the new generation");
    assert_eq!(script.count(), 2);
    drop(again);
}

/// A precancelled borrow opens nothing.
#[test]
fn a_precancelled_borrow_opens_nothing() {
    let (cell, script, _ledger) = cell_fixture(succeeding(), calm(), false, vec![], None);
    let cancel = CancellationToken::new();
    cancel.cancel();
    match cell.access("prod", &cancel) {
        Err(BorrowError::Cancelled) => {}
        other => panic!("a precancelled borrow is its own cancellation: {other:?}"),
    }
    assert_eq!(script.count(), 0, "nothing was asked");
}

/// A panicking opener wakes every waiter typed (Lost) and leaves no orphaned slot:
/// the next borrow opens again, normally. The gate holds the worker's open until
/// both waiters have joined, so the joining is deterministic, not a race with the
/// panic.
#[test]
fn a_panicking_opener_wakes_its_waiters_and_leaves_no_orphan_slot() {
    let gate = Gate::closed();
    let panic_opener = Arc::new(AtomicBool::new(true));
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        Arc::clone(&panic_opener),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    let b = borrow_on(&cell, "prod", &cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    gate.open();
    for (which, answer) in [("a", recv(a)), ("b", recv(b))] {
        match answer {
            Err(BorrowError::Lost) => {}
            other => panic!("{which}: the lost worker wakes typed: {other:?}"),
        }
    }
    assert_eq!(ledger.removed.load(SeqCst), 0);
    panic_opener.store(false, SeqCst);
    let again = cell.access("prod", &cancel).expect("the healed slot");
    assert_eq!(
        script.count(),
        2,
        "the panicked slot is replaced, not reused"
    );
    drop(again);
}

/// Both answers have been received but not accepted when invalidation lands.
/// Neither borrower may receive a successful lease from the closed generation.
#[test]
fn a_queued_result_before_the_invalidation_is_refused_at_acceptance() {
    let gate = Gate::closed();
    let (cell, script, ledger) = cell_fixture(
        succeeding(),
        calm(),
        false,
        vec![("prod", Arc::clone(&gate))],
        None,
    );
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    script.await_calls(1);
    // Arm acceptance BEFORE the answer can be delivered, then let b join.
    let barrier = cell.test_recv_gate("prod");
    {
        let (open, wake) = &*barrier;
        *lock(open) = false;
        wake.notify_all();
    }
    let b = borrow_on(&cell, "prod", &cancel);
    await_condition("both waiters join", || cell.waiting_on("prod") == 2);
    gate.open();
    await_condition("both results reached acceptance", || {
        cell.test_acceptances() == 2
    });
    cell.invalidate();
    {
        let (open, wake) = &*barrier;
        *lock(open) = true;
        wake.notify_all();
    }
    for (which, answer) in [("a", recv(a)), ("b", recv(b))] {
        match answer {
            Err(BorrowError::Cancelled) => {}
            other => panic!("{which}: the closed generation must refuse: {other:?}"),
        }
    }
    await_condition("the last copy goes with the last holder", || {
        ledger.removed.load(SeqCst) == 1
    });
    let b2 = borrow_on(&cell, "prod", &cancel);
    let b2 = recv(b2).expect("the fresh generation's borrow opens");
    assert_eq!(script.count(), 2);
    drop(b2);
}

#[test]
fn failed_and_lost_answers_recheck_cancellation_and_generation_after_receipt() {
    for panics in [false, true] {
        for invalidate in [false, true] {
            let gate = Gate::closed();
            let (cell, script, _) = cell_fixture(
                failing(),
                Arc::new(AtomicBool::new(panics)),
                false,
                vec![("prod", Arc::clone(&gate))],
                None,
            );
            let cancel = CancellationToken::new();
            let a = borrow_on(&cell, "prod", &cancel);
            script.await_calls(1);
            let barrier = cell.test_recv_gate("prod");
            *lock(&barrier.0) = false;
            let b = borrow_on(&cell, "prod", &cancel);
            await_condition("both waiters joined", || cell.waiting_on("prod") == 2);
            gate.open();
            await_condition("both terminal answers received", || {
                cell.test_acceptances() == 2
            });
            if invalidate {
                cell.invalidate();
            } else {
                cancel.cancel();
            }
            *lock(&barrier.0) = true;
            barrier.1.notify_all();
            for answer in [recv(a), recv(b)] {
                assert!(matches!(answer, Err(BorrowError::Cancelled)), "{answer:?}");
            }
            assert_eq!(script.count(), 1, "no retry of the failed wave");
        }
    }
}

#[test]
fn an_already_open_clone_rechecks_cancellation_and_generation_before_acceptance() {
    for invalidate in [false, true] {
        let (cell, script, ledger) = cell_fixture(succeeding(), calm(), false, vec![], None);
        let a = cell.access("prod", &CancellationToken::new()).unwrap();
        let path = a.resource().fixture.path().to_path_buf();
        let barrier = cell.test_recv_gate("prod");
        *lock(&barrier.0) = false;
        let cancel = CancellationToken::new();
        let b = borrow_on(&cell, "prod", &cancel);
        await_condition("the clone reached acceptance", || {
            cell.test_acceptances() == 2
        });
        if invalidate {
            cell.invalidate();
        } else {
            cancel.cancel();
        }
        *lock(&barrier.0) = true;
        barrier.1.notify_all();
        assert!(matches!(recv(b), Err(BorrowError::Cancelled)));
        assert_eq!(script.count(), 1);
        assert!(path.is_file(), "the first active lease still owns the file");
        drop(a);
        assert_eq!(ledger.removed.load(SeqCst), 1);
        assert!(
            !path.exists(),
            "the last lease removed its actual owned file"
        );
    }
}

#[test]
fn a_late_resource_drop_reenters_the_cell_outside_its_guards() {
    struct ReentrantDrop(Arc<dyn Fn() + Send + Sync>);
    impl Drop for ReentrantDrop {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    type Open =
        Box<dyn Fn(&str, &CancellationToken) -> Result<Arc<ReentrantDrop>, ()> + Send + Sync>;
    type Cell = ResourceCell<Arc<ReentrantDrop>, (), Open>;
    let holder = Arc::new(OnceLock::<std::sync::Weak<Cell>>::new());
    let (dropped, drops) = channel();
    let hook: Arc<dyn Fn() + Send + Sync> = {
        let holder = Arc::clone(&holder);
        Arc::new(move || {
            holder.get().unwrap().upgrade().unwrap().invalidate();
            dropped.send(()).unwrap();
        })
    };
    let gate = Gate::closed();
    let (started, starts) = channel();
    let open: Open = {
        let gate = Arc::clone(&gate);
        Box::new(move |_, _| {
            started.send(()).unwrap();
            gate.wait_open(&CancellationToken::new());
            Ok(Arc::new(ReentrantDrop(Arc::clone(&hook))))
        })
    };
    let cell = Arc::new(ResourceCell::new(open));
    assert!(holder.set(Arc::downgrade(&cell)).is_ok());
    let (sent, answer) = channel();
    let reading = Arc::clone(&cell);
    thread::spawn(move || {
        sent.send(reading.access("prod", &CancellationToken::new()))
            .unwrap();
    });
    starts.recv_timeout(GUARD).unwrap();
    cell.invalidate();
    assert!(matches!(
        answer.recv_timeout(GUARD).unwrap(),
        Err(BorrowError::Cancelled)
    ));
    gate.open();
    drops
        .recv_timeout(GUARD)
        .expect("late Drop reentered without deadlocking");
    let lease = cell.access("prod", &CancellationToken::new()).unwrap();
    drop(lease);
    drops
        .recv_timeout(GUARD)
        .expect("last-lease Drop reentered without deadlocking");
}

/// A refused spawn hands every joined waiter the typed loss, deterministically (the
/// per-cell barrier refuses the next open's spawn), leaving no orphaned slot: the
/// next borrow opens normally.
#[test]
fn a_refused_spawn_hands_the_typed_loss_and_leaves_no_orphan_slot() {
    let (cell, script, _ledger) = cell_fixture(succeeding(), calm(), false, vec![], None);
    let cancel = CancellationToken::new();
    cell.test_refuse_next_spawn();
    match cell.access("prod", &cancel) {
        Err(BorrowError::Lost) => {}
        other => panic!("the refused spawn is the typed loss: {other:?}"),
    }
    assert_eq!(script.count(), 0, "the open never ran");
    let again = cell.access("prod", &cancel).expect("the next borrow opens");
    assert_eq!(script.count(), 1);
    drop(again);
}

#[test]
fn a_refused_spawn_wakes_joiners_and_honors_the_first_borrowers_cancel() {
    let (cell, script, _) = cell_fixture(succeeding(), calm(), false, vec![], None);
    let gate = Gate::closed();
    let (entered, entry) = channel();
    cell.test_before_spawn(Some({
        let gate = Arc::clone(&gate);
        Arc::new(move || {
            entered.send(()).unwrap();
            gate.wait_open(&CancellationToken::new());
        })
    }));
    cell.test_refuse_next_spawn();
    let cancel = CancellationToken::new();
    let a = borrow_on(&cell, "prod", &cancel);
    entry.recv_timeout(GUARD).unwrap();
    let b = borrow_on(&cell, "prod", &CancellationToken::new());
    await_condition("both joined before spawn refusal", || {
        cell.waiting_on("prod") == 2
    });
    cancel.cancel();
    gate.open();
    assert!(matches!(recv(a), Err(BorrowError::Cancelled)));
    assert!(matches!(recv(b), Err(BorrowError::Lost)));
    assert_eq!(script.count(), 0, "no opener ran");
    cell.test_before_spawn(None);
    let lease = cell.access("prod", &CancellationToken::new()).unwrap();
    assert_eq!(script.count(), 1, "a later read starts normally");
    drop(lease);
}

/// The registry's lock seam invalidates its dispatcher OUTSIDE its own guard: the
/// fixture's `invalidate` re-acquires the registry's mutex, which would self-deadlock
/// a call made under the hold, and the hang guard names it.
#[test]
fn the_registry_invalidates_its_dispatcher_outside_its_own_guard() {
    struct Counting {
        invalidations: AtomicUsize,
        registry: Arc<OnceLock<Arc<Registry>>>,
    }
    impl Dispatcher for Counting {
        fn read(
            &self,
            _target: &str,
            _kind: ReadKind,
            _cancel: &CancellationToken,
        ) -> Result<reads::ReadAnswer, Arc<CoreError>> {
            Err(Arc::new(CoreError::Cancelled))
        }
        fn invalidate(&self) {
            self.invalidations.fetch_add(1, SeqCst);
            if let Some(registry) = self.registry.get() {
                let _ = registry.admission_open();
            }
        }
    }
    let registry_slot = Arc::new(OnceLock::new());
    let dispatcher = Arc::new(Counting {
        invalidations: AtomicUsize::new(0),
        registry: Arc::clone(&registry_slot),
    });
    let registry = Registry::new(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>);
    if registry_slot.set(Arc::clone(&registry)).is_err() {
        panic!("the registry sets once");
    }
    registry.pause_and_cancel();
    registry.resume();
    assert_eq!(dispatcher.invalidations.load(SeqCst), 2);
}

/// The adapter's boundary: a failed shared open moves as the shared `Arc<CoreError>`
/// whole — identity, payload, no reconstruction — and a precancelled caller never
/// reaches the pool. The ghost target keeps this off every real probe: the
/// named-target guard is a pure store read.
#[test]
fn a_failed_shared_open_moves_whole_and_a_precancelled_read_never_opens() {
    let store = TempDir::new().expect("an owned empty store root");
    let ctx = Context::for_desktop(store.path().to_path_buf(), "http://unused");
    let reads = CoreReads::new(ctx, Arc::new(|| FIXED_EPOCH_MS));
    let cancel = CancellationToken::new();
    let error = reads
        .read("ghost", ReadKind::Top, &cancel)
        .expect_err("a ghost target's shared open fails");
    assert!(
        matches!(
            &*error,
            CoreError::TargetNotFound { name, .. } if name == "ghost"
        ),
        "{error:?}"
    );
    // The guard runs before any cancel check (WI-796's accepted order, nothing
    // opened or decrypted); the cancel-gated seam itself answers the precancel.
    cancel.cancel();
    let error = reads
        .shared_access("ghost", &cancel)
        .expect_err("a precancelled read");
    assert!(matches!(&*error, CoreError::Cancelled), "{error:?}");
}
