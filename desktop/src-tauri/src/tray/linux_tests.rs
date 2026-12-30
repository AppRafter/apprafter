// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The controller's own proofs (WI-915, supervisor-corrected): pure
//! fixtures over injected face and observer doubles driving the same
//! worker steps and the same serve loop the thread runs — enqueue/serve
//! coalescing (not only direct steps), the REAL loss callbacks
//! invalidating at receipt during held IO, immediate permit validation
//! that cannot deadlock, the watch slot released before the bounded
//! stop, liveness observed during busy IO within the slice bound, a
//! genuinely nonblocking close future, supersession and
//! cancel-consumes-once, queued work behind stop and revocation,
//! presentation slot survival across a spawn, and update outcomes that
//! fail closed. No bus, no ksni service: every ask is scripted, every
//! outcome asserted; every potentially-blocking path is bounded by an
//! explicit outer deadline so a lock regression fails instead of
//! hanging forever.

use std::collections::VecDeque;
use std::future::Future as _;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, channel};
use std::sync::{Arc, Mutex};
use std::task::Waker;
use std::task::{Context, Poll};
use std::thread;
use std::time::{Duration, Instant};

use crate::tray::linux_worker::REPROOF_MAX_ROUNDS;
use apprafter_desktop_ipc::TrayCapability;
use futures_lite::future::{block_on, pending};
use zbus::names::{OwnedUniqueName, UniqueName};
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use super::{
    bounded_watch, cancelable_close, refused_fact, CancelGuard, CheckOrigin, CloseCheck,
    CloseRequest, CloseSlot, Core, Face, LinuxController, Mailbox, Shared, Timed, WorkerCell,
    WorkerState, WAKE_CHECK, WAKE_CLOSE, WAKE_STOP, WAKE_UPDATE, WORDS_ITEM_MOVED,
    WORDS_SUPERSEDED,
};
use crate::tray::contract::{ActionSink, LockMenu, LossSink, Presentation};
use crate::tray::icon::{self, BaseImage};
use crate::tray::linux_worker::RunState;
use crate::tray::model::{Badge, TrayView};
use crate::tray::monitor::{EventSink, MonitorEvent};
use crate::tray::native_io::{
    ProofOutcome, Registration, ShutdownOutcome, SpawnOutcome, UpdateOutcome,
};
use crate::tray::policy::{Ownership, Policy, PreflightFact, ProofFact, Spawn};
use crate::tray::policy_seam::NativeSeam;
use crate::PRODUCT_NAME;

/// A deterministic held-IO barrier: the worker ENTERS (visible to the
/// test) and stays parked until the test releases it — no timing races.
#[derive(Default)]
struct Barrier {
    state: Mutex<BarrierState>,
}

#[derive(Default)]
struct BarrierState {
    entered: bool,
    released: bool,
    waker: Option<Waker>,
}

impl Barrier {
    /// The parked side: records entry, registers the waker, waits.
    async fn wait(&self) {
        futures_lite::future::poll_fn(|cx| {
            let mut state = self.state.lock().unwrap();
            if state.released {
                return Poll::Ready(());
            }
            state.entered = true;
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await;
    }

    fn entered(&self) -> bool {
        self.state.lock().unwrap().entered
    }

    fn released(&self) -> bool {
        self.state.lock().unwrap().released
    }

    fn release(&self) {
        let mut state = self.state.lock().unwrap();
        state.released = true;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }
}

/// A statically valid unique name, for pure proof inputs.
fn owner(name: &str) -> OwnedUniqueName {
    UniqueName::try_from(name)
        .unwrap_or_else(|_| panic!("test unique name {name:?} must be valid"))
        .into()
}

/// A statically valid object path, for pure proof inputs.
fn item_path(path: &str) -> OwnedObjectPath {
    ObjectPath::try_from(path)
        .unwrap_or_else(|_| panic!("test object path {path:?} must be valid"))
        .into()
}

/// The proved registration shape the face reports, over fixed names.
fn registration(watcher: &str, connection: &str, path: &str) -> Registration {
    Registration {
        watcher: owner(watcher),
        connection: owner(connection),
        path: item_path(path),
    }
}

/// A minimal owned presentation over one rendered pixel emblem.
fn presentation(title: &str) -> Presentation {
    let base = BaseImage::new(1, 1, &[10, 20, 30, 40])
        .unwrap_or_else(|_| panic!("the test emblem must validate"));
    let icons = Arc::new(icon::render(&base, &Badge::default()));
    let view = TrayView {
        title: title.to_string(),
        status_line: "1 approval pending".into(),
        tooltip_body: vec![],
        badge: Default::default(),
    };
    Presentation::new(view, icons, LockMenu::Eligible)
}

/// A send-and-return sink recording its actions.
fn recorded_sink() -> ActionSink {
    Arc::new(|_| {})
}

/// A reveal hook counting its demands.
fn reveal_counter() -> (LossSink, Arc<Mutex<usize>>) {
    let count = Arc::new(Mutex::new(0usize));
    let hook: LossSink = {
        let count = Arc::clone(&count);
        Arc::new(move || *count.lock().unwrap() += 1)
    };
    (hook, count)
}

/// A watch double: live until killed, counting bounded stops, optionally
/// slow inside the stop so slot-release regressions are observable.
struct TestObserver {
    live: Mutex<bool>,
    stop_calls: Mutex<usize>,
    stop_delay: Option<Duration>,
    stop_signal: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
}

impl TestObserver {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            live: Mutex::new(true),
            stop_calls: Mutex::new(0usize),
            stop_delay: None,
            stop_signal: None,
        })
    }

    fn slow_stop(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            live: Mutex::new(true),
            stop_calls: Mutex::new(0usize),
            stop_delay: Some(delay),
            stop_signal: None,
        })
    }

    /// `stop` announces entry on `entered`, then blocks until the test
    /// sends on `release` — a deterministic held-stop barrier.
    fn barrier_stop(
        entered: std::sync::mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            live: Mutex::new(true),
            stop_calls: Mutex::new(0usize),
            stop_delay: None,
            stop_signal: Some((entered, Mutex::new(release))),
        })
    }

    fn kill(&self) {
        *self.live.lock().unwrap() = false;
    }

    fn revive(&self) {
        *self.live.lock().unwrap() = true;
    }

    fn stop_calls(&self) -> usize {
        *self.stop_calls.lock().unwrap()
    }
}

impl super::Observer for TestObserver {
    fn observation_live(&self) -> bool {
        *self.live.lock().unwrap()
    }

    fn stop(self: Arc<Self>, _bound: Duration) {
        *self.stop_calls.lock().unwrap() += 1;
        if let Some(delay) = self.stop_delay {
            thread::sleep(delay);
        }
        if let Some((entered, release)) = self.stop_signal.as_ref() {
            let _ = entered.send(());
            let _ = release.lock().unwrap().recv();
        }
        *self.live.lock().unwrap() = false;
    }
}

/// A deterministic face: scripted outcome queues, a shared call log, no
/// bus. The REAL production sink handed to `install_observer` is
/// captured so tests can fire the true callback at receipt time.
struct DoubleFace {
    preflight: PreflightFact,
    proofs: Mutex<VecDeque<ProofOutcome>>,
    spawns: Mutex<VecDeque<SpawnOutcome>>,
    updates: Mutex<VecDeque<UpdateOutcome>>,
    install_failure: Option<&'static str>,
    observer: Option<Arc<TestObserver>>,
    connected: bool,
    presenting: bool,
    calls: Arc<Mutex<Vec<&'static str>>>,
    updated: Arc<Mutex<Vec<String>>>,
    spawned_titles: Mutex<Vec<String>>,
    installed_sink: Mutex<Option<EventSink>>,
    connect_barrier: Option<Arc<Barrier>>,
    proof_barrier: Option<Arc<Barrier>>,
    shutdown_barrier: Option<Arc<Barrier>>,
    update_barrier: Option<Arc<Barrier>>,
    install_signal: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
    install_release: Option<mpsc::Sender<()>>,
    panic_on_proof_when_empty: bool,
    progress: Mutex<Option<mpsc::Sender<&'static str>>>,
}

impl Default for DoubleFace {
    fn default() -> Self {
        Self {
            preflight: PreflightFact::HostReady,
            proofs: Mutex::new(VecDeque::new()),
            spawns: Mutex::new(VecDeque::new()),
            updates: Mutex::new(VecDeque::new()),
            install_failure: None,
            observer: None,
            connected: false,
            presenting: false,
            calls: Arc::new(Mutex::new(Vec::new())),
            updated: Arc::new(Mutex::new(Vec::new())),
            spawned_titles: Mutex::new(Vec::new()),
            installed_sink: Mutex::new(None),
            connect_barrier: None,
            proof_barrier: None,
            shutdown_barrier: None,
            update_barrier: None,
            install_signal: None,
            install_release: None,
            panic_on_proof_when_empty: false,
            progress: Mutex::new(None),
        }
    }
}

impl DoubleFace {
    /// A face with scripted proof and spawn queues.
    fn scripted(
        observer: Option<Arc<TestObserver>>,
        proofs: Vec<ProofOutcome>,
        spawns: Vec<SpawnOutcome>,
    ) -> Self {
        Self {
            observer,
            proofs: Mutex::new(VecDeque::from(proofs)),
            spawns: Mutex::new(VecDeque::from(spawns)),
            ..Default::default()
        }
    }

