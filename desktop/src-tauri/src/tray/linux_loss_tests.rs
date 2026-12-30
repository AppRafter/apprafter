// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The producer-to-close-leaf routing proofs (WI-948, M2 R1-R3): every
//! genuine native producer — a background accepted non-Proved proof at
//! the prove site (slot in hand), watcher demands, the ksni loss
//! forward, a failed update, an ownership loss, the latched stop, the
//! latched worker terminal and a post-publication failed start — drives
//! the construction-time external hook bound here to a GENUINE
//! [`CloseCore`], whose current pipeline really dies and really reopens.
//! The current close request's own negative keeps its `Current`
//! provenance and never self-invalidates; a rejected stale answer and a
//! cancelled slot route nothing; proven positives route nothing. The
//! terminal/stop latches fire exactly once under races, repeated
//! getters mint nothing, a reentrant hook cannot deadlock (no guard is
//! held across the callback) and a panicking hook cannot suppress the
//! required native cleanup. Every potentially blocking fixture is
//! bounded by an explicit outer deadline so a lock regression fails
//! instead of hanging forever.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Barrier, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use apprafter_desktop_ipc::TrayCapability;
use zbus::names::{OwnedUniqueName, UniqueName};

use super::{
    CloseSlot, Core, Face, LinuxController, Mailbox, Observer, Shared, WorkerCell, WorkerState,
    WorkerTerminal, PROBE_TIMEOUT,
};
use crate::tray::close_core::policy::AskOutcome;
use crate::tray::close_core::CloseCore;
use crate::tray::contract::{ActionSink, LockMenu, LossSink, Presentation};
use crate::tray::icon::{self, BaseImage};
use crate::tray::linux_worker::{serve, RunState};
use crate::tray::model::{Badge, TrayView};
use crate::tray::monitor::{EventSink, MonitorEvent};
use crate::tray::native_io::{ProofOutcome, ShutdownOutcome, SpawnOutcome, UpdateOutcome};
use crate::tray::policy::{Ownership, PreflightFact, ProofFact};
use crate::tray::policy_seam::{CheckOrigin, NativeSeam};

/// A comfortably-far close-ask budget: no fixture races a deadline.
const ASK_BUDGET: Duration = Duration::from_secs(120);

/// Statically valid unique name, for pure fixture inputs.
fn owner(name: &str) -> OwnedUniqueName {
    UniqueName::try_from(name)
        .unwrap_or_else(|_| panic!("fixture unique name {name:?} must be valid"))
        .into()
}

/// A minimal owned presentation over one rendered pixel emblem.
fn presentation(title: &str) -> Presentation {
    let base = BaseImage::new(1, 1, &[10, 20, 30, 40])
        .unwrap_or_else(|_| panic!("the fixture emblem must validate"));
    let icons = Arc::new(icon::render(&base, &Badge::default()));
    let view = TrayView {
        title: title.to_string(),
        status_line: "1 approval pending".into(),
        tooltip_body: vec![],
        badge: Default::default(),
    };
    Presentation::new(view, icons, LockMenu::Eligible)
}

fn recorded_sink() -> ActionSink {
    Arc::new(|_| {})
}

/// The watch double: live until killed, recording its bounded stops.
struct FlipObserver {
    live: AtomicBool,
}

impl FlipObserver {
    fn alive() -> Arc<Self> {
        Arc::new(Self {
            live: AtomicBool::new(true),
        })
    }

    fn dead() -> Arc<Self> {
        Arc::new(Self {
            live: AtomicBool::new(false),
        })
    }

    fn kill(&self) {
        self.live.store(false, Ordering::SeqCst);
    }
}

impl Observer for FlipObserver {
    fn observation_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    fn stop(self: Arc<Self>, _bound: Duration) {
        self.live.store(false, Ordering::SeqCst);
    }
}

/// The close-admission probe: the construction-time hook IS bound to a
/// genuine [`CloseCore`] — every delivery really calls
/// [`CloseCore::invalidate_external`] on it; the hit count and the
/// recorded leaf outcomes are evidence about that call, never a
/// substitute for the binding.
struct LossProbe {
    close: Arc<CloseCore>,
    hits: AtomicUsize,
    routed: Mutex<Vec<bool>>,
}

