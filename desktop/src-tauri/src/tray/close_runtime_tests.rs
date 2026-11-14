// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Owned integration fixtures for the close coordinator runtime
//! (WI-950): every fixture drives the REAL serialized executor over the
//! REAL [`CloseCore`] policy and a REAL owned [`SettingsStore`], with a
//! scripted effects adapter (gated proof futures, a gated blocking
//! acknowledgement, a recorded dispatch, a scripted seam) and one
//! injected monotonic clock. No desktop app, bus, store of the user,
//! authentication, host resource or network is ever touched; every
//! wait is bounded (a timeout is an observed failure, never a pass),
//! and the fake clock's tests wake the SAME clock — the real park is
//! never a second clock authority.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;

use apprafter_desktop_ipc::{Settings, TrayCapability};

use super::{
    AskReceipt, CloseCoordinator, CloseEffects, ContinueReceipt, CoordinatorStartRefusal,
    PairedCheck, ProofFuture, Signal,
};
use crate::native_ui::{MainDispatchRefused, MainThreadJob};
use crate::ops::test_clock::ManualClock;
use crate::settings::SettingsStore;
use crate::tray::close_core::policy::persist::WriteResult;
use crate::tray::close_core::policy::Stage;
use crate::tray::close_core::{CloseCore, NoticeToken, SlotKind};
use crate::tray::contract::Presentation;
use crate::tray::policy::{Ownership, Permit, Policy, PreflightFact, ProofFact, SpawnPermit};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};

const T0: u64 = 1_700_000_000_000;

/// A REAL permit, minted only through a real close ticket and a proved
/// fact — the policy module's own gate, never forged.
fn minted_permit() -> Permit {
    let mut policy = Policy::new();
    policy.set_ownership(Ownership::Primary);
    assert_eq!(
        policy.admit_spawn(&PreflightFact::HostReady),
        SpawnPermit::Granted
    );
    let ticket = policy
        .close_check_requested()
        .expect("an eligible close check");
    let reply = policy.proof(ticket, ProofFact::Proved);
    reply
        .permit
        .expect("a fresh close check's proved fact delivers the permit")
}

/// A cfg(test) causal barrier gate: the coordinator actor blocks
/// inside the armed runtime barrier until `release` is called, so the
/// fixture can fill the doorbell and dispose work while the actor
/// provably cannot consume either.
struct TestGate {
    released: Mutex<bool>,
    wake: Condvar,
}

impl TestGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            released: Mutex::new(false),
            wake: Condvar::new(),
        })
    }

    fn release(&self) {
        let mut released = self.released.lock().expect("the barrier gate");
        *released = true;
        self.wake.notify_all();
    }

    fn wait(&self) {
        let mut released = self.released.lock().expect("the barrier gate");
        while !*released {
            released = self
                .wake
                .wait(released)
                .expect("the barrier gate is never poisoned by the fixtures");
        }
    }
}

/// One bounded real-time wait; a timeout is an observed failure.
fn within(what: &str, ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never happened"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The injected monotonic clock: every deadline verdict reads THIS, and
/// the fixture wakes the executor after every advance — the executor's
/// real parks are waits only, never a second clock authority.
struct FakeClock {
    current: Mutex<std::time::Instant>,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(std::time::Instant::now()),
        })
    }

    fn now(&self) -> std::time::Instant {
        *self.current.lock().expect("the clock")
    }

    fn advance(&self, by: Duration) {
        *self.current.lock().expect("the clock") += by;
    }
}

/// The gated proof future: the executor parks inside it until the
/// fixture releases it, so every interleaving is deterministic.
struct Gate {
    done: Mutex<bool>,
    waker: Mutex<Option<Waker>>,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: Mutex::new(false),
            waker: Mutex::new(None),
        })
    }

    fn release(&self) {
        *self.done.lock().expect("the gate") = true;
        if let Some(waker) = self.waker.lock().expect("the gate").take() {
            waker.wake();
        }
    }
}

/// The scripted seam: the exact `Arc` the paired proof carries, so the
/// runtime's admits samples (proof commit and dispatched main job) hit
/// THIS object and the fixtures count them.
struct ScriptSeam {
    admits_result: AtomicBool,
    admits_calls: AtomicUsize,
}

impl ScriptSeam {
    fn new(admits: bool) -> Arc<Self> {
        Arc::new(Self {
            admits_result: AtomicBool::new(admits),
            admits_calls: AtomicUsize::new(0),
        })
    }
}

impl NativeSeam for ScriptSeam {
    fn set_presentation(&self, _presentation: Presentation) {}

    fn cached_capability(&self) -> TrayCapability {
        TrayCapability::Unknown { reason: None }
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        // The scripted EFFECTS produce the paired checks directly; the
        // raw seam ask is never on the runtime path.
        unreachable!("the scripted effects never delegate to the raw seam ask")
    }

    fn admits(&self, _permit: &Permit) -> bool {
        self.admits_calls.fetch_add(1, SeqCst);
        self.admits_result.load(SeqCst)
    }

    fn stop_request(&self) {}
}

/// One scripted check answer.
struct ScriptedCheck {
    origin: CheckOrigin,
    fact: ProofFact,
    permit: Option<Permit>,
    gate: Option<Arc<Gate>>,
}

impl ScriptedCheck {
    /// A current proved answer carrying a REAL permit the scripted seam
    /// admits.
    fn proved() -> Self {
        Self {
            origin: CheckOrigin::Current,
            fact: ProofFact::Proved,
            permit: Some(minted_permit()),
            gate: None,
        }
    }

    /// The proved answer, held until the fixture releases the gate.
    fn gated_proved(gate: Arc<Gate>) -> Self {
        Self {
            gate: Some(gate),
            ..Self::proved()
        }
    }

    /// A current refusal (a concrete negative fact, no permit).
    fn current_refusal() -> Self {
        Self {
            origin: CheckOrigin::Current,
            fact: ProofFact::NoWatcher,
            permit: None,
            gate: None,
        }
    }

    /// A mailbox-replacement settlement: the OLDER ask's answer.
    fn superseded() -> Self {
        Self {
            origin: CheckOrigin::Superseded,
            fact: ProofFact::Proved,
            permit: Some(minted_permit()),
            gate: None,
        }
    }
}

/// The gated blocking acknowledgement: the executor parks inside the
/// REAL settings write window until the fixture releases it — the
/// deterministic cancel/duplicate-during-IO interleavings.
struct AckGate {
    released: Mutex<bool>,
    wake: Condvar,
}