    #[allow(dead_code)]
    fn push_proofs(&self, proofs: &[ProofOutcome]) {
        self.proofs.lock().unwrap().extend(proofs.iter().cloned());
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }

    fn count(&self, call: &str) -> usize {
        self.calls().iter().filter(|seen| **seen == call).count()
    }

    fn updated(&self) -> Vec<String> {
        self.updated.lock().unwrap().clone()
    }

    fn spawned_titles(&self) -> Vec<String> {
        self.spawned_titles.lock().unwrap().clone()
    }

    fn record(&self, call: &'static str) {
        self.calls.lock().unwrap().push(call);
        if let Some(progress) = self.progress.lock().unwrap().as_ref() {
            let _ = progress.send(call);
        }
    }

    /// The REAL callback the production path installed, for receipt-time
    /// tests. Panics if the face never installed one.
    fn installed_sink(&self) -> EventSink {
        self.installed_sink
            .lock()
            .unwrap()
            .clone()
            .expect("the production watch sink was captured")
    }
}

impl Face for DoubleFace {
    fn presenting(&self) -> bool {
        self.presenting
    }

    async fn connect(&mut self, _budget: Duration) -> bool {
        // Idempotent exactly like the retained connection.
        if self.connected {
            return true;
        }
        self.record("connect");
        if let Some(barrier) = self.connect_barrier.as_ref() {
            barrier.wait().await;
        }
        self.connected = true;
        true
    }

    fn install_observer(
        &mut self,
        sink: EventSink,
    ) -> Result<Arc<dyn super::Observer>, &'static str> {
        self.record("install");
        if let Some((entered, release)) = self.install_signal.as_ref() {
            let _ = entered.send(());
            let _ = release.lock().unwrap().recv();
        }
        if let Some(release) = self.install_release.as_ref() {
            let _ = release.send(());
        }
        *self.installed_sink.lock().unwrap() = Some(sink);
        match self.install_failure {
            Some(reason) => Err(reason),
            None => Ok(
                Arc::clone(self.observer.as_ref().expect("a test observer is supplied"))
                    as Arc<dyn super::Observer>,
            ),
        }
    }

    async fn preflight(&mut self, _budget: Duration) -> PreflightFact {
        self.record("preflight");
        self.preflight
    }

    async fn own_item_proof(&mut self, _budget: Duration) -> ProofOutcome {
        self.record("proof");
        if let Some(barrier) = self.proof_barrier.as_ref() {
            barrier.wait().await;
        }
        let popped = self.proofs.lock().unwrap().pop_front();
        match popped {
            Some(outcome) => outcome,
            None if self.panic_on_proof_when_empty => {
                panic!("injected worker panic: no scripted proof left")
            }
            None => panic!(
                "a scripted proof for every ask (calls so far: {:?})",
                self.calls.lock().unwrap().clone()
            ),
        }
    }

    async fn spawn(
        &mut self,
        presentation: Presentation,
        _sink: ActionSink,
        _on_loss: Option<LossSink>,
        _budget: Duration,
    ) -> SpawnOutcome {
        self.record("spawn");
        self.spawned_titles
            .lock()
            .unwrap()
            .push(presentation.view().title.clone());
        self.spawns
            .lock()
            .unwrap()
            .pop_front()
            .expect("a scripted spawn for every ask")
    }

    async fn update(&self, presentation: Presentation, _budget: Duration) -> UpdateOutcome {
        self.record("update");
        if let Some(barrier) = self.update_barrier.as_ref() {
            barrier.wait().await;
        }
        self.updated
            .lock()
            .unwrap()
            .push(presentation.view().title.clone());
        self.updates
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(UpdateOutcome::Acked)
    }

    async fn shutdown(&mut self, _budget: Duration) -> ShutdownOutcome {
        self.record("shutdown");
        if let Some(barrier) = self.shutdown_barrier.as_ref() {
            barrier.wait().await;
        }
        ShutdownOutcome::NotRunning
    }
}

/// A core over explicit inputs, the way the controller builds it.
fn core(ownership: Ownership) -> Arc<Core> {
    core_with(ownership, None, None)
}

/// A core with an optional first presentation and reveal hook.
fn core_with(
    ownership: Ownership,
    initial: Option<Presentation>,
    reveal: Option<LossSink>,
) -> Arc<Core> {
    Arc::new(Core::new(ownership, initial, recorded_sink(), reveal))
}

/// The worker state and its mailbox, over the shared core.
fn harness(core: Arc<Core>) -> (RunState, Arc<Mailbox>) {
    let mailbox = Arc::new(Mailbox::new());
    (
        RunState {
            core: Arc::clone(&core),
            mailbox: Arc::clone(&mailbox),
            retry: None,
            reproof_retry: None,
            initialized: false,
        },
        mailbox,
    )
}

/// The prove step with a slot, unwrapping the posted answer.
fn proved_permit(state: &mut RunState, face: &mut DoubleFace, core: &Arc<Core>) -> super::Permit {
    let (ticket, slot) = (core.mint_close().expect("minted"), CloseSlot::new());
    state.prove(face, ticket, Some(Arc::clone(&slot)), super::PROBE_TIMEOUT);
    slot.take_answer()
        .expect("the close answer was posted")
        .permit
        .expect("a proved close check delivers the permit")
}

#[test]
fn pending_and_second_ownership_ask_the_face_for_nothing() {
    let mut face = DoubleFace::default();
    let core = core(Ownership::PrimaryPending);
    let (mut state, mailbox) = harness(Arc::clone(&core));
    mailbox.wake(WAKE_UPDATE | WAKE_CHECK);
    state.observe(&mut face);
    state.check(&mut face);
    state.update_face(&mut face);
    assert!(
        face.calls().is_empty(),
        "a pending primary touches no bus: {:?}",
        face.calls()
    );
    {
        let mut policy = core.policy_lock();
        policy.set_ownership(Ownership::SecondInstance);
    }
    state.check(&mut face);
    state.observe(&mut face);
    assert!(
        face.calls().is_empty(),
        "a second instance stays off the bus"
    );
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "another instance owns the tray".into(),
        },
        "the honest second-instance words"
    );
}

#[test]
fn primary_startup_connects_watches_spawns_once_then_proves() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(
        face.calls(),
        ["connect", "install", "preflight", "spawn", "proof"],
        "connect, watch first, then preflight, the one spawn, the fresh proof"
    );
    assert_eq!(state.core.spawn_state(), Spawn::AttemptSpent);
    assert_eq!(
        state.core.capability(),
        TrayCapability::Available,
        "the proved registration is the only availability truth"
    );
    assert!(
        state.core.observer_live(),
        "the watch stands under the proof"
    );
    assert_eq!(
        face.spawned_titles(),
        ["1 approval pending"],
        "the spawn served the slot's presentation"
    );

    let before = face.calls();
    state.check(&mut face);
    assert_eq!(
        face.calls(),
        before,
        "a settled controller asks nothing new"
    );
}

#[test]
fn one_spawn_attempt_survives_a_timeout_and_never_respawns() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![],
        vec![SpawnOutcome::Timeout],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(face.count("spawn"), 1, "exactly one spawn ask");
    assert_eq!(
        state.core.spawn_state(),
        Spawn::AttemptSpent,
        "the attempt is spent by a timeout like any other verdict"
    );
    mailbox.wake(WAKE_CHECK | WAKE_UPDATE);
    state.observe(&mut face);
    state.check(&mut face);
    state.update_face(&mut face);
    assert_eq!(
        face.count("spawn"),
        1,
        "no timeout, tick or later ask respawns"
    );
    assert!(!face.presenting(), "a timed-out spawn retains no handle");
}

#[test]
fn an_install_failure_stays_honest_and_asks_no_proof() {
    let mut face = DoubleFace {
        observer: Some(TestObserver::new()),
        install_failure: Some("the watch did not start"),
        ..Default::default()
    };
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(
        face.calls(),
        ["connect", "install"],
        "nothing is probed or spawned unwatched"
    );
    assert_eq!(
        state.core.capability(),
        TrayCapability::Unknown {
            reason: Some("the watch did not start".into()),
        },
        "the failed install publishes its fixed words"
    );
    assert_eq!(
        state.core.spawn_state(),
        Spawn::NotAttempted,
        "a failed watch never spends the one attempt"
    );
}