impl LossProbe {
    /// The WI-953 correction of the original rig's invalid assumption: a
    /// BARE [`CloseCore::new`] admits no close ask at all —
    /// `begin_close_ask` reads the leaf's own readiness fact and a cold
    /// core latches the quit path instead of opening a pipeline (the
    /// shell's own cold leaf answers no readiness either). The probe's
    /// consumer is therefore minted and readied through the REAL
    /// registration transitions, exactly like production's bound leaf;
    /// a routed loss then keeps the core open (`invalidate_current`
    /// never touches the registration), so a later ask reopens
    /// admission.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            close: CloseCore::ready_fixture(),
            hits: AtomicUsize::new(0),
            routed: Mutex::new(Vec::new()),
        })
    }

    /// The one delivery: the genuine leaf invalidation, recorded.
    fn record(&self) -> bool {
        let routed = self.close.invalidate_external();
        self.hits.fetch_add(1, Ordering::SeqCst);
        self.routed.lock().unwrap().push(routed);
        routed
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn routed(&self) -> Vec<bool> {
        self.routed.lock().unwrap().clone()
    }

    /// Opens one genuine close pipeline on the bound leaf, so a routing
    /// assertion can distinguish a genuine invalidation from a no-op.
    fn open_pipeline(&self) {
        assert!(
            matches!(
                self.close.begin_close_ask(ASK_BUDGET, Instant::now()),
                AskOutcome::Asked { .. }
            ),
            "the probe's close core admits a pipeline"
        );
    }

    /// After a routed loss, admission must have reopened.
    fn assert_reopened(&self) {
        assert!(
            matches!(
                self.close.begin_close_ask(ASK_BUDGET, Instant::now()),
                AskOutcome::Asked { .. }
            ),
            "the close core reopened after the routed loss"
        );
    }
}

/// The scripted face: every ask immediate, proofs queued, one observer.
struct ScriptFace {
    proofs: Mutex<VecDeque<ProofOutcome>>,
    updates: Mutex<VecDeque<UpdateOutcome>>,
    spawn_outcome: SpawnOutcome,
    install_failure: Option<&'static str>,
    presenting: bool,
    observer: Arc<FlipObserver>,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl ScriptFace {
    fn new(proofs: Vec<ProofOutcome>) -> Self {
        Self {
            proofs: Mutex::new(VecDeque::from(proofs)),
            updates: Mutex::new(VecDeque::new()),
            spawn_outcome: SpawnOutcome::Spawned,
            install_failure: None,
            presenting: false,
            observer: FlipObserver::alive(),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[allow(dead_code)]
    fn script_proofs(&self, more: &[ProofOutcome]) {
        self.proofs.lock().unwrap().extend(more.iter().cloned());
    }

    fn script_updates(&self, more: &[UpdateOutcome]) {
        self.updates.lock().unwrap().extend(more.iter().cloned());
    }

    #[allow(dead_code)]
    fn count(&self, call: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| **seen == call)
            .count()
    }

    fn next_proof(&self) -> ProofOutcome {
        self.proofs
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(ProofOutcome::Anchored(ProofFact::Unknown {
                reason: "the fixture script ran out of proofs",
            }))
    }
}

impl Face for ScriptFace {
    fn presenting(&self) -> bool {
        self.presenting
    }

    async fn connect(&mut self, _budget: Duration) -> bool {
        true
    }

    fn install_observer(&mut self, _sink: EventSink) -> Result<Arc<dyn Observer>, &'static str> {
        self.calls.lock().unwrap().push("install");
        if let Some(reason) = self.install_failure {
            return Err(reason);
        }
        Ok(Arc::clone(&self.observer) as Arc<dyn Observer>)
    }

    async fn preflight(&mut self, _budget: Duration) -> PreflightFact {
        PreflightFact::HostReady
    }

    async fn own_item_proof(&mut self, _budget: Duration) -> ProofOutcome {
        self.calls.lock().unwrap().push("proof");
        self.next_proof()
    }

    async fn spawn(
        &mut self,
        _presentation: Presentation,
        _sink: ActionSink,
        _on_loss: Option<LossSink>,
        _budget: Duration,
    ) -> SpawnOutcome {
        self.calls.lock().unwrap().push("spawn");
        self.spawn_outcome
    }

    async fn update(&self, _presentation: Presentation, _budget: Duration) -> UpdateOutcome {
        self.calls.lock().unwrap().push("update");
        self.updates
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(UpdateOutcome::Acked)
    }

    async fn shutdown(&mut self, _budget: Duration) -> ShutdownOutcome {
        self.calls.lock().unwrap().push("shutdown");
        ShutdownOutcome::NotRunning
    }
}

/// The controller under test, with its hook genuinely bound to the
/// probe's own close core.
fn probed_controller(initial: Option<Presentation>) -> (Arc<LinuxController>, Arc<LossProbe>) {
    let probe = LossProbe::new();
    let sink: LossSink = {
        let probe = Arc::clone(&probe);
        Arc::new(move || {
            probe.record();
        })
    };
    let controller = LinuxController::new_with_external_loss(
        Ownership::Primary,
        initial,
        recorded_sink(),
        None,
        Some(sink),
    );
    (controller, probe)
}

/// The worker-state harness over the controller's own shared core.
fn state_of(controller: &Arc<LinuxController>) -> RunState {
    RunState {
        core: Arc::clone(&controller.shared.core),
        mailbox: Arc::clone(&controller.shared.mailbox),
        retry: None,
        reproof_retry: None,
        initialized: false,
    }
}

/// Drives the real startup: connect, watch install, the one spawn and
/// the fresh proof — the controller becomes available.
fn make_available(controller: &Arc<LinuxController>, face: &mut ScriptFace, state: &mut RunState) {
    face.spawn_outcome = SpawnOutcome::Spawned;
    state.check(face);
    assert_eq!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "precondition: the fixture controller is available"
    );
}