impl AckGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            released: Mutex::new(false),
            wake: Condvar::new(),
        })
    }

    fn release(&self) {
        let mut released = self.released.lock().expect("the ack gate");
        *released = true;
        self.wake.notify_all();
    }

    fn wait(&self) {
        let mut released = self.released.lock().expect("the ack gate");
        while !*released {
            released = self
                .wake
                .wait(released)
                .expect("the ack gate is never poisoned by the fixtures");
        }
    }
}

/// Builds the scripted [`CloseEffects`] adapter: the whole native
/// surface, recorded and scriptable.
fn script_effects(store: Option<SettingsStore>) -> Arc<ScriptEffects> {
    Arc::new(ScriptEffects {
        store,
        settings_override: Mutex::new(None),
        live: AtomicBool::new(true),
        quitting: AtomicBool::new(false),
        recovery_pending: AtomicBool::new(false),
        checks: Mutex::new(VecDeque::new()),
        seam: ScriptSeam::new(true),
        hides: Mutex::new(VecDeque::new()),
        ack_gate: Mutex::new(None),
        panic_ack: AtomicBool::new(false),
        panic_hide: AtomicBool::new(false),
        wake_hook: Mutex::new(None),
        dispatch: RecordedDispatch {
            jobs: Mutex::new(Vec::new()),
            dispatches: AtomicUsize::new(0),
            refused: AtomicBool::new(false),
        },
        events: Mutex::new(Vec::new()),
        quits: AtomicUsize::new(0),
        recoveries: AtomicUsize::new(0),
    })
}

/// The scripted [`CloseEffects`] adapter: the whole native surface,
/// recorded and scriptable.
struct ScriptEffects {
    store: Option<SettingsStore>,
    settings_override: Mutex<Option<crate::settings::TrayCloseSettings>>,
    live: AtomicBool,
    quitting: AtomicBool,
    recovery_pending: AtomicBool,
    checks: Mutex<VecDeque<ScriptedCheck>>,
    seam: Arc<ScriptSeam>,
    hides: Mutex<VecDeque<Result<(), String>>>,
    ack_gate: Mutex<Option<Arc<AckGate>>>,
    panic_ack: AtomicBool,
    panic_hide: AtomicBool,
    wake_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    dispatch: RecordedDispatch,
    events: Mutex<Vec<&'static str>>,
    quits: AtomicUsize,
    recoveries: AtomicUsize,
}

use std::collections::VecDeque;

struct RecordedDispatch {
    jobs: Mutex<Vec<MainThreadJob>>,
    dispatches: AtomicUsize,
    refused: AtomicBool,
}

impl RecordedDispatch {
    fn count(&self) -> usize {
        self.dispatches.load(SeqCst)
    }

    fn run_one(&self) -> bool {
        let job = self.jobs.lock().expect("the dispatch queue").pop();
        match job {
            Some(job) => {
                job();
                true
            }
            None => false,
        }
    }
}

impl CloseEffects for ScriptEffects {
    fn settings(&self) -> crate::settings::TrayCloseSettings {
        if let Some(over) = self.settings_override.lock().expect("the override").clone() {
            return over;
        }
        if let Some(store) = self.store.as_ref() {
            return store.tray_close_snapshot();
        }
        crate::settings::TrayCloseSettings {
            enabled: false,
            notice_seen: false,
        }
    }

    fn owner_live(&self) -> bool {
        self.live.load(SeqCst)
    }

    fn shell_quitting(&self) -> bool {
        self.quitting.load(SeqCst)
    }

    fn recovery_pending(&self) -> bool {
        self.recovery_pending.load(SeqCst)
    }

    fn fresh_close_check(&self, _budget: Duration) -> Option<ProofFuture> {
        let scripted = self.checks.lock().expect("the checks").pop_front()?;
        let seam = Arc::clone(&self.seam);
        self.events.lock().expect("the events").push("check");
        Some(Box::pin(async move {
            let gate = scripted.gate;
            let make = move || PairedCheck {
                check: CloseCheck {
                    fact: scripted.fact,
                    permit: scripted.permit,
                    origin: scripted.origin,
                },
                seam: Arc::clone(&seam) as Arc<dyn NativeSeam>,
            };
            match gate {
                Some(gate) => {
                    let mut make = Some(make);
                    std::future::poll_fn(move |cx| {
                        if *gate.done.lock().expect("the gate") {
                            let make = make.take().expect("the gate resolves once");
                            Poll::Ready(Some(make()))
                        } else {
                            *gate.waker.lock().expect("the gate") = Some(cx.waker().clone());
                            Poll::Pending
                        }
                    })
                    .await
                }
                None => Some(make()),
            }
        }))
    }

    fn dispatch_main(&self, job: MainThreadJob) -> Result<(), MainDispatchRefused> {
        self.dispatch.dispatches.fetch_add(1, SeqCst);
        if self.dispatch.refused.load(SeqCst) {
            return Err(MainDispatchRefused);
        }
        self.events.lock().expect("the events").push("dispatch");
        self.dispatch
            .jobs
            .lock()
            .expect("the dispatch queue")
            .push(job);
        Ok(())
    }

    fn hide(&self) -> Result<(), String> {
        // The panic gate precedes the event: a panicking attempt never
        // counts as a hide effect (requirement 2's unwind fixture
        // counts the SUCCESSOR's hide only).
        if self.panic_hide.load(SeqCst) {
            panic!("the scripted hide panics");
        }
        self.events.lock().expect("the events").push("hide");
        self.hides
            .lock()
            .expect("the hides")
            .pop_front()
            .unwrap_or(Ok(()))
    }

    fn request_recovery(&self) {
        self.events.lock().expect("the events").push("recovery");
        self.recoveries.fetch_add(1, SeqCst);
        // The REAL handle's request arms the demand and fires the
        // registered hook — the scripted stand-in mirrors that shape.
        let hook = self.wake_hook.lock().expect("the wake hook").clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn arm_recovery_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        // The scripted stand-in of the REAL recovery handle's hook: the
        // fixture fires it to simulate a pending-fact change.
        let mut slot = self.wake_hook.lock().expect("the wake hook");
        if slot.is_none() {
            *slot = Some(wake);
        }
    }