#[test]
fn a_loss_at_callback_receipt_kills_a_permit_during_held_io() {
    // Started and available, with one close permit already issued, and
    // an update ask HELD pending behind the loss.
    let (hook, reveals) = reveal_counter();
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),    // start
            ProofOutcome::Anchored(ProofFact::Proved),    // the close proof
            ProofOutcome::Anchored(ProofFact::NoWatcher), // the post-loss recheck
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);
    let permit = proved_permit(&mut state, &mut face, &core);
    assert!(core.admits(&permit), "the fresh permit validates");

    // Hold IO: a presentation deposit and its update ask stay queued.
    core.deposit(presentation("later"));
    mailbox.wake(WAKE_UPDATE);

    // The REAL monitor callback fires the watcher loss. At RECEIPT —
    // before it returns, before any sweep — the standing proof and the
    // queued permit must die.
    let sink = face.installed_sink();
    sink(MonitorEvent::WatcherGone);
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher was lost".into(),
        },
        "the loss invalidated at receipt, while the update was still held"
    );
    assert!(
        !core.admits(&permit),
        "no permit survives the received loss"
    );
    assert_eq!(*reveals.lock().unwrap(), 1, "the lost live tray reveals");

    // Only now does the serialized sweep run: the armed recheck proves
    // under the still-standing watch, and availability is honest again.
    state.check(&mut face);
    assert_eq!(
        face.count("proof"),
        3,
        "the recheck proved under the re-armed watch"
    );
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher is gone".into(),
        },
        "the recheck's honest absence — a hint never reads as a registration"
    );
}

#[test]
fn superseded_and_out_of_order_answers_are_refused() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    let mut policy = core.policy_lock();
    policy.refresh_requested();
    let stale = policy.take_refresh().expect("the coalesced refresh mints");
    let fresh = policy
        .close_check_requested()
        .expect("the close check supersedes it");
    drop(policy);

    state.prove(&mut face, stale, None, super::PROBE_TIMEOUT);
    assert_eq!(
        core.capability(),
        TrayCapability::Available,
        "a superseded answer changes nothing, even proved"
    );
    let slot = CloseSlot::new();
    state.prove(
        &mut face,
        fresh,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    let check = slot.take_answer().expect("answered once");
    assert!(
        check.permit.is_some(),
        "only the one outstanding close check delivers the permit"
    );
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the accepted settlement (proved) is this check's own, not a replaced one"
    );
}

#[test]
fn one_pending_close_request_and_its_explicit_supersession() {
    let core = core(Ownership::Primary);
    let _ = core.admit(&PreflightFact::HostReady);
    let (mut state, mailbox) = harness(Arc::clone(&core));
    let t1 = core.mint_close().expect("minted");
    let s1 = CloseSlot::new();
    assert!(
        mailbox
            .offer_close(CloseRequest {
                ticket: t1,
                deadline: Instant::now() + Duration::from_secs(1),
                slot: Arc::clone(&s1),
            })
            .is_none(),
        "the first request pends"
    );
    let t2 = core.mint_close().expect("minted");
    let s2 = CloseSlot::new();
    let superseded = mailbox.offer_close(CloseRequest {
        ticket: t2,
        deadline: Instant::now() + Duration::from_secs(1),
        slot: Arc::clone(&s2),
    });
    // The controller refuses the older request explicitly, at once.
    let old = superseded.expect("the older request is returned for explicit refusal");
    old.slot.post(CloseCheck {
        fact: ProofFact::Unknown {
            reason: WORDS_SUPERSEDED,
        },
        permit: None,
        origin: CheckOrigin::Superseded,
    });
    let settled = old.slot.take_answer().expect("settled");
    assert_eq!(
        settled.fact,
        ProofFact::Unknown {
            reason: WORDS_SUPERSEDED,
        },
        "the superseded future resolves refused immediately"
    );
    assert_eq!(
        settled.origin,
        CheckOrigin::Superseded,
        "the replaced request's refusal names Superseded provenance"
    );
    // The worker takes exactly the latest, and a dead-watch gate asks
    // no IO for it: the ticket is consumed honestly instead.
    let mut face = DoubleFace {
        observer: Some(TestObserver::new()),
        install_failure: Some("the watch did not start"),
        ..Default::default()
    };
    state.close(&mut face);
    assert!(
        mailbox.take_close().is_none(),
        "one sweep consumed the one pending request"
    );
    assert_eq!(
        face.count("proof"),
        0,
        "the gate refuses a not-started controller without IO"
    );
}

#[test]
fn an_identity_change_fails_closed_and_never_publishes_available() {
    let (hook, reveals) = reveal_counter();
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::IdentityChanged {
                anchored: registration(":1.10", ":1.24", "/StatusNotifierItem"),
                observed: registration(":1.99", ":1.77", "/StatusNotifierItem"),
            },
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);

    let (ticket, slot) = {
        let mut policy = core.policy_lock();
        policy.refresh_requested();
        (
            policy.take_refresh().expect("the refresh mints"),
            CloseSlot::new(),
        )
    };
    state.prove(
        &mut face,
        ticket,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    let check = slot.take_answer().expect("answered once");
    assert_eq!(
        check.fact,
        ProofFact::Unknown {
            reason: WORDS_ITEM_MOVED,
        },
        "the discontinuity is an honest unknown, never a flattened Proved"
    );
    assert!(check.permit.is_none(), "a moved identity grants no permit");
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "the standing proof died with the identity change"
    );
    assert_eq!(*reveals.lock().unwrap(), 1, "the lost live tray reveals");
}

#[test]
fn deposits_coalesce_into_one_update_under_a_busy_face() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    face.presenting = true;

    // Three deposits and three asks while one update is serialized.
    core.deposit(presentation("first"));
    core.deposit(presentation("second"));
    core.deposit(presentation("third"));
    state.update_face(&mut face);
    state.update_face(&mut face);
    state.update_face(&mut face);
    assert_eq!(face.count("update"), 1, "many hands, one bounded update");
    assert_eq!(
        face.updated(),
        ["third"],
        "the latest presentation wins whole"
    );
    assert!(core.latest_is_none(), "the slot drained with the update");
}

#[test]
fn every_recovery_reveals_again_and_every_loss_invalidates() {
    let (hook, reveals) = reveal_counter();
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),    // start
            ProofOutcome::Anchored(ProofFact::NoWatcher), // first loss recheck
            ProofOutcome::Anchored(ProofFact::Proved),    // recovery
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(*reveals.lock().unwrap(), 0, "no loss yet, no reveal");

    let sink = face.installed_sink();
    sink(MonitorEvent::WatcherGone);
    assert_eq!(*reveals.lock().unwrap(), 1, "the first loss reveals");
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher was lost".into(),
        },
        "invalidated at receipt"
    );

    // The loss's recheck honestly observes absence.
    state.check(&mut face);
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher is gone".into(),
        },
    );

    // A recovery hint demands a fresh proof, never reads as a
    // registration — the proof alone makes it available again.
    sink(MonitorEvent::WatcherAppeared {
        owner: owner(":1.5"),
    });
    state.check(&mut face);
    assert_eq!(
        core.capability(),
        TrayCapability::Available,
        "the fresh proof recovered"
    );
    assert_eq!(*reveals.lock().unwrap(), 1, "a recovery demands no reveal");

    sink(MonitorEvent::WatcherGone);
    assert_eq!(*reveals.lock().unwrap(), 2, "the next loss reveals again");
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "the second loss invalidates exactly like the first"
    );
}

#[test]
fn a_dead_watch_is_an_observation_loss_within_one_idle_sweep() {
    let (hook, reveals) = reveal_counter();
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert!(core.observer_live());

    // The watch dies without our stop and without any event; the idle
    // sweep observes it, arms the recheck, and the fresh watch re-proves
    // before anything is called available again.
    observer.kill();
    state.observe(&mut face);
    assert_eq!(
        core.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher was lost".into(),
        },
        "the silent death was invalidated at observation"
    );
    // The re-armed watch is a fresh, live one.
    observer.revive();
    state.check(&mut face);
    assert_eq!(face.count("install"), 2, "a fresh watch is armed");
    assert!(core.observer_live(), "the re-armed watch stands");
    assert_eq!(
        core.capability(),
        TrayCapability::Available,
        "the fresh proof under the fresh watch recovered"
    );
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the dead watch demanded the reveal"
    );
}

#[test]
fn a_permit_dies_when_validation_finds_the_watch_dead() {
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    let permit = proved_permit(&mut state, &mut face, &core);
    assert!(core.admits(&permit), "the fresh permit validates");

    // The watch dies before the hide: validation refuses AND invalidates,
    // promptly (the outer bound keeps a lock regression a failure).
    observer.kill();
    let started = Instant::now();
    assert!(!core.admits(&permit), "no permit outlives its watch");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "validation must never wait on a lock regression"
    );
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "the cached capability died with the watch"
    );
    observer.revive();
    assert!(!core.admits(&permit), "the era moved: a new proof is owed");
}

#[test]
fn admits_with_a_dead_watch_and_a_pending_reveal_cannot_deadlock() {
    // The pre-correction bug: `admits` held the policy lock and drained
    // the reveal, which locks the same mutex. The regression drives the
    // exact interleaving — a standing reveal demand, then a dead watch —
    // and asserts the call RETURNS within the outer bound.
    let (hook, reveals) = reveal_counter();
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);

    // A reveal demand stands (a loss already invalidated once)…
    core.invalidate();
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1);
    // …and the permit for the CURRENT era is issued, then the watch dies.
    let permit = proved_permit(&mut state, &mut face, &core);
    observer.kill();

    let started = Instant::now();
    let admitted = core.admits(&permit);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "admits returned in bounded time"
    );
    assert!(!admitted);
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        2,
        "the hook was reached without a deadlock"
    );
}

