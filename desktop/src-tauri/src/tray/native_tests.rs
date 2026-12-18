// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's native producer sinks' owned-fixture proofs (WI-949): the
//! real external-loss sink over a real close leaf and a real recovery
//! actor with a recording dispatch — the loss invalidates the same leaf
//! synchronously (an observable: the leaf answers no-op afterwards) and
//! the recovery demand arms behind it; the reveal sink arms the same one
//! demand, coalesced while a job owns the reservation.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::{external_loss_sink, reveal_sink};
use crate::tray::close_core::CloseCore;
use crate::tray::recovery::{DispatchRefused, Job, JobDispatch, RecoveryActor, WindowOps};

/// One bounded real-time wait; a timeout is an observed failure.
fn within(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ready() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[derive(Default)]
struct RecordedDispatch {
    jobs: Mutex<Vec<Job>>,
    queued_total: AtomicUsize,
    refuse: AtomicBool,
}

impl RecordedDispatch {
    fn queued(&self) -> usize {
        self.jobs.lock().expect("the job queue").len()
    }
}

impl JobDispatch for RecordedDispatch {
    fn dispatch(&self, job: Job) -> Result<(), DispatchRefused> {
        self.queued_total.fetch_add(1, SeqCst);
        if self.refuse.load(SeqCst) {
            return Err(DispatchRefused);
        }
        self.jobs.lock().expect("the job queue").push(job);
        Ok(())
    }
}

#[derive(Default)]
struct SilentOps;

impl WindowOps for SilentOps {
    fn unminimize(&self) -> Result<(), String> {
        Ok(())
    }
    fn reveal(&self) -> Result<(), String> {
        Ok(())
    }
    fn visible(&self) -> bool {
        false
    }
    fn minimized_supported(&self) -> bool {
        false
    }
    fn minimized(&self) -> bool {
        false
    }
}

fn recovery() -> (crate::tray::recovery::RecoveryHandle, Arc<RecordedDispatch>) {
    let dispatch = Arc::new(RecordedDispatch::default());
    let dispatch_seam: Arc<dyn JobDispatch> = dispatch.clone();
    let handle = RecoveryActor::start(
        Arc::new(SilentOps),
        dispatch_seam,
        Arc::new(|| ()),
        Arc::new(Instant::now),
        Arc::new(Condvar::new()),
    )
    .expect("the recovery actor starts");
    (handle, dispatch)
}

/// A repeated accepted loss invalidates the same close leaf synchronously
/// and then arms recovery: the demand lands (an attempt is dispatched)
/// and the leaf, asked again, answers no-op — the invalidation was the
/// sink's own synchronous act, not the demand's side effect.
#[test]
fn an_external_loss_invalidates_the_leaf_then_arms_recovery() {
    let (handle, dispatch) = recovery();
    // WI-953: a BARE core admits no close ask — the consumer is minted
    // and readied through the real registration transitions first, or
    // `begin_close_ask` latches the quit path (the loss fixture's
    // original bare-core assumption).
    let core = CloseCore::ready_fixture();
    // A genuine current pipeline: the external route may invalidate it.
    let opened = core.begin_close_ask(Duration::from_secs(120), Instant::now());
    assert!(
        matches!(
            opened,
            crate::tray::close_core::policy::AskOutcome::Asked { .. }
        ),
        "the fixture's close ask is admitted, got {opened:?}"
    );
    let sink = external_loss_sink(Arc::clone(&core), &handle);
    sink();
    within("the recovery attempt", || dispatch.queued() >= 1);
    assert!(
        !core.invalidate_external(),
        "the sink's synchronous invalidation already consumed the pipeline"
    );
    // A repeated loss with nothing current still arms the demand — the
    // demand bit coalesces while the reservation stays occupied.
    sink();
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        dispatch.queued_total.load(SeqCst),
        1,
        "the repeated loss coalesces into the one demand"
    );
}

/// The reveal sink arms the same recovery demand and nothing else.
#[test]
fn a_reveal_sink_arms_the_same_demand() {
    let (handle, dispatch) = recovery();
    let sink = reveal_sink(&handle);
    sink();
    within("the recovery attempt", || dispatch.queued() >= 1);
    sink();
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        dispatch.queued_total.load(SeqCst),
        1,
        "the reveal demand coalesces like a loss demand"
    );
}