    fn acknowledge_notice(&self) -> WriteResult {
        self.events.lock().expect("the events").push("ack");
        if self.panic_ack.load(SeqCst) {
            panic!("the scripted acknowledgement panics");
        }
        if let Some(gate) = self.ack_gate.lock().expect("the ack gate").clone() {
            gate.wait();
        }
        match self.store.as_ref() {
            Some(store) => match store.acknowledge_close_to_tray_notice() {
                Ok(()) => WriteResult::Succeeded,
                Err(_) => WriteResult::Failed,
            },
            None => WriteResult::Succeeded,
        }
    }

    fn quit(&self, _grant: super::super::QuitGrant) {
        self.events.lock().expect("the events").push("quit");
        self.quits.fetch_add(1, SeqCst);
    }
}

impl ScriptEffects {
    /// Fires the armed recovery wake hook — the REAL production event
    /// path: a recovery pending-fact change sends the Recovery hint,
    /// which (with the parked deadline) is the only held-job
    /// re-dispatch trigger. A completion hint can never do it.
    fn fire_recovery_wake(&self) {
        let hook = self.wake_hook.lock().expect("the wake hook").clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().expect("the events").clone()
    }

    fn count(&self, event: &'static str) -> usize {
        self.events().iter().filter(|seen| **seen == event).count()
    }

    fn wait_event(&self, event: &'static str) {
        within(event, || self.count(event) > 0);
    }
}

/// One fixture rig: the owned store, the scripted effects, the fake
/// clock and the STARTED coordinator over a fresh core.
struct Rig {
    _dir: tempfile::TempDir,
    clock: Arc<FakeClock>,
    effects: Arc<ScriptEffects>,
    core: Arc<CloseCore>,
    coordinator: Arc<CloseCoordinator>,
}

impl Rig {
    fn new(store_seen: bool) -> Self {
        let dir = tempfile::tempdir().expect("the rig dir");
        let manual = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*manual);
        store
            .set(Settings {
                lock_on_start: false,
                ..Settings::default()
            })
            .expect("the rig's own settings save");
        if store_seen {
            store
                .acknowledge_close_to_tray_notice()
                .expect("the rig's own pre-acknowledgement");
        }
        Self::with_parts(dir, Some(store))
    }

    /// A rig whose effects carry NO store (all store effects scripted).
    fn without_store() -> Self {
        let dir = tempfile::tempdir().expect("the rig dir");
        Self::with_parts(dir, None)
    }

    fn with_parts(dir: tempfile::TempDir, store: Option<SettingsStore>) -> Self {
        let clock = FakeClock::new();
        let effects = script_effects(store);
        let core = CloseCore::ready_fixture();
        let now: Arc<dyn Fn() -> std::time::Instant + Send + Sync> = {
            let clock = Arc::clone(&clock);
            Arc::new(move || clock.now())
        };
        let coordinator = CloseCoordinator::new(
            Arc::clone(&core),
            Arc::clone(&effects) as Arc<dyn CloseEffects>,
            now,
        );
        coordinator.start().expect("the executor starts once");
        Self {
            _dir: dir,
            clock,
            effects,
            core,
            coordinator,
        }
    }

    /// A rig whose coordinator is NOT started: the lifetime fixtures
    /// drive the serialized start/stop boundary themselves.
    fn unstarted() -> (
        tempfile::TempDir,
        Arc<FakeClock>,
        Arc<ScriptEffects>,
        Arc<CloseCore>,
        Arc<CloseCoordinator>,
    ) {
        let dir = tempfile::tempdir().expect("the rig dir");
        let clock = FakeClock::new();
        let effects = script_effects(None);
        let core = CloseCore::ready_fixture();
        let now: Arc<dyn Fn() -> std::time::Instant + Send + Sync> = {
            let clock = Arc::clone(&clock);
            Arc::new(move || clock.now())
        };
        let coordinator = CloseCoordinator::new(core.clone(), effects.clone(), now);
        (dir, clock, effects, core, coordinator)
    }

    /// Queues one scripted check answer.
    fn check(&self, scripted: ScriptedCheck) {
        self.effects
            .checks
            .lock()
            .expect("the checks")
            .push_back(scripted);
    }

    /// The full happy-path advance: ask, wait for the Notice, continue,
    /// wait for the real write, run the dispatched main job.
    fn close_through_notice(&self) -> NoticeToken {
        self.check(ScriptedCheck::proved());
        assert_eq!(self.coordinator.ask(), AskReceipt::Submitted);
        self.effects.wait_event("check");
        within("the notice is cached", || {
            self.coordinator.current_notice().is_some()
        });
        let token = self
            .coordinator
            .current_notice()
            .expect("the notice token is cached");
        assert_eq!(
            self.coordinator.continue_notice(token),
            ContinueReceipt::Reserved
        );
        token
    }
}

/// The full path: ask → unseen Notice → synchronously reserved Continue
/// → the REAL settings write off main → fresh Proof2 → the sealed main
/// job → the guarded hide. One dispatch, real persisted effect, both
/// physical slots freed by actual disposal, no quit.
#[test]
fn full_close_writes_the_real_store_and_hides() {
    let rig = Rig::new(false);
    // The SECOND check is Proof2's: finish_write issues it after the
    // real write, so the fresh budget's future must be scriptable too.
    rig.check(ScriptedCheck::proved());
    let token = rig.close_through_notice();
    let _ = token;
    within("the store was written off main", || {
        rig.effects
            .store
            .as_ref()
            .expect("the rig store")
            .close_to_tray_notice_seen()
    });
    within("the main job was dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    rig.effects.dispatch.run_one();
    within("the hide ran", || rig.effects.count("hide") == 1);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.effects.count("ack"), 1);
    // The actual sequence: one proof check, the real write, the fresh
    // Proof2 check, then the dispatched hide — never reordered.
    assert_eq!(
        rig.effects.events(),
        ["check", "ack", "check", "dispatch", "hide"]
    );
    // Both physical slots freed by actual disposal.
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Main), None);
    // The proof's permit was re-validated on the exact seam twice:
    // once at the Proof2 commit's paired admission, once in the main job.
    assert!(rig.effects.seam.admits_calls.load(SeqCst) >= 2);
}