#[test]
fn the_watch_slot_is_released_before_the_bounded_stop() {
    // The pre-correction bug: `stop_observer` held the observer mutex
    // across the bounded native stop. The regression reads the slot from
    // another thread DURING the bounded stop — a held guard would block
    // that read past the outer deadline and fail the test.
    let core = core(Ownership::Primary);
    core.set_observer(Some(TestObserver::slow_stop(Duration::from_millis(80))));
    let stopper = {
        let core = Arc::clone(&core);
        thread::spawn(move || core.stop_observer(Duration::from_millis(500)))
    };
    thread::sleep(Duration::from_millis(20));
    let (tx, rx) = channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            let _ = tx.send(core.observer_live());
        });
    }
    let live = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("the slot must release before the bounded stop");
    assert!(!live, "the watch was taken before the bounded stop ran");
    stopper.join().expect("the bounded stop ends");
}

#[test]
fn liveness_is_observed_during_busy_io_within_the_slice_bound() {
    let (hook, reveals) = reveal_counter();
    let observer = TestObserver::new();
    let core = core_with(
        Ownership::Primary,
        Some(presentation("held")),
        Some(hook.clone()),
    );
    let _ = hook;
    let _ = core.admit(&PreflightFact::HostReady);
    core.set_observer(Some(Arc::clone(&observer) as Arc<dyn super::Observer>));
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    let permit = proved_permit(&mut state, &mut face, &core);
    assert!(core.admits(&permit), "precondition: the permit stands");

    // The busy IO: a future that never answers, sliced at the bound.
    let guard_calls = Arc::new(AtomicUsize::new(0));
    let killer = {
        let observer = Arc::clone(&observer);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            observer.kill();
        })
    };
    let core_for_guard = Arc::clone(&core);
    let calls = Arc::clone(&guard_calls);
    let outcome = block_on(bounded_watch(
        Duration::from_millis(150),
        Duration::from_millis(20),
        pending::<u8>(),
        &mut move || {
            calls.fetch_add(1, Ordering::SeqCst);
            core_for_guard.guard_tick();
        },
    ));
    killer.join().expect("the killer thread ends");
    assert!(
        matches!(outcome, Timed::TimedOut),
        "the parked IO is bounded"
    );
    assert!(
        guard_calls.load(Ordering::SeqCst) >= 3,
        "the liveness guard ran during busy IO, not only after it"
    );
    assert!(
        !core.admits(&permit),
        "the permit died with the watch, mid-IO"
    );
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "the cached capability was invalidated during the busy IO"
    );
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the reveal was demanded at observation"
    );
}

#[test]
fn the_close_future_never_blocks_on_its_first_poll() {
    let slot = CloseSlot::new();
    let fut = pin!(cancelable_close(
        super::CancelGuard {
            slot: Arc::clone(&slot),
            defused: false,
        },
        Arc::clone(&slot),
        Instant::now() + Duration::from_millis(50)
    ));
    let mut fut = fut;
    let mut context = Context::from_waker(std::task::Waker::noop());
    assert!(
        matches!(fut.as_mut().poll(&mut context), Poll::Pending),
        "the first poll with an unsatisfied slot answers Pending without blocking"
    );
    slot.post(CloseCheck {
        fact: ProofFact::Proved,
        permit: None,
        origin: CheckOrigin::Current,
    });
    assert!(
        matches!(fut.as_mut().poll(&mut context), Poll::Ready(_)),
        "the posted answer wakes the future"
    );
}

#[test]
fn a_cancelled_check_still_consumes_its_ticket_exactly_once() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    let (ticket, slot) = (core.mint_close().expect("minted"), CloseSlot::new());
    slot.cancel(); // the caller dropped the future mid-check
    state.prove(
        &mut face,
        ticket,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    // The cancelled result NEVER applies its observed answer: the honest
    // refusal consumes the ticket exactly once without promoting
    // capability.
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "a cancelled close result must never promote capability"
    );
    assert!(
        core.mint_close().is_ok(),
        "the consumed ticket cleared the pending check"
    );
}

#[test]
fn a_stopped_controller_sweeps_nothing_and_names_the_stop() {
    let mut face = DoubleFace::default();
    let core = core(Ownership::Primary);
    let (mut state, mailbox) = harness(Arc::clone(&core));
    mailbox.wake(WAKE_UPDATE | WAKE_CHECK);
    core.halt();
    let terminal = state.run(&mut face);
    assert_eq!(
        terminal,
        super::WorkerTerminal::Stopped,
        "the stop truth ends the sweep"
    );
    assert!(
        face.calls().is_empty(),
        "after the stop nothing native is asked: {:?}",
        face.calls()
    );
    // A spent attempt names the stop; a never-started one names the gate
    // (which stays true after a stop, too).
    let _ = core.admit(&PreflightFact::HostReady);
    core.stop();
    assert_eq!(
        refused_fact(&core.policy_lock()),
        ProofFact::Unknown {
            reason: "the tray was stopped",
        },
        "the refused close check names the stop"
    );
    let words = refused_fact(&core.policy_lock());
    assert_eq!(
        words,
        core.refused_fact(),
        "the core's own refusal words agree"
    );
}

/// A serve-level shared handle over the given core and mailbox.
fn shared_of(core: &Arc<Core>, mailbox: &Arc<Mailbox>) -> Arc<Shared> {
    Arc::new(Shared {
        core: Arc::clone(core),
        mailbox: Arc::clone(mailbox),
        worker: WorkerCell::default(),
    })
}

#[test]
fn queued_work_behind_a_stop_is_never_started_and_cleanup_runs_once() {
    let face = DoubleFace::default();
    let calls = Arc::clone(&face.calls);
    let core = core(Ownership::Primary);
    let mailbox = Arc::new(Mailbox::new());
    mailbox.wake(WAKE_UPDATE | WAKE_CHECK);
    let shared = shared_of(&core, &mailbox);
    core.halt();
    let (done, done_rx) = channel::<()>();
    thread::spawn(move || {
        super::serve(shared, face);
        let _ = done.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the worker ends bounded");
    assert_eq!(
        *calls.lock().unwrap(),
        ["shutdown"],
        "only the best-effort bounded cleanup ran; no queued ask, no respawn"
    );
}

#[test]
fn revocation_after_activation_cleans_up_bounded_and_never_respawns() {
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let calls = Arc::clone(&face.calls);
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, mailbox) = harness(Arc::clone(&core));
    // The activation happened on the main thread: started state.
    state.check(&mut face);
    assert_eq!(face.count("spawn"), 1);

    let shared = shared_of(&core, &mailbox);
    let (done, done_rx) = channel::<()>();
    thread::spawn(move || {
        super::serve(shared, face);
        let _ = done.send(());
    });
    // Revoke while the worker idles: the boundary gate ends the run and
    // the existing service is cleaned up bounded — never spawned again.
    {
        let mut policy = core.policy_lock();
        policy.set_ownership(Ownership::SecondInstance);
    }
    mailbox.wake(WAKE_CHECK);
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the worker ends bounded after the revocation");
    let calls_after = calls.lock().unwrap().clone();
    assert_eq!(
        calls_after.iter().filter(|call| **call == "spawn").count(),
        1,
        "exactly the one activation spawn, never another"
    );
    assert_eq!(
        calls_after.last(),
        Some(&"shutdown"),
        "the revocation cleaned the existing service up bounded"
    );
    assert_eq!(
        observer.stop_calls(),
        1,
        "the installed watch was stopped bounded"
    );
}

#[test]
fn no_presentation_startup_spends_nothing_and_a_later_deposit_survives_the_spawn() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let (mut state, _mailbox) = harness(core(Ownership::Primary));
    // No presentation at all: readiness fails BEFORE any native ask.
    state.check(&mut face);
    assert!(
        face.calls().is_empty(),
        "no connect, no watch, no probe, no spawn"
    );
    assert_eq!(
        state.core.spawn_state(),
        Spawn::NotAttempted,
        "nothing was spent"
    );

    // With a presentation the startup runs and the spawn serves it.
    state.core.deposit(presentation("first"));
    state.check(&mut face);
    assert_eq!(
        face.spawned_titles(),
        ["first"],
        "the spawn took the slot's presentation"
    );

    // A deposit after the spawn survives in the slot and is applied.
    state.core.deposit(presentation("second"));
    face.presenting = true;
    state.update_face(&mut face);
    assert_eq!(
        face.updated(),
        ["second"],
        "the newer presentation survived the spawn"
    );
    assert!(state.core.latest_is_none());
}

#[test]
fn every_unusable_update_outcome_fails_closed() {
    for (name, outcome) in [
        ("service gone", UpdateOutcome::ServiceGone),
        ("uncertain", UpdateOutcome::Uncertain),
        ("missing handle", UpdateOutcome::MissingHandle),
    ] {
        let (hook, reveals) = reveal_counter();
        let observer = TestObserver::new();
        let mut face = DoubleFace::scripted(
            Some(Arc::clone(&observer)),
            vec![
                ProofOutcome::Anchored(ProofFact::Proved),
                ProofOutcome::Anchored(ProofFact::Proved),
            ],
            vec![SpawnOutcome::Spawned],
        );
        let core = core_with(
            Ownership::Primary,
            Some(presentation("1 approval pending")),
            Some(hook),
        );
        let (mut state, _mailbox) = harness(Arc::clone(&core));
        state.check(&mut face);
        let permit = proved_permit(&mut state, &mut face, &core);
        assert!(core.admits(&permit), "precondition for {name}");

        // The unusable update: the standing proof dies, the reveal is
        // demanded, the permit stops admitting.
        face.presenting = true;
        face.updates = Mutex::new(VecDeque::from([outcome]));
        core.deposit(presentation("n"));
        state.update_face(&mut face);
        assert_ne!(
            core.capability(),
            TrayCapability::Available,
            "{name} must not leave the old Available standing"
        );
        assert!(!core.admits(&permit), "{name} kills the queued permit");
        assert_eq!(*reveals.lock().unwrap(), 1, "{name} demands the reveal");
    }
}