#[test]
fn accepted_background_unknown_routes_the_close_admission_once() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: "the background watcher went silent",
        }),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);

    // A genuine current pipeline on the bound close core.
    probe.open_pipeline();

    // The background refresh prove: an accepted Unknown with NO close
    // slot — the routing producer with the slot in hand.
    controller.shared.core.request_refresh();
    let ticket = controller
        .shared
        .core
        .take_refresh_ticket()
        .expect("the eligible lifecycle mints the refresh ticket");
    state.prove(&mut face, ticket, None, PROBE_TIMEOUT);

    assert_eq!(
        probe.hits(),
        1,
        "the background loss routes the close admission exactly once"
    );
    assert_eq!(
        probe.routed(),
        vec![true],
        "the current pipeline was genuinely invalidated"
    );
    assert_eq!(
        controller.shared.core.capability(),
        TrayCapability::Unknown {
            reason: Some("the background watcher went silent".into()),
        },
        "the cache says the honest unknown words"
    );

    // Admission reopens on the bound leaf after the routed loss.
    probe.assert_reopened();

    // No getter echo: the availability getter mints no new loss.
    let _ = controller.cached_capability();
    assert_eq!(probe.hits(), 1, "repeated getters mint nothing");
}

#[test]
fn current_close_unknown_is_its_own_refusal_and_never_self_invalidates() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: "the close's own check timed out",
        }),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);
    probe.open_pipeline();

    // The CURRENT close request: the slot is in hand, the answer is
    // that request's own settlement.
    let ticket = controller
        .shared
        .core
        .mint_close()
        .expect("the eligible lifecycle mints the close ticket");
    let slot = CloseSlot::new();
    state.prove(&mut face, ticket, Some(Arc::clone(&slot)), PROBE_TIMEOUT);

    let answer = slot
        .take_answer()
        .expect("the current close's own answer was posted");
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: "the close's own check timed out",
        },
        "the current close keeps its own observed negative"
    );
    assert!(answer.permit.is_none(), "a negative settles no permit");
    assert_eq!(
        answer.origin,
        CheckOrigin::Current,
        "the negative is this check's own Current settlement"
    );
    assert_eq!(
        probe.hits(),
        0,
        "the current close never self-invalidates its pipeline"
    );

    // The pipeline genuinely survived its own refusal.
    assert!(
        probe.close.invalidate_external(),
        "the current pipeline was still current after its own negative"
    );
    assert_eq!(
        probe.hits(),
        0,
        "the fixture's own probe is not a hook fire"
    );
}