/// A current refusal in Proof1 AND a disabled settings gate each admit
/// the existing quit exactly once, with no hide and no dispatch.
#[test]
fn current_refusal_and_disabled_gate_quit_once_without_hide() {
    // Proof1's own current refusal.
    let rig = Rig::without_store();
    rig.check(ScriptedCheck::current_refusal());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the refusal quit ran once", || {
        rig.effects.quits.load(SeqCst) == 1
    });
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.dispatch.count(), 0);
    assert!(rig.coordinator.current_notice().is_none());

    // The disabled gate on an otherwise proved current answer.
    let rig = Rig::without_store();
    rig.effects
        .settings_override
        .lock()
        .expect("the override")
        .replace(crate::settings::TrayCloseSettings {
            enabled: false,
            notice_seen: false,
        });
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the disabled gate quit ran once", || {
        rig.effects.quits.load(SeqCst) == 1
    });
    assert_eq!(rig.effects.count("hide"), 0);
}

/// An absent current seam is the ask's own current refusal: the actual
/// QuitGrant admits the existing quit once — never an invented
/// Superseded provenance — and a stale identity would remain Dead with
/// no effect.
#[test]
fn missing_seam_current_ask_quits_through_the_grant() {
    let rig = Rig::without_store();
    // NO scripted check queued: fresh_close_check answers None.
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the absent-seam ask admitted the current quit", || {
        rig.effects.quits.load(SeqCst) == 1
    });
    // No check ever ran, nothing replaced the ask, nothing hid.
    assert_eq!(rig.effects.count("check"), 0);
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.dispatch.count(), 0);
    assert!(rig.coordinator.current_notice().is_none());
    // The terminal latch holds: a follow-up ask is Dead, not a grant.
    assert_eq!(rig.coordinator.ask(), AskReceipt::Dead);
}

/// An ask whose pipeline was already invalidated externally is stale:
/// no quit, no notice, no effect beyond the honest Dead settlement.
#[test]
fn stale_invalidated_ask_never_quits() {
    let rig = Rig::without_store();
    let gate = Gate::new();
    rig.check(ScriptedCheck::gated_proved(Arc::clone(&gate)));
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    // The actor is parked inside the gated future once the check was
    // taken; invalidating NOW cannot race the begin_sample.
    rig.effects.wait_event("check");
    assert!(rig.coordinator.invalidate_external());
    gate.release();
    within("the stale proof settled", || {
        matches!(rig.core.lock().stage, Stage::Idle)
    });
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert!(rig.coordinator.current_notice().is_none());
    assert_eq!(rig.effects.count("hide"), 0);
}

/// Proof1's absolute budget expires while the proof future is parked:
/// the executor observes it by the injected clock alone and admits the
/// current quit exactly once.
#[test]
fn proof_expiry_within_absolute_budget_quits_once() {
    let rig = Rig::without_store();
    let gate = Gate::new();
    rig.check(ScriptedCheck::gated_proved(Arc::clone(&gate)));
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    // Advance the SAME clock past the stamped two-second budget, then
    // wake the executor — the verdict is the clock's, the park is only
    // a wait.
    rig.clock.advance(Duration::from_secs(3));
    rig.coordinator.test_wake();
    within("the expired proof admitted quit once", || {
        rig.effects.quits.load(SeqCst) == 1
    });
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.dispatch.count(), 0);
    gate.release();
}

/// A superseded settlement (the older ask's mailbox replacement)
/// consumes only its matched work: no quit, no notice, no hide.
#[test]
fn superseded_reply_settles_without_quit_or_notice() {
    let rig = Rig::without_store();
    rig.check(ScriptedCheck::superseded());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    within("the superseded work settled to Idle", || {
        matches!(rig.core.lock().stage, Stage::Idle)
    });
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert!(rig.coordinator.current_notice().is_none());
}

/// An already-acknowledged store takes the seen path: Ready straight
/// from Proof1 — no Notice, no write, no Proof2 check.
#[test]
fn seen_notice_skips_notice_write_and_proof2() {
    let rig = Rig::new(true);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    within("the seen ask reached the main job", || {
        rig.effects.dispatch.count() == 1
    });
    // No Notice ever existed and no write ever ran.
    assert!(rig.coordinator.current_notice().is_none());
    assert_eq!(rig.effects.count("ack"), 0);
    rig.effects.dispatch.run_one();
    within("the seen-path hide ran once", || {
        rig.effects.count("hide") == 1
    });
    assert_eq!(rig.effects.count("check"), 1);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
}

/// Cancel before write admission prevents the write: no ack, no
/// dispatch, the store stays unseen, and the stale token continues
/// nowhere.
#[test]
fn cancel_before_write_prevents_it() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert!(rig.coordinator.cancel(token));
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Dead
    );
    within("the cancelled pipeline settled", || {
        matches!(rig.core.lock().stage, Stage::Idle)
    });
    assert_eq!(rig.effects.count("ack"), 0);
    assert_eq!(rig.effects.dispatch.count(), 0);
    assert!(!rig
        .effects
        .store
        .as_ref()
        .expect("the rig store")
        .close_to_tray_notice_seen());
    // A second cancel of the same token is an honest no.
    assert!(!rig.coordinator.cancel(token));
}

/// Cancel AFTER write admission cannot roll the write back: the real
/// store write lands, the old completion is identity-checked Dead, no
/// hide follows, and the physical guard releases only at disposal.
#[test]
fn cancel_after_admission_does_not_rollback() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    let gate = AckGate::new();
    *rig.effects.ack_gate.lock().expect("the ack gate") = Some(Arc::clone(&gate));
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    // The write is admitted (begin_write ran); the IO is parked now.
    rig.effects.wait_event("ack");
    within("the write is admitted", || {
        rig.core.test_slot_stamp(SlotKind::Persist).is_some()
    });
    assert!(rig.coordinator.cancel(token));
    gate.release();
    // The REAL write happened — no rollback, no write-claim lie.
    within("the admitted write landed", || {
        rig.effects
            .store
            .as_ref()
            .expect("the rig store")
            .close_to_tray_notice_seen()
    });
    // The cancelled completion changes nothing newer: no Proof2 check,
    // no dispatch, no hide.
    within("the old job disposed", || {
        rig.core.test_slot_stamp(SlotKind::Persist).is_none()
    });
    assert_eq!(rig.effects.count("check"), 1);
    assert_eq!(rig.effects.dispatch.count(), 0);
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
}