#[test]
fn the_serve_loop_coalesces_deposits_into_one_update_and_stops_bounded() {
    let observer = TestObserver::new();
    let mut started_face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, mailbox) = harness(Arc::clone(&core));
    state.check(&mut started_face);

    // Three deposits and three asks, queued before the worker runs.
    core.deposit(presentation("first"));
    core.deposit(presentation("second"));
    core.deposit(presentation("third"));
    mailbox.wake(WAKE_UPDATE);
    mailbox.wake(WAKE_UPDATE);
    mailbox.wake(WAKE_UPDATE);

    let face = DoubleFace {
        presenting: true,
        observer: Some(Arc::clone(&observer)),
        ..Default::default()
    };
    let updated = Arc::clone(&face.updated);
    let calls = Arc::clone(&face.calls);
    let shared = shared_of(&core, &mailbox);
    let (done, done_rx) = channel::<()>();
    thread::spawn(move || {
        super::serve(shared, face);
        let _ = done.send(());
    });
    thread::sleep(Duration::from_millis(150)); // the sweep ran
    {
        let mut policy = core.policy_lock();
        policy.stop_requested();
    }
    core.halt();
    mailbox.wake(WAKE_STOP);
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the worker ends bounded");
    assert_eq!(
        updated.lock().unwrap().clone(),
        ["third"],
        "one bounded update, latest wins"
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| **call == "update")
            .count(),
        1,
        "the coalesced bits collapsed into one serialized operation"
    );
}

#[test]
fn the_controller_constructs_pure_and_starts_exactly_once() {
    let controller = LinuxController::new(
        Ownership::PrimaryPending,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    assert_eq!(
        controller.worker_state(),
        WorkerState::NotStarted,
        "construction is pure: no worker, no bus"
    );
    // A not-started controller answers a close check from the policy's
    // own gate, without any worker at all.
    let check = block_on(controller.fresh_close_check(Duration::from_secs(1)));
    assert_eq!(
        check.fact,
        ProofFact::Unknown {
            reason: "sole ownership of the tray is not confirmed yet",
        },
        "the refused check names the ownership gate"
    );
    assert!(check.permit.is_none());
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the gate's mint refusal is this check's current settlement"
    );
    controller.start().expect("the first start wins");
    assert_eq!(controller.worker_state(), WorkerState::Running);
    assert!(
        controller.start().is_err(),
        "the one-start guard refuses a second start"
    );
    controller.stop_request();
}

#[test]
fn the_refused_close_check_names_its_gate() {
    let pending_policy = Policy::new();
    assert_eq!(
        refused_fact(&pending_policy),
        ProofFact::Unknown {
            reason: "sole ownership of the tray is not confirmed yet",
        },
    );
    let mut second = Policy::new();
    second.set_ownership(Ownership::SecondInstance);
    assert_eq!(
        refused_fact(&second),
        ProofFact::Unknown {
            reason: "another instance owns the tray",
        },
    );
    let mut fresh = Policy::new();
    fresh.set_ownership(Ownership::Primary);
    assert_eq!(
        refused_fact(&fresh),
        ProofFact::Unknown {
            reason: "the tray has not started in this session",
        },
    );
    let _ = fresh.admit_spawn(&PreflightFact::HostReady);
    fresh.stop_requested();
    assert_eq!(
        refused_fact(&fresh),
        ProofFact::Unknown {
            reason: "the tray was stopped",
        },
    );
}

#[test]
fn the_worker_uses_the_accepted_bounds() {
    assert_eq!(super::TICK, Duration::from_millis(500));
    assert_eq!(super::LIVENESS_SLICE, Duration::from_millis(500));
    assert_eq!(super::CONNECT_BUDGET, Duration::from_secs(5));
    assert_eq!(super::CHECK_CAP, Duration::from_secs(2));
    assert_eq!(super::MONITOR_STOP_BOUND, Duration::from_secs(2));
    assert_eq!(super::RETRY_BASE, Duration::from_secs(1));
    assert_eq!(super::RETRY_CAP, Duration::from_secs(30));
    assert_eq!(
        super::WORDS_ITEM_MOVED,
        "the tray item moved to another registration identity"
    );
}

/// The stable id comes from the accepted face's own word, never invented
/// here: the bridge builds `NativeIo` with exactly the same
/// `PRODUCT_NAME.to_lowercase()` the accepted `sni` face serves.
#[test]
fn the_face_serves_the_accepted_stable_id() {
    assert_eq!(PRODUCT_NAME.to_lowercase(), "apprafter");
}

// ===== second-corrections.md regressions (RED on pre-correction code) =====

#[test]
fn a_cancelled_close_result_never_promotes_capability() {
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    let (ticket, slot) = (core.mint_close().expect("minted"), CloseSlot::new());
    slot.cancel(); // the caller cancelled before the answer came back
    state.prove(
        &mut face,
        ticket,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    // The cancelled result must NOT restore/promote availability — the
    // ticket is consumed honestly, without applying the late answer.
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "a cancelled close result must never promote capability"
    );
    assert!(
        core.mint_close().is_ok(),
        "the ticket was still consumed exactly once"
    );
}

#[test]
fn the_watch_slot_is_released_while_the_bounded_stop_is_entered() {
    let core = core(Ownership::Primary);
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    core.set_observer(Some(TestObserver::barrier_stop(entered_tx, release_rx)));
    let stopper = {
        let core = Arc::clone(&core);
        thread::spawn(move || core.stop_observer(Duration::from_millis(500)))
    };
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("stop entered its barrier");
    // While the stop is held entered, the slot must already be free.
    let (tx, rx) = channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            let _ = tx.send(core.observer_live());
        });
    }
    let live = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("the slot must release BEFORE the bounded stop completes");
    assert!(!live, "the watch was taken before the bounded stop ran");
    let _ = release_tx.send(());
    stopper.join().expect("the bounded stop ends");
}

#[test]
fn the_close_slot_locks_are_free_when_a_reentrant_waker_wakes() {
    let slot = CloseSlot::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let waker = {
        let slot = Arc::clone(&slot);
        let seen = Arc::clone(&seen);
        Waker::from(Arc::new(ReentrantWaker { slot, seen }))
    };
    slot.set_waker_for_tests(waker);
    slot.post(CloseCheck {
        fact: ProofFact::Proved,
        permit: None,
        origin: CheckOrigin::Current,
    });
    assert_eq!(
        *seen.lock().unwrap(),
        vec![true, true],
        "answer and waker locks must both be free while wake runs"
    );
}

/// A waker that re-enters the slot's own locks from inside `wake`.
struct ReentrantWaker {
    slot: Arc<CloseSlot>,
    seen: Arc<Mutex<Vec<bool>>>,
}

impl std::task::Wake for ReentrantWaker {
    fn wake(self: Arc<Self>) {
        let answer_free = self.slot.answer_try_lock_for_tests().is_some();
        let waker_free = self.slot.waker_try_lock_for_tests();
        self.seen.lock().unwrap().push(answer_free);
        self.seen.lock().unwrap().push(waker_free);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        Self::wake(self.clone());
    }
}

#[test]
fn a_panicking_worker_invalidates_and_reveals_without_a_shell_read() {
    // Started and available, one permit issued, a reveal hook on a
    // channel — then the worker dies mid-proof (injected panic).
    let (_hook, reveals) = reveal_counter();
    let (reveal_tx, reveal_rx) = channel::<()>();
    let hook: LossSink = {
        let reveals = Arc::clone(&reveals);
        let reveal_tx = reveal_tx.clone();
        Arc::new(move || {
            *reveals.lock().unwrap() += 1;
            let _ = reveal_tx.send(());
        })
    };
    let observer = TestObserver::new();
    let mut started_face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        Some(hook),
    );
    let (mut state, mailbox) = harness(Arc::clone(&core));
    state.check(&mut started_face);
    assert_eq!(core.capability(), TrayCapability::Available);
    let permit = proved_permit(&mut state, &mut started_face, &core);
    assert!(core.admits(&permit), "precondition: the permit stands");

    // The REAL serve path, with the NEXT proof panicking and a slow
    // bounded cleanup behind it. The refresh ask drives the worker into
    // that proof through the production queue.
    let cleanup_barrier = Arc::new(Barrier::default());
    let face = DoubleFace {
        observer: Some(Arc::clone(&observer)),
        panic_on_proof_when_empty: true,
        shutdown_barrier: Some(Arc::clone(&cleanup_barrier)),
        ..Default::default()
    };
    let _calls = Arc::clone(&face.calls);
    let (done, done_rx) = channel::<()>();
    let shared = shared_of(&core, &mailbox);
    thread::spawn(move || {
        super::serve(shared, face);
        let _ = done.send(());
    });
    core.request_refresh();
    mailbox.wake(WAKE_CHECK);

    // The recovery demand must arrive AUTONOMOUSLY — no Shell getter ran.
    reveal_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("a dead worker must invalidate and reveal by itself");
    assert!(!core.admits(&permit), "the permit died with the worker");
    assert_ne!(
        core.capability(),
        TrayCapability::Available,
        "the cached capability died with the worker"
    );
    // The slow bounded cleanup is deterministically PARKED behind the
    // barrier the test owns: it cannot have completed before the reveal
    // was observed, and only the test's release lets it finish.
    assert!(
        !cleanup_barrier.released(),
        "the cleanup must still be parked when the reveal is observed"
    );
    assert!(
        done_rx.try_recv().is_err(),
        "serve cannot have returned before the parked cleanup finished"
    );
    cleanup_barrier.release();
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the cleanup finishes bounded after the release");
}