#[test]
fn rejected_stale_background_unknown_routes_nothing() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: "a stale answer the policy rejects",
        }),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);

    // The ticket is minted BEFORE the era moves.
    controller.shared.core.request_refresh();
    let ticket = controller
        .shared
        .core
        .take_refresh_ticket()
        .expect("the eligible lifecycle mints the refresh ticket");
    // A genuine prior loss moved the era: the ticket is now stale.
    controller.shared.core.invalidate();

    state.prove(&mut face, ticket, None, PROBE_TIMEOUT);
    assert_eq!(
        probe.hits(),
        0,
        "a rejected (era-moved) background answer routes nothing"
    );
    assert_ne!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the era stays honestly moved"
    );
}

#[test]
fn a_cancelled_slot_is_never_background() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: "an answer for a cancelled slot",
        }),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);

    let ticket = controller
        .shared
        .core
        .mint_close()
        .expect("the eligible lifecycle mints the close ticket");
    let slot = CloseSlot::new();
    slot.cancel();

    state.prove(&mut face, ticket, Some(Arc::clone(&slot)), PROBE_TIMEOUT);
    assert_eq!(
        probe.hits(),
        0,
        "slot presence is the discriminant: a cancelled slot never becomes background"
    );
    assert!(
        slot.take_answer().is_none(),
        "no reply is fabricated for cancellation"
    );
    assert_ne!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the honest refusal was still applied fail-closed"
    );
}

#[test]
fn a_proved_background_routes_nothing() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Proved),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);
    probe.open_pipeline();

    controller.shared.core.request_refresh();
    let ticket = controller
        .shared
        .core
        .take_refresh_ticket()
        .expect("the eligible lifecycle mints the refresh ticket");
    state.prove(&mut face, ticket, None, PROBE_TIMEOUT);

    assert_eq!(probe.hits(), 0, "a proved answer is no loss");
    assert_eq!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the proof stands"
    );
    assert!(
        probe.close.invalidate_external(),
        "the current pipeline survived the positive proof"
    );
}

#[test]
fn observer_install_failure_on_a_background_refresh_routes_the_close_admission_once() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: "the watch install failed",
        }),
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);
    probe.open_pipeline();

    // Remove the standing watch WITHOUT killing it (an EMPTY slot, not a
    // dead watch): the next ensure_observer hits ONLY the install
    // failure, so the routed loss comes from the prove producer's
    // accepted Unknown — exactly once, no dead-watch double fire.
    controller.shared.core.set_observer(None);
    face.install_failure = Some("the watch install failed");

    controller.shared.core.request_refresh();
    let ticket = controller
        .shared
        .core
        .take_refresh_ticket()
        .expect("the eligible lifecycle mints the refresh ticket");
    state.prove(&mut face, ticket, None, PROBE_TIMEOUT);

    assert_eq!(
        probe.hits(),
        1,
        "the early-refusal accepted background Unknown routes the close admission once"
    );
    assert_eq!(
        probe.routed(),
        vec![true],
        "the current pipeline was genuinely invalidated"
    );
    assert_ne!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the fail-closed answer stands"
    );
    probe.assert_reopened();
}

#[test]
fn unguarded_fallback_on_a_background_refresh_routes_when_accepted() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Proved), // never asked: the gate refuses first
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);
    probe.open_pipeline();

    controller.shared.core.request_refresh();
    let ticket = controller
        .shared
        .core
        .take_refresh_ticket()
        .expect("the eligible lifecycle mints the refresh ticket");
    // A plain halt — NOT the terminal policy stop: the policy stays
    // eligible with the era intact, so the gate-fail fallback's Unknown
    // is ACCEPTED and the universal route applies.
    controller.shared.core.halt();

    state.prove(&mut face, ticket, None, PROBE_TIMEOUT);
    assert_eq!(
        probe.hits(),
        1,
        "the accepted gate-fail fallback routes the close admission once"
    );
    assert_eq!(probe.routed(), vec![true]);
    assert_ne!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the fallback's era move stands"
    );
    probe.assert_reopened();
}