/// A duplicate Continue during the admitted IO is AlreadyAccepted and
/// submits nothing; exactly one physical write runs.
#[test]
fn duplicate_continue_submits_nothing() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    let gate = AckGate::new();
    *rig.effects.ack_gate.lock().expect("the ack gate") = Some(Arc::clone(&gate));
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    rig.effects.wait_event("ack");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::AlreadyAccepted
    );
    gate.release();
    within("the single write landed", || {
        rig.effects.dispatch.count() == 1
    });
    assert_eq!(rig.effects.count("ack"), 1);
    rig.effects.dispatch.run_one();
    within("the happy path completed", || {
        rig.effects.count("hide") == 1
    });
}

/// An external invalidation makes the cached notice read absent at
/// once — before the actor wakes — and the stale token continues
/// nowhere.
#[test]
fn immediate_external_invalidation_hides_cached_notice() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert!(rig.coordinator.invalidate_external());
    assert!(rig.coordinator.current_notice().is_none());
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Dead
    );
    assert_eq!(rig.effects.count("ack"), 0);
}

/// The Held round-trip: recovery pending parks the job through the
/// capacity-one return channel, a wake re-dispatches the SAME job once
/// recovery clears, and the hide runs exactly once — no duplicate job.
#[test]
fn held_job_parks_and_redispatches_without_duplicates() {
    let rig = Rig::new(false);
    rig.effects.recovery_pending.store(true, SeqCst);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the main job was dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    // First run: recovery still pending — the job returns, the actor
    // parks it, the physical slot stays occupied, no hide ran.
    assert!(rig.effects.dispatch.run_one());
    assert_eq!(rig.effects.count("hide"), 0);
    within("the held job was parked", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_some()
    });
    // CAUSAL, not a quiet window: the recovery fact changes IMMEDIATELY
    // — while the returned ownership's own Completion hint may still be
    // queued in the capacity-one doorbell. The durable recovery flag
    // must restore eligibility through that coalescing: exactly ONE
    // re-dispatch of the SAME job follows, and with pending still true
    // it Helds again when serviced — no self-sustaining loop.
    rig.effects.fire_recovery_wake();
    within(
        "the racing recovery change still re-dispatched once",
        || rig.effects.dispatch.count() == 2,
    );
    assert_eq!(rig.effects.count("hide"), 0);
    assert!(rig.effects.dispatch.run_one());
    within("the re-dispatched job parked again", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_some()
    });
    assert_eq!(rig.effects.dispatch.count(), 2);
    // The real recovery completion now clears the pending fact; the
    // next eligibility change re-dispatches the SAME job once more and
    // it hides. Exactly three dispatches, one hide, no quit: repeated
    // eligibility changes are bounded, never a loop.
    rig.effects.recovery_pending.store(false, SeqCst);
    rig.effects.fire_recovery_wake();
    within("the cleared fact re-dispatched once", || {
        rig.effects.dispatch.count() == 3
    });
    assert!(rig.effects.dispatch.run_one());
    within("the hide ran exactly once", || {
        rig.effects.count("hide") == 1
    });
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Main), None);
    // Never a duplicate: exactly three dispatches, one hide, one quit-less end.
    assert_eq!(rig.effects.dispatch.count(), 3);
}

/// A stalled dispatch keeps its physical slot across its deadline; the
/// actor's non-owning expiry admits the current quit exactly once, and
/// the late callback is identity-checked Dead with no second quit.
#[test]
fn stalled_dispatch_keeps_slot_and_expires_quit_once() {
    let rig = Rig::new(false);
    rig.effects.recovery_pending.store(true, SeqCst);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    let token = rig.close_through_notice();
    let _ = token;
    within("the main job was dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    within("the slot is physically occupied", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_some()
    });
    // The callback never runs: the clock passes the job's deadline.
    rig.clock.advance(Duration::from_secs(3));
    rig.coordinator.test_wake();
    within("the expiry admitted quit once", || {
        rig.effects.quits.load(SeqCst) == 1
    });
    // The stalled callback finally runs: terminal — Dead, no second
    // quit, no hide.
    assert!(rig.effects.dispatch.run_one());
    within("the late callback settled dead", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_none()
    });
    assert_eq!(rig.effects.quits.load(SeqCst), 1);
    assert_eq!(rig.effects.count("hide"), 0);
}

/// A refused dispatch drops the unaccepted closure guard-free: the
/// honest refusal outcome, no hide, no quit, the slot released by the
/// actual disposal.
#[test]
fn refused_dispatch_disposes_without_hide_or_quit() {
    let rig = Rig::new(false);
    rig.effects.dispatch.refused.store(true, SeqCst);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the dispatch was attempted", || {
        rig.effects.dispatch.count() == 1
    });
    within("the refused job disposed", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_none()
    });
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    // The proof lane ran BOTH checks — Proof1 and the fresh Proof2;
    // the refusal hits only the main-job dispatch, never the lane.
    assert_eq!(rig.effects.count("check"), 2);
}

/// The release-order contract, verified causally (supervisor blocker
/// bf289039 / GOTCHA-758): a completion hint sent BEFORE the owning
/// job's disposal would awaken a retained Busy successor while the
/// physical slot was still occupied — with no later release
/// notification. Here the second episode's Ready proof is genuinely
/// retained Busy behind a parked job; only after that job's actual
/// disposal does its hint ring, and the successor must then find the
/// slot FREE and queue. A stale first job never hides.
#[test]
fn completion_hint_follows_disposal_and_frees_a_busy_successor() {
    let rig = Rig::new(false);
    rig.effects.recovery_pending.store(true, SeqCst);
    // Episode 1: a full close whose main job parks Held.
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("episode1 notice", || {
        rig.coordinator.current_notice().is_some()
    });
    let token1 = rig.coordinator.current_notice().expect("token1");
    assert_eq!(
        rig.coordinator.continue_notice(token1),
        ContinueReceipt::Reserved
    );
    within("episode1 main job dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    assert!(rig.effects.dispatch.run_one());
    within("episode1 job parked", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_some()
    });
    // Episode 2 while the first job stays parked: the store's REAL
    // acknowledgement from episode 1 makes this ask take the SEEN path
    // — Ready straight from Proof1, no Notice, no write — and its
    // queue_job is genuinely retained Busy behind the parked job.
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the successor retained Busy, nothing dispatched", || {
        rig.effects.count("check") == 3
            && rig.effects.dispatch.count() == 1
            && rig.coordinator.current_notice().is_none()
    });
    // The ask already superseded episode 1, so the parked job is
    // stale: the recovery event re-dispatches it, its honest disposal
    // frees the slot, and ONLY THEN its completion hint wakes the
    // Busy successor — which must find the slot FREE and queue. The
    // stale job never hides and never quits.
    rig.effects.recovery_pending.store(false, SeqCst);
    rig.effects.fire_recovery_wake();
    within("the successor dispatched after the causal release", || {
        rig.effects.dispatch.count() == 2
    });
    assert!(rig.effects.dispatch.run_one());
    within("the successor hid exactly once", || {
        rig.effects.count("hide") == 1
    });
    assert_eq!(rig.effects.count("check"), 3);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(rig.effects.dispatch.count(), 2);
}