#[test]
fn a_held_connect_never_starts_the_next_operation_after_revocation() {
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    face.connect_barrier = Some(Arc::new(Barrier::default()));
    let barrier = Arc::clone(face.connect_barrier.as_ref().unwrap());
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let calls = Arc::clone(&face.calls);
    let (done, done_rx) = channel::<()>();
    {
        let (mut state, _mailbox) = harness(Arc::clone(&core));
        thread::spawn(move || {
            state.check(&mut face);
            let _ = done.send(());
            drop(face);
        });
    }
    // Wait until the connect is genuinely entered, then revoke mid-hold.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !barrier.entered() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(barrier.entered(), "the connect was entered");
    {
        let mut policy = core.policy_lock();
        policy.set_ownership(Ownership::SecondInstance);
    }
    barrier.release();
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the held check ends bounded");
    assert_eq!(
        calls.lock().unwrap().clone(),
        ["connect"],
        "revocation during a held connect must not start the next operation"
    );
    assert!(
        !core.is_active(),
        "a revoked controller never marks itself active"
    );
}

#[test]
fn explicit_start_schedules_the_eligible_initial_check() {
    let observer = TestObserver::new();
    let face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    let (progress_tx, progress_rx) = channel();
    *face.progress.lock().unwrap() = Some(progress_tx);
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let mailbox = Arc::new(Mailbox::new());
    let shared = shared_of(&core, &mailbox);
    thread::spawn(move || super::serve(shared, face));
    // No wake, no flag: the start itself must schedule one bounded,
    // eligibility-checked initialization that reaches the spawn.
    progress_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the initial check must run without any external wake");
    core.halt();
    mailbox.wake(WAKE_STOP);
}

#[test]
fn dropping_the_unpolled_close_future_cancels_the_enqueued_request() {
    let controller = LinuxController::new(Ownership::Primary, None, recorded_sink(), None);
    controller.start().expect("started");
    // Spend the attempt so close minting is eligible, on the shared core.
    let _ = controller.shared.core.admit(&PreflightFact::HostReady);
    let future = controller.fresh_close_check(Duration::from_secs(30));
    // Drop BEFORE the first poll: the already-enqueued request must be
    // cancelled by the future's own creation-time guard.
    drop(future);
    let request = controller
        .shared
        .mailbox
        .take_close()
        .expect("the request was enqueued");
    assert!(
        request.slot.is_cancelled(),
        "an unpolled dropped future must cancel its enqueued request"
    );
    controller.stop_request();
}

// ===== NOTE-2296 findings 1–2: real public-future/queue/serve deadline and
// terminal regressions (production bytes unchanged; these drive the actual
// controller future, the production mailbox and the real serve loop). =====

/// A controller whose core has been driven to Available by the SAME
/// worker steps the thread runs; the face is returned for barrier and
/// script control before it moves into the serve thread.
fn started_controller(
    controller: &LinuxController,
    mut face: DoubleFace,
) -> (Arc<TestObserver>, DoubleFace) {
    let observer = TestObserver::new();
    face.observer = Some(Arc::clone(&observer));
    let core = Arc::clone(&controller.shared.core);
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    (observer, face)
}

fn proof_asks(calls: &Arc<Mutex<Vec<&'static str>>>) -> usize {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| **c == "proof")
        .count()
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_close_queued_behind_a_held_update_outlives_its_deadline_and_never_promotes() {
    let controller = LinuxController::new(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    // Started and available; the NEXT update is parked behind a barrier.
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![ProofOutcome::Anchored(ProofFact::Proved)],
        vec![SpawnOutcome::Spawned],
    );
    face.presenting = true;
    face.update_barrier = Some(Arc::new(Barrier::default()));
    let update_barrier = Arc::clone(face.update_barrier.as_ref().unwrap());
    let (observer, face) = started_controller(&controller, face);
    let _ = &observer;
    let calls = Arc::clone(&face.calls);
    assert_eq!(
        controller.cached_capability(),
        TrayCapability::Available,
        "precondition: available"
    );

    // The REAL serve driver over the controller's own shared state.
    let shared = Arc::clone(&controller.shared);
    let serve_face = face;
    thread::spawn(move || super::serve(shared, serve_face));

    // Park the worker INSIDE the held update first (deterministic
    // barrier entry), so the close queued afterwards waits behind it.
    core_deposit(&controller, presentation("held"));
    controller.shared.mailbox.wake(WAKE_UPDATE);
    let entered_at = Instant::now();
    while !update_barrier.entered()
        && Instant::now().duration_since(entered_at) < Duration::from_secs(2)
    {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        update_barrier.entered(),
        "the worker is parked inside the update"
    );

    // The actual PUBLIC close future with a deliberately small budget,
    // now queued BEHIND the parked update through the production
    // mailbox: queue wait + setup + proof all share its one deadline.
    let future = controller.fresh_close_check(Duration::from_millis(150));

    // The caller refuses at the deadline: the ACTUAL public future
    // resolves with the honest timeout and cancels its slot.
    let answer = block_on(future);
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: "the tray check did not finish in its time",
        },
        "the caller refused at its deadline"
    );
    assert!(answer.permit.is_none(), "no permit for a refused caller");

    // Release the held update. The worker finds the request already
    // expired and must refuse it WITHOUT any native proof ask — the
    // stale answer can never restore availability and no permit
    // survives.
    let asks_before = proof_asks(&calls);
    update_barrier.release();
    wait_until(|| controller.cached_capability() != TrayCapability::Available);
    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "the released update must not promote the expired close"
    );
    assert_eq!(
        proof_asks(&calls),
        asks_before,
        "the expired request was refused without any native proof ask"
    );
    assert!(
        controller.shared.core.mint_close().is_ok(),
        "the expired ticket was consumed exactly once"
    );
    controller.stop_request();
}

fn core_deposit(controller: &LinuxController, presentation: Presentation) {
    controller.shared.core.deposit(presentation);
    controller.shared.mailbox.wake(WAKE_UPDATE);
}

#[test]
fn an_expiry_during_proof_refuses_the_late_answer_without_promoting() {
    let controller = LinuxController::new(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    let face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved), // startup refresh
            ProofOutcome::Anchored(ProofFact::Proved), // the parked close proof (stale)
        ],
        vec![SpawnOutcome::Spawned],
    );
    let (observer, mut face) = started_controller(&controller, face);
    let _ = &observer;
    let calls = Arc::clone(&face.calls);
    assert_eq!(
        controller.cached_capability(),
        TrayCapability::Available,
        "precondition: available"
    );

    // The worker's NEXT proof parks on the barrier; the close queued
    // now expires WHILE that proof is in flight.
    let proof_barrier = Arc::new(Barrier::default());
    face.proof_barrier = Some(Arc::clone(&proof_barrier));

    // The REAL serve driver over the controller's own shared state.
    let shared = Arc::clone(&controller.shared);
    let serve_face = face;
    thread::spawn(move || super::serve(shared, serve_face));
    let (ticket, slot) = (
        controller.shared.core.mint_close().expect("minted"),
        CloseSlot::new(),
    );
    let deadline = Instant::now() + Duration::from_millis(150);
    controller
        .shared
        .mailbox
        .offer_close(CloseRequest {
            ticket,
            deadline,
            slot: Arc::clone(&slot),
        })
        .is_none()
        .then_some(())
        .expect("the queue was empty: this request pends");
    controller.shared.mailbox.wake(WAKE_CLOSE);
    let entered_at = Instant::now();
    while !proof_barrier.entered()
        && Instant::now().duration_since(entered_at) < Duration::from_secs(2)
    {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        proof_barrier.entered(),
        "the close proof is parked in flight"
    );

    // The deadline passes while the proof is parked: the worker folds
    // its honest timeout refusal at the exact deadline.
    thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(30));

    // Release the barrier: the stale proof completes, but the expired
    // result must be folded as the honest timeout refusal — never
    // Proved, never a permit.
    proof_barrier.release();
    wait_until(|| controller.cached_capability() != TrayCapability::Available);
    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "a stale proof completing after expiry must never promote"
    );
    let answer = slot.take_answer().expect("the deadline answer was posted");
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: "the tray check did not finish in its time",
        },
        "the expired proof answered the honest timeout words"
    );
    assert!(
        answer.permit.is_none(),
        "an expired proof delivers no permit"
    );
    assert_eq!(
        answer.origin,
        CheckOrigin::Current,
        "the applied negative settlement is this check's own answer, not a replaced one"
    );
    assert!(
        controller.shared.core.mint_close().is_ok(),
        "the expired ticket was consumed exactly once"
    );
    controller.stop_request();
    let _ = calls;
}