#[test]
fn a_current_close_gate_fallback_is_its_own_current_settlement() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![
        ProofOutcome::Anchored(ProofFact::Proved),
        ProofOutcome::Anchored(ProofFact::Proved), // never asked
    ]);
    let mut state = state_of(&controller);
    make_available(&controller, &mut face, &mut state);
    probe.open_pipeline();

    let ticket = controller
        .shared
        .core
        .mint_close()
        .expect("the eligible lifecycle mints the close ticket");
    let slot = CloseSlot::new();
    controller.shared.core.halt();

    state.prove(&mut face, ticket, Some(Arc::clone(&slot)), PROBE_TIMEOUT);

    let answer = slot
        .take_answer()
        .expect("the current close's gate-fail answer was posted");
    assert_eq!(
        answer.fact,
        ProofFact::Unknown {
            reason: "the tray was stopped",
        },
        "the fallback names the gate's own words"
    );
    assert!(answer.permit.is_none(), "the fallback grants no permit");
    assert_eq!(
        answer.origin,
        CheckOrigin::Current,
        "the fallback answer is THIS check's own Current settlement"
    );
    assert_eq!(
        probe.hits(),
        0,
        "a present slot is never background, even in the early-refusal arms"
    );
    assert!(
        probe.close.invalidate_external(),
        "the current pipeline survived its own gate-fail refusal"
    );
}

#[test]
fn worker_terminal_routes_once_and_repeated_getters_mint_nothing() {
    let (controller, probe) = probed_controller(None);
    probe.open_pipeline();

    // The worker's own terminal record (exactly what serve writes).
    controller
        .shared
        .worker
        .record_terminal(WorkerTerminal::UnexpectedExit);

    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "the dead worker's availability died at the first getter"
    );
    assert_eq!(probe.hits(), 1, "the terminal discovery routes once");
    assert_eq!(
        probe.routed(),
        vec![true],
        "the current pipeline was genuinely invalidated"
    );

    // Repeated getters observe the recorded terminal state.
    let _ = controller.cached_capability();
    let _ = controller.worker_state();
    assert_eq!(probe.hits(), 1, "later getters mint nothing");

    // And the bound leaf reopened.
    probe.assert_reopened();
}

#[test]
fn stop_and_worker_terminal_are_separate_once_producers() {
    let (controller, probe) = probed_controller(None);

    controller.stop_request();
    assert_eq!(probe.hits(), 1, "the stop producer routes once");
    controller.stop_request();
    assert_eq!(probe.hits(), 1, "a repeated stop request is latched");

    // The worker's own terminal exit — reached here through the halted
    // run — is a SECOND genuine producer, latched once itself.
    let face = ScriptFace::new(vec![]);
    let calls = Arc::clone(&face.calls);
    serve(Arc::clone(&controller.shared), face);
    assert_eq!(
        controller.worker_state(),
        WorkerState::Ended(WorkerTerminal::Stopped),
        "the worker's terminal record stands"
    );
    assert_eq!(
        calls.lock().unwrap().last(),
        Some(&"shutdown"),
        "the bounded cleanup still ran"
    );
    assert_eq!(
        probe.hits(),
        2,
        "the worker terminal is a distinct producer, routed once itself"
    );
}

#[test]
fn failed_start_records_invalidates_and_routes_once_without_a_worker() {
    let (controller, probe) = probed_controller(None);
    probe.open_pipeline();

    assert!(
        controller.shared.worker.claim_start(),
        "the one start is claimed"
    );
    // The post-publication failed-start producer — the exact path
    // start() takes when the thread cannot spawn.
    controller.record_failed_start();

    assert_eq!(
        controller.worker_state(),
        WorkerState::FailedStart,
        "the failed-start state is honestly recorded"
    );
    assert_eq!(probe.hits(), 1, "the failed start routes the loss once");
    assert_eq!(probe.routed(), vec![true]);
    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "native availability was invalidated with the loss"
    );

    // The latch holds: a repeated producer call mints nothing, and the
    // one start stays spent — no respawn, no worker execution.
    controller.record_failed_start();
    assert_eq!(probe.hits(), 1, "the failed start is latched once");
    assert_eq!(controller.worker_state(), WorkerState::FailedStart);
    probe.assert_reopened();
}