/// Requirement 3 (five-part correction): `earliest_wait` answers
/// immediate ZERO for a due or past deadline — never None/indefinite
/// waiting — and a settled watch leaves nothing to spin on.
#[test]
fn due_and_past_deadlines_wait_zero_and_settled_waits_block() {
    let rig = Rig::without_store();
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let now = rig.clock.now();
    // Nothing outstanding: the executor may block indefinitely.
    assert_eq!(
        rig.coordinator.earliest_wait(None, &None, &queue, now),
        None
    );
    // A past deadline is ZERO: immediate reevaluation, never a wait.
    let past = now.checked_sub(Duration::from_secs(5)).expect("the past");
    assert_eq!(
        rig.coordinator
            .earliest_wait(Some(past), &None, &queue, now),
        Some(Duration::ZERO)
    );
    // A due deadline (exactly now) is ZERO too.
    assert_eq!(
        rig.coordinator.earliest_wait(Some(now), &None, &queue, now),
        Some(Duration::ZERO)
    );
    // A future deadline is its remaining time.
    let future = now + Duration::from_millis(400);
    assert_eq!(
        rig.coordinator
            .earliest_wait(Some(future), &None, &queue, now),
        Some(Duration::from_millis(400))
    );
    // A queued ask whose deadline already passed is ZERO as well.
    let outcome = rig.core.begin_close_ask(Duration::from_secs(2), past);
    let handle = match outcome {
        super::super::AskOutcome::Asked { handle, .. } => handle,
        _ => panic!("the fresh ask admitted"),
    };
    queue.lock().expect("the queue").push_back(Signal::Ask {
        handle,
        deadline: past,
    });
    assert_eq!(
        rig.coordinator.earliest_wait(None, &None, &queue, now),
        Some(Duration::ZERO)
    );
    queue.lock().expect("the queue").clear();
    assert_eq!(
        rig.coordinator.earliest_wait(None, &None, &queue, now),
        None
    );
}

/// Requirement 2's unwind path, causally: a panicking hide unwinds
/// THROUGH the job's own disposal — the physical slot releases — the
/// panic resumes honestly and unmasked, and a fresh ask's Ready
/// successor then proceeds upon that disposal with no manual
/// coordinator wake. (A retained BUSY successor of a HIDE-panicking
/// current job is unreachable: any successor's newer pipeline
/// supersedes the older job, which then settles Dead — the
/// stale-path release-order fixture covers that pairing.)
#[test]
fn main_callback_panic_resumes_and_the_successor_proceeds_after_disposal() {
    let rig = Rig::new(false);
    // Pending FALSE: the first main job will HIDE, and its hide panics.
    rig.effects.panic_hide.store(true, SeqCst);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("episode notice", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the real acknowledgement landed", || {
        rig.effects
            .store
            .as_ref()
            .expect("the rig store")
            .close_to_tray_notice_seen()
    });
    within("the main job dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    // The hide panics inside the dispatched callback: the job's own
    // disposal runs during the unwind, the completion hint follows it,
    // and the panic resumes to this frame.
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rig.effects.dispatch.run_one();
    }));
    assert!(payload.is_err(), "the scripted hide panic resumed");
    within("the unwind disposal freed the slot", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_none()
    });
    // A fresh ask's Ready successor proceeds upon the freed slot with
    // no manual coordinator wake, and hides once with the effect healed.
    rig.effects.panic_hide.store(false, SeqCst);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the successor dispatched after the disposal", || {
        rig.effects.dispatch.count() == 2
    });
    assert!(rig.effects.dispatch.run_one());
    within("the successor hid exactly once", || {
        rig.effects.count("hide") == 1
    });
    assert_eq!(rig.effects.count("check"), 3);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(rig.effects.dispatch.count(), 2);
}