#[test]
fn a_new_valid_proof_is_not_damaged_by_an_old_cancellation() {
    let controller = LinuxController::new(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    let face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved), // startup refresh
            ProofOutcome::Anchored(ProofFact::Proved), // the parked OLD close proof
            ProofOutcome::Anchored(ProofFact::Proved), // the NEW close proof
        ],
        vec![SpawnOutcome::Spawned],
    );
    let (observer, mut face) = started_controller(&controller, face);
    let _ = &observer;
    let calls = Arc::clone(&face.calls);
    assert_eq!(
        controller.cached_capability(),
        TrayCapability::Available,
        "precondition: available"
    );

    // The worker's next proof — the OLD close request — parks in flight.
    let proof_barrier = Arc::new(Barrier::default());
    face.proof_barrier = Some(Arc::clone(&proof_barrier));
    let old = controller.fresh_close_check(Duration::from_secs(30));
    let shared = Arc::clone(&controller.shared);
    let serve_face = face;
    thread::spawn(move || super::serve(shared, serve_face));
    let parked_at = Instant::now();
    while proof_asks(&calls) < 2
        && Instant::now().duration_since(parked_at) < Duration::from_secs(2)
    {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(proof_barrier.entered(), "the old proof is parked in flight");

    // While it is parked: the caller cancels the old future AND a newer
    // close request supersedes the old ticket at the policy.
    drop(old); // an unpolled drop cancels the old slot
    let newer = controller.fresh_close_check(Duration::from_secs(30));

    // Release the parked old proof: its late answer must be refused
    // whole (superseded AND cancelled) WITHOUT invalidating the newer
    // era, and the newer request must prove cleanly afterwards.
    proof_barrier.release();
    let newer_answer = block_on(newer);
    assert_eq!(
        newer_answer.fact,
        ProofFact::Proved,
        "the newer close check answered whole"
    );
    assert_eq!(
        newer_answer.origin,
        CheckOrigin::Current,
        "the newer proof's settlement is its own, never the cancelled older ask's"
    );
    let permit = newer_answer
        .permit
        .expect("the newer proof delivered a permit");
    assert_eq!(
        controller.cached_capability(),
        TrayCapability::Available,
        "the newer valid proof stands, undamaged by the old cancellation"
    );
    assert!(controller.admits(&permit), "the newer permit validates");
    controller.stop_request();
    let _ = calls;
}

#[test]
fn the_worker_cell_distinguishes_every_lifecycle_shape() {
    let fresh = WorkerCell::default();
    assert_eq!(fresh.state(), WorkerState::NotStarted);

    let claimed = WorkerCell::default();
    assert!(claimed.claim_start(), "the one start is claimed");
    assert_eq!(claimed.state(), WorkerState::Starting);

    let failed = WorkerCell::default();
    assert!(failed.claim_start());
    failed.record_failed_start();
    assert_eq!(failed.state(), WorkerState::FailedStart);

    // A claimed start whose thread FINISHED without a record is the
    // honest unexpected exit — never read back as never-started.
    let finished = WorkerCell::default();
    assert!(finished.claim_start());
    finished.set_thread(thread::spawn(|| {}));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        finished.state(),
        WorkerState::Ended(super::WorkerTerminal::UnexpectedExit),
        "finished without a record is the honest fallback"
    );

    let recorded = WorkerCell::default();
    assert!(recorded.claim_start());
    recorded.record_terminal(super::WorkerTerminal::Stopped);
    assert_eq!(
        recorded.state(),
        WorkerState::Ended(super::WorkerTerminal::Stopped)
    );

    // A genuinely running thread reads Running, and once it finishes
    // without a record it falls back — deterministically via a channel.
    let live = WorkerCell::default();
    assert!(live.claim_start());
    let (release_tx, release_rx) = channel::<()>();
    live.set_thread(thread::spawn(move || {
        let _ = release_rx.recv();
    }));
    assert_eq!(live.state(), WorkerState::Running);
    let _ = release_tx.send(());
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        live.state(),
        WorkerState::Ended(super::WorkerTerminal::UnexpectedExit),
        "the finished-without-record fallback after a real run"
    );
}

#[test]
fn a_dead_worker_refuses_a_fresh_close_and_invalidates_the_cache() {
    // Drive the controller's own core to Available through the same
    // worker steps, with one issued permit — then the worker dies.
    let controller = LinuxController::new(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = Arc::clone(&controller.shared.core);
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);
    let (ticket, slot) = (core.mint_close().expect("minted"), CloseSlot::new());
    state.prove(
        &mut face,
        ticket,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    let permit = slot
        .take_answer()
        .expect("answered once")
        .permit
        .expect("a proved close check delivers the permit");
    assert!(core.admits(&permit), "precondition: the permit validates");

    // The worker dies (sink-free terminal record, exactly what serve
    // writes on a panic).
    controller
        .shared
        .worker
        .record_terminal(super::WorkerTerminal::UnexpectedExit);

    // PUBLIC cache getter: invalidated without promotion.
    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "the cached capability died with the worker"
    );
    // PUBLIC admits: refused.
    assert!(
        !controller.admits(&permit),
        "no permit outlives a dead worker"
    );
    // PUBLIC fresh close: refused with the worker-gone words, ticket
    // consumed exactly once, no permit.
    let check = block_on(controller.fresh_close_check(Duration::from_secs(1)));
    assert_eq!(
        check.fact,
        ProofFact::Unknown {
            reason: "the tray controller is not running in this session",
        },
        "the fresh close names the dead worker"
    );
    assert!(check.permit.is_none(), "a dead worker delivers no permit");
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the dead worker's refusal is THIS check's settlement, though the policy rejected the ticket whole"
    );
    // A later close check is refused all the same.
    let again = block_on(controller.fresh_close_check(Duration::from_secs(1)));
    assert_eq!(
        again.fact,
        ProofFact::Unknown {
            reason: "the tray controller is not running in this session",
        },
        "every later fresh close stays refused"
    );
    assert!(again.permit.is_none());
    assert_eq!(
        again.origin,
        CheckOrigin::Current,
        "and each later refusal is that later check's current settlement"
    );
    controller.stop_request();
}

#[test]
fn a_close_whose_install_is_held_past_its_deadline_refuses_and_never_promotes() {
    // Started and available; the NEXT monitor install parks until the
    // test releases it — entry is signalled deterministically.
    let controller = LinuxController::new(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        recorded_sink(),
        None,
    );
    let face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved), // startup refresh
            ProofOutcome::Anchored(ProofFact::Proved), // what the stale ask WOULD answer
        ],
        vec![SpawnOutcome::Spawned],
    );
    let (entered_tx, entered_rx) = channel::<()>();
    let (install_release_tx, install_release_rx) = channel::<()>();
    let release_later = install_release_tx.clone();
    let (observer, mut face) = started_controller(&controller, face);
    face.install_signal = Some((entered_tx, Mutex::new(install_release_rx)));
    face.install_release = Some(install_release_tx);
    let _ = &observer;
    let calls = Arc::clone(&face.calls);
    assert_eq!(
        controller.cached_capability(),
        TrayCapability::Available,
        "precondition: available"
    );

    // The REAL serve driver over the controller's own shared state.
    let shared = Arc::clone(&controller.shared);
    let serve_face = face;
    thread::spawn(move || super::serve(shared, serve_face));

    // The actual PUBLIC close future with a small absolute deadline.
    let created = Instant::now();
    let future = controller.fresh_close_check(Duration::from_millis(150));

    // Kill the standing watch so the close's OWN monitor setup runs:
    // its install parks PAST the deadline (held, entry signalled).
    observer.kill();
    let mut entered = false;
    let entered_at = Instant::now();
    while !entered && Instant::now().duration_since(entered_at) < Duration::from_secs(2) {
        if entered_rx.try_recv().is_ok() {
            entered = true;
        } else {
            thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(entered, "the close's own monitor install is held entered");

    // The caller refuses WHILE the install is held: the deadline is
    // already past (the future waits until it, then cancels the slot).
    let answer = block_on(future);
    assert!(
        created.elapsed() >= Duration::from_millis(150),
        "the deadline elapsed"
    );
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: "the tray check did not finish in its time",
        },
        "the caller refused at its deadline while the install was held"
    );
    assert!(answer.permit.is_none(), "no permit for a refused caller");

    // Release the install. The named expectation: the refused request
    // issues ZERO further proof asks; the cache stays not-Available;
    // no permit survives.
    let asks_before = proof_asks(&calls);
    let _ = release_later.send(());
    wait_until(|| controller.shared.worker.state() != WorkerState::Running);
    let asks_after = proof_asks(&calls);
    assert_ne!(
        core_of_controller(&controller).capability(),
        TrayCapability::Available,
        "the cache stays not-available"
    );
    assert_eq!(
        asks_after - asks_before,
        0,
        "a refused request whose setup expired must issue zero further proof asks"
    );
    controller.stop_request();
}