#[test]
fn a_reentrant_hook_returns_without_deadlock() {
    let probe = LossProbe::new();
    let core_slot: Arc<OnceLock<Arc<Core>>> = Arc::new(OnceLock::new());
    let hook: LossSink = {
        let probe = Arc::clone(&probe);
        let slot = Arc::clone(&core_slot);
        Arc::new(move || {
            probe.record();
            // The reentrant liveness work: only honest if NO producer
            // guard is held across the callback.
            if let Some(core) = slot.get() {
                core.guard_tick();
            }
        })
    };
    let core = Arc::new(Core::new_with_external_loss(
        Ownership::Primary,
        None,
        recorded_sink(),
        None,
        Some(hook),
    ));
    if core_slot.set(Arc::clone(&core)).is_err() {
        panic!("the core is published once");
    }
    let controller = LinuxController {
        shared: Arc::new(Shared {
            core,
            mailbox: Arc::new(Mailbox::new()),
            worker: WorkerCell::default(),
        }),
    };

    controller
        .shared
        .core
        .set_observer(Some(FlipObserver::dead()));

    // Bounded: a guard-held-callback regression hangs and fails here.
    let (done, done_rx) = channel();
    let shared = Arc::clone(&controller.shared);
    thread::spawn(move || {
        shared.core.guard_tick();
        let _ = done.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the reentrant hook returned: no guard is held across the callback");
    assert_eq!(
        probe.hits(),
        1,
        "one dead watch, one routed loss, the reentrant sweep mints nothing"
    );
}

#[test]
fn a_panicking_hook_never_suppresses_the_required_cleanup() {
    let probe = LossProbe::new();
    let sink: LossSink = {
        let probe = Arc::clone(&probe);
        Arc::new(move || {
            probe.record();
            panic!("the external hook panicked");
        })
    };
    let controller = LinuxController::new_with_external_loss(
        Ownership::Primary,
        None,
        recorded_sink(),
        None,
        Some(sink),
    );
    controller
        .shared
        .worker
        .record_terminal(WorkerTerminal::UnexpectedExit);

    // The stop producer: its hook panic is caught.
    controller.stop_request();

    // The worker's terminal producer: its hook panic is caught too, and
    // the required native cleanup still runs.
    let face = ScriptFace::new(vec![]);
    let calls = Arc::clone(&face.calls);
    serve(Arc::clone(&controller.shared), face);

    assert_eq!(
        controller.worker_state(),
        WorkerState::Ended(WorkerTerminal::Stopped),
        "the terminal record stands despite the panicking hook"
    );
    assert_eq!(face_count(&calls, "shutdown"), 1, "the cleanup still ran");
    assert_eq!(
        probe.hits(),
        2,
        "each producer routed exactly once, every panic caught"
    );
    assert_ne!(
        controller.cached_capability(),
        TrayCapability::Available,
        "the availability stayed honestly invalidated"
    );
    assert_eq!(probe.hits(), 2, "the latched getter mints nothing");
}

fn face_count(calls: &Mutex<Vec<&'static str>>, name: &str) -> usize {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|seen| **seen == name)
        .count()
}

#[test]
fn a_dead_observer_replacement_routes_once_and_survives_the_old_watch() {
    let (controller, probe) = probed_controller(None);
    let core = Arc::clone(&controller.shared.core);

    core.set_observer(Some(FlipObserver::dead()));
    core.guard_tick();
    assert_eq!(probe.hits(), 1, "the genuine silent death routes once");
    assert!(
        !core.observer_live(),
        "the dead watch was taken by identity"
    );

    let replacement = FlipObserver::alive();
    let typed: Arc<FlipObserver> = Arc::clone(&replacement);
    let installed: Arc<dyn Observer> = typed;
    core.set_observer(Some(installed));
    core.guard_tick();
    assert_eq!(probe.hits(), 1, "a live replacement routes nothing");
    assert!(
        core.observer_live(),
        "the replacement is still installed: the old observer never erased it"
    );

    replacement.kill();
    core.guard_tick();
    assert_eq!(probe.hits(), 2, "the replacement's own death routes once");
    assert!(
        !core.observer_installed_and_dead(),
        "the replacement was taken; nothing dead remains installed"
    );
}

#[test]
fn stop_and_terminal_discoveries_race_to_exactly_one_route_each() {
    let (controller, probe) = probed_controller(None);
    controller
        .shared
        .worker
        .record_terminal(WorkerTerminal::UnexpectedExit);

    let gate = Arc::new(Barrier::new(4));
    let mut racers = Vec::new();
    for _ in 0..2 {
        let gate = Arc::clone(&gate);
        let controller = Arc::clone(&controller);
        racers.push(thread::spawn(move || {
            gate.wait();
            controller.stop_request();
        }));
    }
    for _ in 0..2 {
        let gate = Arc::clone(&gate);
        let controller = Arc::clone(&controller);
        racers.push(thread::spawn(move || {
            gate.wait();
            let _ = controller.cached_capability();
        }));
    }
    for racer in racers {
        racer.join().expect("the racer finished");
    }

    assert_eq!(
        probe.hits(),
        2,
        "the stop latch and the terminal latch each fired exactly once"
    );
}

#[test]
fn an_ownership_loss_routes_the_close_admission_once() {
    let (controller, probe) = probed_controller(None);
    probe.open_pipeline();

    controller.set_ownership(Ownership::SecondInstance);
    assert_eq!(probe.hits(), 1, "a genuine ownership loss routes once");
    assert_eq!(
        probe.routed(),
        vec![true],
        "the current pipeline was genuinely invalidated"
    );

    controller.set_ownership(Ownership::SecondInstance);
    assert_eq!(probe.hits(), 1, "no ownership change, no route");
    controller.set_ownership(Ownership::PrimaryPending);
    assert_eq!(probe.hits(), 1, "a non-Primary change is not a loss");
    controller.set_ownership(Ownership::Primary);
    assert_eq!(probe.hits(), 1, "a grant is not a loss");

    probe.assert_reopened();
}

#[test]
fn loss_forward_and_a_failed_update_route_the_close_admission() {
    let (controller, probe) = probed_controller(Some(presentation("1 approval pending")));
    let mut face = ScriptFace::new(vec![]);
    face.presenting = true;
    let mut state = state_of(&controller);

    // The ksni face's real loss callback.
    probe.open_pipeline();
    let on_loss = state.loss_forward();
    on_loss();
    assert_eq!(probe.hits(), 1, "the ksni loss routes once");
    assert_eq!(probe.routed(), vec![true]);

    // The failed coalesced update: a genuine loss producer.
    controller
        .shared
        .core
        .deposit(presentation("2 approvals pending"));
    face.script_updates(&[UpdateOutcome::Uncertain]);
    state.update_face(&mut face);
    assert_eq!(
        probe.hits(),
        2,
        "the failed update routes the close admission once itself"
    );
    assert_ne!(
        controller.shared.core.capability(),
        TrayCapability::Available,
        "the failed update stays fail-closed"
    );
}

#[test]
fn watcher_demands_route_the_close_admission_at_receipt() {
    let (controller, probe) = probed_controller(None);
    probe.open_pipeline();
    let state = state_of(&controller);

    let sink = state.watch_sink();
    sink(MonitorEvent::WatcherGone);
    assert_eq!(probe.hits(), 1, "InvalidateAndRecheck routes at receipt");
    assert_eq!(probe.routed(), vec![true]);

    sink(MonitorEvent::WatcherReplaced {
        old: owner(":1.5"),
        new: owner(":1.6"),
    });
    assert_eq!(
        probe.hits(),
        2,
        "InvalidateAndRestartMonitor routes at receipt"
    );

    // The restart demand cleared the watch slot; a plain recheck mints
    // nothing by itself.
    sink(MonitorEvent::HostRegistered);
    assert_eq!(probe.hits(), 2, "a plain recheck is no loss");

    probe.assert_reopened();
}