/// Requirement 2's coalescing regression, causally (correction v4
/// fixture supplement): a genuinely retained Busy successor sits behind
/// an in-flight stale job while the ACTOR is deterministically parked
/// inside a gated proof future (a narrow existing barrier — it cannot
/// drain the doorbell). The registered recovery hook then fills the
/// capacity-one doorbell (the second fire is provably coalesced away —
/// only the DURABLE recovery fact survives). Releasing the gate makes
/// the third pipeline commit and retain its own Busy proof; running
/// the stale in-flight job then settles it Dead, RELEASES the physical
/// slot, and rings its completion notification INTO THE FULL DOORBELL
/// — dropped, but the DURABLE completion fact must free the retained
/// successor, which proceeds exactly once (its own stale settle has no
/// hide), with no stale hide, no quit, and no manual wake. The two
/// prior dispatches happen from genuinely queued work; the third is
/// the discriminator: without the durable completion fact it never
/// happens.
#[test]
fn completion_strand_frees_through_the_durable_flag() {
    let rig = Rig::new(false);
    rig.effects.recovery_pending.store(true, SeqCst);
    // Episode 1: full close; the main job is DISPATCHED and left queued
    // — physically occupied through its owning reservation, not yet
    // serviced. Its callback stays queued and owns the physical slot.
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("episode1 notice", || {
        rig.coordinator.current_notice().is_some()
    });
    let token1 = rig.coordinator.current_notice().expect("token1");
    assert_eq!(
        rig.coordinator.continue_notice(token1),
        ContinueReceipt::Reserved
    );
    within("episode1 main job dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    // Episode 2 (seen): a genuine retained Busy successor — observed at
    // the ACTUAL Busy assignment (the cfg(test) causal counter), not
    // inferred from the check count. Retained exactly once; nothing
    // dispatched.
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the busy successor retained at the assignment", || {
        rig.coordinator.busy_retained() == 1
            && rig.effects.count("check") == 3
            && rig.effects.dispatch.count() == 1
    });
    // Arm the pre-drain causal barrier, then PROMPT its arrival with
    // the registered recovery hook, and WAIT for the acknowledged
    // arrival — the actor is deterministically held at the barrier,
    // before its drain and fact snapshot.
    let arrival = Arc::new(AtomicUsize::new(0));
    let gate = TestGate::new();
    rig.coordinator.arm_test_barrier(Arc::new({
        let arrival = Arc::clone(&arrival);
        let gate = Arc::clone(&gate);
        move || {
            arrival.fetch_add(1, SeqCst);
            gate.wait();
        }
    }));
    rig.effects.fire_recovery_wake();
    within("the actor acknowledged its arrival at the barrier", || {
        arrival.load(SeqCst) == 1
    });
    // While the actor is held: make recovery ELIGIBLE (pending false)
    // and invoke the registered hook TWICE — the first hint fills the
    // capacity-one doorbell, the second coalesces away; no consumer is
    // possible, so capacity-one is FULL before the stale callback's
    // disposal. No manual completion-wake call.
    rig.effects.recovery_pending.store(false, SeqCst);
    rig.effects.fire_recovery_wake();
    rig.effects.fire_recovery_wake();
    assert_eq!(rig.effects.dispatch.count(), 1);
    // THE COLLISION: run the stale queued callback1 through its real
    // path — superseded, so it settles Dead with ZERO stale hide and
    // zero quit, RELEASES the physical slot, and its real completion
    // store/ring now collides with that full doorbell (dropped — the
    // DURABLE completion fact carries).
    assert!(rig.effects.dispatch.run_one());
    within("the stale job released the slot", || {
        rig.core.test_slot_stamp(SlotKind::Main).is_none()
    });
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    // Release the barrier. Await dispatch count==2 (the durable
    // completion fact retries the retained Busy successor); RUN
    // callback2; then await hide==1. No extra ask, no fabricated
    // callback, no manual wake.
    gate.release();
    within("the successor dispatched after the release", || {
        rig.effects.dispatch.count() == 2
    });
    assert!(rig.effects.dispatch.run_one());
    within("the successor hid exactly once", || {
        rig.effects.count("hide") == 1
    });
    // Final: exactly two dispatches (episode1's job, the successor's
    // job), three proof checks, one hide, zero quit, slot released.
    assert_eq!(rig.effects.dispatch.count(), 2);
    assert_eq!(rig.effects.count("check"), 3);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.core.test_slot_stamp(SlotKind::Main), None);
}

/// A failed hide keeps recovery reachable: the actual handle's demand
/// is armed and no quit is fabricated.
#[test]
fn hide_failure_requests_recovery_without_quit() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    rig.effects
        .hides
        .lock()
        .expect("the hides")
        .push_back(Err("the window refused".into()));
    let token = rig.close_through_notice();
    let _ = token;
    within("the main job was dispatched", || {
        rig.effects.dispatch.count() == 1
    });
    rig.effects.dispatch.run_one();
    within("the failed hide armed recovery", || {
        rig.effects.recoveries.load(SeqCst) == 1
    });
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
}

/// The terminal stop closes admission terminally, answers NotRunning
/// forever after, and never respawns the one-shot executor.
#[test]
fn terminal_stop_closes_admission_and_never_respawns() {
    let rig = Rig::new(false);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    rig.coordinator.terminal_stop();
    assert!(rig.coordinator.current_notice().is_none());
    assert_eq!(rig.coordinator.ask(), AskReceipt::NotRunning);
    assert_eq!(
        rig.coordinator.start(),
        Err(CoordinatorStartRefusal::AlreadyStarted)
    );
}

/// An executor-thread panic is truthful: the lifetime is spent, the
/// handlers answer NotRunning, the physical guard released on unwind,
/// and nothing respawns.
#[test]
fn actor_panic_answers_truthfully_and_never_respawns() {
    let rig = Rig::new(false);
    rig.effects.panic_ack.store(true, SeqCst);
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    within("the notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig.coordinator.current_notice().expect("the token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    rig.effects.wait_event("ack");
    within("the panicked executor answers truthfully", || {
        rig.coordinator.ask() == AskReceipt::NotRunning
    });
    within("the guard released on unwind", || {
        rig.core.test_slot_stamp(SlotKind::Persist).is_none()
    });
    assert_eq!(
        rig.coordinator.start(),
        Err(CoordinatorStartRefusal::AlreadyStarted)
    );
}

/// One serialized proof lane: a newer ask supersedes a parked older
/// proof at the leaf, whose commit is identity-checked Dead — the
/// second ask alone reaches the Notice.
#[test]
fn serial_lane_supersedes_a_parked_ask() {
    let rig = Rig::new(false);
    let gate = Gate::new();
    rig.check(ScriptedCheck::gated_proved(Arc::clone(&gate)));
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    gate.release();
    within("the newer ask reached the notice", || {
        rig.coordinator.current_notice().is_some()
    });
    // Exactly one committed proof survived: the older one settled Dead.
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    assert_eq!(rig.effects.count("check"), 2);
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.dispatch.count(), 0);
}

// -------------------------------------------------------------------
// WI-954: the serialized start/stop lifetime and the stale-completion
// races, through the REAL executor.
// -------------------------------------------------------------------

/// Stop before start: the terminal leaf refuses the one-shot start with
/// the latch spent — no mailbox, no actor, NO recovery wake hook armed
/// (a refusal never spends the real handle's once-only bind), and no
/// close effect ever runs.
#[test]
fn a_stop_before_start_leaves_no_executor_and_no_close_effects() {
    let (_dir, _clock, effects, _core, coordinator) = Rig::unstarted();
    coordinator.terminal_stop();
    assert_eq!(
        coordinator.start(),
        Err(CoordinatorStartRefusal::TerminalStopped),
        "the start refuses on the already-terminal leaf"
    );
    assert_eq!(coordinator.ask(), AskReceipt::NotRunning);
    assert!(
        effects.wake_hook.lock().expect("the wake hook").is_none(),
        "a refused start armed no recovery hook"
    );
    assert_eq!(effects.count("check"), 0);
    assert_eq!(effects.count("hide"), 0);
    assert_eq!(effects.quits.load(SeqCst), 0);
}