/// The controller's own shared core, for fixture assertions.
fn core_of_controller(controller: &LinuxController) -> &Core {
    &controller.shared.core
}

#[test]
fn a_replaced_queued_request_resolves_superseded() {
    // No worker at all: two PUBLIC close futures race only the mailbox
    // queue, so the older one is replaced while still queued — the
    // controller's own explicit Superseded answer, deterministically.
    let controller = LinuxController::new(Ownership::Primary, None, recorded_sink(), None);
    // Spend the one attempt so close minting is eligible, without any
    // worker sweep (the same setup the unpolled-drop fixture uses).
    let _ = controller.shared.core.admit(&PreflightFact::HostReady);
    let old = controller.fresh_close_check(Duration::from_secs(30));
    let newer = controller.fresh_close_check(Duration::from_secs(30));
    let answer = block_on(old);
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: WORDS_SUPERSEDED,
        },
        "the replaced queued request resolves with the supersession words"
    );
    assert!(answer.permit.is_none(), "a replaced request grants nothing");
    assert_eq!(
        answer.origin,
        CheckOrigin::Superseded,
        "the replaced request's answer carries Superseded provenance"
    );
    drop(newer); // the newer future cancels its own request: no reply
    controller.stop_request();
}

#[test]
fn the_timeout_answer_is_current_and_cancels_its_slot() {
    // The close future itself, at an already-past deadline: the timeout
    // is THIS check's own settlement (Current), and the slot is marked
    // cancelled so a late worker result can never be applied.
    let slot = CloseSlot::new();
    let check = block_on(cancelable_close(
        CancelGuard {
            slot: Arc::clone(&slot),
            defused: false,
        },
        Arc::clone(&slot),
        Instant::now() - Duration::from_millis(1),
    ));
    assert_eq!(
        check.fact,
        ProofFact::Unknown {
            reason: "the tray check did not finish in its time",
        },
        "the deadline names the honest timeout words"
    );
    assert!(check.permit.is_none(), "a timeout delivers no permit");
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "a timeout is this check's own settlement, not a caller cancellation"
    );
    assert!(
        slot.is_cancelled(),
        "the timeout cancels the slot before returning"
    );
    assert!(
        slot.take_answer().is_none(),
        "no fabricated reply is posted for the timeout"
    );
}

#[test]
fn a_rejected_proof_settles_superseded_without_permit() {
    // The worker proves a ticket the policy has already replaced: the
    // late Proved outcome is rejected whole, settles the slot with NO
    // permit, and its provenance names Superseded.
    let mut face = DoubleFace::scripted(
        Some(TestObserver::new()),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved), // what the stale ask WOULD answer
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);
    // The stale refresh ticket is superseded by the fresh close mint.
    let (stale, slot) = {
        let mut policy = core.policy_lock();
        policy.refresh_requested();
        let stale = policy.take_refresh().expect("the coalesced refresh mints");
        let _fresh = policy
            .close_check_requested()
            .expect("the close check supersedes it");
        (stale, CloseSlot::new())
    };
    state.prove(
        &mut face,
        stale,
        Some(Arc::clone(&slot)),
        super::PROBE_TIMEOUT,
    );
    let check = slot.take_answer().expect("the rejected answer was posted");
    assert_eq!(
        check.fact,
        ProofFact::Proved,
        "the folded answer carries what the face observed"
    );
    assert!(
        check.permit.is_none(),
        "a rejected late proof delivers no permit"
    );
    assert_eq!(
        check.origin,
        CheckOrigin::Superseded,
        "the whole-rejected settlement names Superseded provenance"
    );
    assert_eq!(
        core.capability(),
        TrayCapability::Available,
        "a superseded answer changes nothing, even proved"
    );
}

#[test]
fn the_terminal_settlement_of_a_pending_close_is_current() {
    // A pending close ask left queued behind the stop: serve's terminal
    // sweep settles it with the honest timeout words and Current
    // provenance, after the era already moved.
    let face = DoubleFace::default();
    let calls = Arc::clone(&face.calls);
    let core = core(Ownership::Primary);
    let mailbox = Arc::new(Mailbox::new());
    let _ = core.admit(&PreflightFact::HostReady); // the attempt spent: minting eligible
    let (ticket, slot) = (core.mint_close().expect("minted"), CloseSlot::new());
    mailbox
        .offer_close(CloseRequest {
            ticket,
            deadline: Instant::now() + Duration::from_secs(30),
            slot: Arc::clone(&slot),
        })
        .is_none()
        .then_some(())
        .expect("the queue was empty: this request pends");
    core.halt(); // the worker exits at its first gate, serving nothing
    let shared = shared_of(&core, &mailbox);
    let (done, done_rx) = channel::<()>();
    thread::spawn(move || {
        super::serve(shared, face);
        let _ = done.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the worker ends bounded");
    let check = slot.take_answer().expect("the pending ask was settled");
    assert_eq!(
        check.fact,
        ProofFact::Unknown {
            reason: "the tray check did not finish in its time",
        },
        "the terminal sweep settles with the honest timeout words"
    );
    assert!(
        check.permit.is_none(),
        "a terminal settlement grants nothing"
    );
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the terminal sweep's answer is the pending ask's own settlement"
    );
    assert_eq!(
        *calls.lock().unwrap(),
        ["shutdown"],
        "only the bounded cleanup ran: no proof ask, no respawn"
    );
}

#[test]
fn watcher_replacement_item_missing_reproofs_bounded_without_respawn() {
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::ItemMissing),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);
    assert_eq!(face.count("spawn"), 1);

    let sink = face.installed_sink();
    sink(MonitorEvent::WatcherReplaced {
        old: owner(":1.1"),
        new: owner(":1.2"),
    });
    // First proof races ahead of ksni's silent re-register -> ItemMissing.
    state.check(&mut face);
    assert_ne!(core.capability(), TrayCapability::Available);
    assert!(matches!(state.reproof_retry, Some((Some(_), 1))));
    // Force due to avoid sleeping in the unit test.
    state.reproof_retry = Some((Some(Instant::now() - Duration::from_millis(1)), 1));
    state.observe(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);
    assert_eq!(state.reproof_retry, None);
    assert_eq!(face.count("spawn"), 1, "re-proof must never respawn ksni");
}

#[test]
fn repeated_item_missing_stops_retrying_at_reproof_max_rounds() {
    let observer = TestObserver::new();
    let mut proofs = vec![ProofOutcome::Anchored(ProofFact::Proved)];
    proofs.extend(
        (0..=REPROOF_MAX_ROUNDS + 2).map(|_| ProofOutcome::Anchored(ProofFact::ItemMissing)),
    );
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        proofs,
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        None,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    assert_eq!(core.capability(), TrayCapability::Available);

    let sink = face.installed_sink();
    sink(MonitorEvent::WatcherReplaced {
        old: owner(":1.1"),
        new: owner(":1.2"),
    });
    state.check(&mut face);
    for round in 1..REPROOF_MAX_ROUNDS {
        assert!(matches!(state.reproof_retry, Some((Some(_), r)) if r == round));
        state.reproof_retry = Some((Some(Instant::now() - Duration::from_millis(1)), round));
        state.observe(&mut face);
    }
    assert!(matches!(
        state.reproof_retry,
        Some((Some(_), REPROOF_MAX_ROUNDS))
    ));
    state.reproof_retry = Some((
        Some(Instant::now() - Duration::from_millis(1)),
        REPROOF_MAX_ROUNDS,
    ));
    state.observe(&mut face);
    assert_eq!(state.reproof_retry, Some((None, REPROOF_MAX_ROUNDS)));
    let proofs_before = face.count("proof");
    state.observe(&mut face);
    assert_eq!(
        face.count("proof"),
        proofs_before,
        "no further proof once the retry budget is spent"
    );
}

#[test]
fn no_watcher_no_host_and_item_moved_arm_no_reproof_retry() {
    for outcome in [
        ProofOutcome::Anchored(ProofFact::NoWatcher),
        ProofOutcome::Anchored(ProofFact::NoHost),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: super::WORDS_ITEM_MOVED,
        }),
    ] {
        let observer = TestObserver::new();
        let mut face = DoubleFace::scripted(
            Some(Arc::clone(&observer)),
            vec![ProofOutcome::Anchored(ProofFact::Proved), outcome.clone()],
            vec![SpawnOutcome::Spawned],
        );
        let core = core_with(
            Ownership::Primary,
            Some(presentation("1 approval pending")),
            None,
        );
        let (mut state, _mailbox) = harness(Arc::clone(&core));
        state.check(&mut face);
        let sink = face.installed_sink();
        sink(MonitorEvent::WatcherReplaced {
            old: owner(":1.1"),
            new: owner(":1.2"),
        });
        state.check(&mut face);
        assert_eq!(
            state.reproof_retry, None,
            "terminal/non-transient verdict {outcome:?} must not arm reproof_retry"
        );
    }
}

#[path = "linux_observer_tests.rs"]
mod observer_tests;