/// Published then stopped: the actor that legitimately started is
/// stopped for real — the mailbox is gone (asks answer NotRunning),
/// nothing submitted after the take can run, the armed hook is the
/// honest one-armed lifecycle, and repeated starts stay refused.
#[test]
fn a_start_then_stop_ends_the_one_actor_and_refuses_later_starts() {
    let (_dir, _clock, effects, _core, coordinator) = Rig::unstarted();
    coordinator.start().expect("the actor starts once");
    assert!(
        effects.wake_hook.lock().expect("the wake hook").is_some(),
        "the published start armed the recovery hook exactly once"
    );
    // Deterministic coordination: nothing was queued before the stop,
    // so the actor's first drain observes the queued Stop and ends —
    // nothing can follow it into a mailbox that no longer exists.
    coordinator.terminal_stop();
    assert_eq!(coordinator.ask(), AskReceipt::NotRunning);
    assert!(
        matches!(
            coordinator.start(),
            Err(CoordinatorStartRefusal::AlreadyStarted)
        ),
        "the one-shot latch stays spent"
    );
    assert_eq!(effects.count("check"), 0);
    assert_eq!(effects.count("hide"), 0);
    assert_eq!(effects.quits.load(SeqCst), 0);
}

/// A page retirement between admission and proof: the stale ask's
/// identity dies under the leaf guard — no proof future, no notice, no
/// hide, no quit — and the successor generation's registration admits a
/// full fresh close.
#[test]
fn stale_ask_after_a_page_retirement_never_hides_or_quits_and_the_successor_completes() {
    let rig = Rig::new(false);
    let gate = TestGate::new();
    let barrier_gate = Arc::clone(&gate);
    rig.coordinator
        .arm_test_barrier(Arc::new(move || barrier_gate.wait()));
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    // The actor is blocked at the barrier with the ask queued. The MAIN
    // page reloads: the shared leaf retires the generation — the stale
    // pipeline dies synchronously.
    assert!(
        rig.core.retire_readiness_page(),
        "the reload retired a live pipeline"
    );
    gate.release();
    within("the stale ask died without a proof or a notice", || {
        rig.coordinator.current_notice().is_none()
    });
    assert_eq!(
        rig.effects.count("check"),
        0,
        "no proof future ran for the stale ask"
    );
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
    // The successor generation registers and readies through the REAL
    // transitions, and its close runs the whole path to the hide.
    let (id, _) = rig
        .core
        .prepare_registration()
        .expect("the fresh page registers");
    assert!(rig.core.ready_registration(id));
    // Two proved checks: Proof1's commit and Proof2's after the write.
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    within("the successor notice is cached", || {
        rig.coordinator.current_notice().is_some()
    });
    let token = rig
        .coordinator
        .current_notice()
        .expect("the successor token");
    assert_eq!(
        rig.coordinator.continue_notice(token),
        ContinueReceipt::Reserved
    );
    within("the dispatched main job", || {
        rig.effects.dispatch.count() == 1
    });
    assert!(
        rig.effects.dispatch.run_one(),
        "the fixture runs the successor's job"
    );
    rig.effects.wait_event("hide");
    assert_eq!(rig.effects.count("hide"), 1);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
}

/// Two closes queued behind the causal barrier: the mailbox coalesces
/// the asks to the newest, exactly one proof runs for the surviving
/// pipeline, and the superseded identity leaves no effect.
#[test]
fn a_second_close_supersedes_the_queued_ask_and_mints_one_notice() {
    let rig = Rig::new(false);
    let gate = TestGate::new();
    let barrier_gate = Arc::clone(&gate);
    rig.coordinator
        .arm_test_barrier(Arc::new(move || barrier_gate.wait()));
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    // The surviving ask's proof needs its answer queued.
    rig.check(ScriptedCheck::proved());
    gate.release();
    within("exactly one proof ran and minted one notice", || {
        rig.coordinator.current_notice().is_some()
    });
    assert_eq!(
        rig.effects.count("check"),
        1,
        "the mailbox retained only the newest ask"
    );
    assert_eq!(rig.effects.count("hide"), 0);
    assert_eq!(rig.effects.quits.load(SeqCst), 0);
}

/// A parked (Held) main job whose pipeline is cancelled is a stale
/// completion: its re-dispatch settles honestly with no hide and no
/// quit, while the successor's own main job hides exactly once.
#[test]
fn a_stale_parked_main_job_cannot_hide_or_quit_a_successor() {
    let rig = Rig::new(false);
    rig.effects.recovery_pending.store(true, SeqCst);
    // Close one: the whole path to the main job, which parks Held.
    rig.check(ScriptedCheck::proved());
    let token = rig.close_through_notice();
    within("the dispatched main job", || {
        rig.effects.dispatch.count() == 1
    });
    assert!(
        rig.effects.dispatch.run_one(),
        "the fixture runs the dispatched job"
    );
    within("the job parked Held", || {
        rig.coordinator.parked_returned() == 1
    });
    assert_eq!(rig.effects.count("hide"), 0);
    // The Notice is cancelled: pipeline one dies; the parked job's
    // ownership survives until its actual disposal.
    assert!(rig.coordinator.cancel(token));
    // Close two: the still-ready consumer admits a fresh pipeline.
    // notice_seen is now true, so its proof goes straight to Ready —
    // but the STALE parked job still owns the physical main slot: the
    // successor's queue attempt is retained Busy (one dispatch only).
    rig.effects.recovery_pending.store(false, SeqCst);
    rig.check(ScriptedCheck::proved());
    rig.check(ScriptedCheck::proved());
    assert_eq!(rig.coordinator.ask(), AskReceipt::Submitted);
    rig.effects.wait_event("check");
    within("the successor's proof ran to the retained Busy", || {
        rig.coordinator.busy_retained() == 1
    });
    assert_eq!(rig.effects.dispatch.count(), 1);
    // The recovery fact changes: the parked stale job re-dispatches,
    // its identity-checked disposal drops the job (freeing the slot)
    // and rings the DURABLE completion fact, and only that successor
    // retry queues and dispatches — the slot authority decides.
    rig.effects.fire_recovery_wake();
    within("the stale job settled and the successor queued", || {
        rig.effects.dispatch.count() == 2
    });
    assert!(
        rig.effects.dispatch.run_one(),
        "the fixture runs the successor's job"
    );
    rig.effects.wait_event("hide");
    assert_eq!(rig.effects.count("hide"), 1, "exactly the successor hid");
    assert_eq!(rig.effects.quits.load(SeqCst), 0, "no quit anywhere");
}
