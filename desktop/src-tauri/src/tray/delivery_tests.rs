// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real A+B integration fixtures for the tray delivery (WI-928): every
//! fixture drives the ACTUAL spawned runner thread through the real
//! start/wake/install/stop paths with scripted fact sources and seams —
//! no parallel scheduler, no mirror-only enum tests. Gates release on
//! assertion failure (release-on-drop opens them even while an
//! assertion unwinds); every wait is hang-guard bounded, so a timeout
//! is an observed failure, never a pass. The exact-time fixture uses
//! the AUTHORITATIVE projection — `Freshness::fresh_targets(&info,
//! now_ms)` — judged by the very same `Sample::Facts` instant, never a
//! hand-filled set or a copied TTL rule. No fixture ever joins: bounded
//! observation only, and the owner's drop detaches honestly.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use apprafter_core::status::Health;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse, TrayCapability};

use super::{FactSource, HintSink, InstallError, Sample, TrayDelivery};
use crate::notifier::cycle::freshness::{Freshness, NotifierSnapshot};
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::policy::{Permit, ProofFact};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck, NativeSeam};
use crate::tray::refresh_presenter::Emblem;
use crate::tray::runner::{
    Completion, NoThread, Phase, StartError, TerminalCause, TerminalState, TrayWake,
};

/// A longer-than-every-hang-guard interval: wake-stepped fixtures stay
/// exact because no backstop drain can interfere.
const IDLE_INTERVAL: Duration = Duration::from_secs(60);
/// A short positive backstop for the periodic fixtures.
const SHORT_INTERVAL: Duration = Duration::from_millis(40);
/// Every bounded wait's guard; exceeding it is a failure, not patience.
const HANG_GUARD: Duration = Duration::from_secs(5);
/// House polling step for states that publish no notification.
const POLL_STEP: Duration = Duration::from_millis(2);

struct Gate {
    open: Mutex<bool>,
    signal: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(false),
            signal: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self) {
        let mut open = self.lock();
        *open = true;
        drop(open);
        self.signal.notify_all();
    }

    fn wait(&self) {
        let mut open = self.lock();
        let deadline = Instant::now() + HANG_GUARD;
        while !*open {
            let now = Instant::now();
            assert!(now < deadline, "the gate stayed closed past the hang guard");
            let (woken, _) = self
                .signal
                .wait_timeout(open, deadline - now)
                .unwrap_or_else(PoisonError::into_inner);
            open = woken;
        }
    }
}

struct ReleaseOnDrop(Arc<Gate>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

struct Counter {
    n: Mutex<usize>,
    signal: Condvar,
}

impl Counter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            n: Mutex::new(0),
            signal: Condvar::new(),
        })
    }

    fn bump(&self) {
        let mut n = self.n.lock().unwrap_or_else(PoisonError::into_inner);
        *n += 1;
        drop(n);
        self.signal.notify_all();
    }

    fn get(&self) -> usize {
        *self.n.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for(&self, at_least: usize) -> usize {
        let mut n = self.n.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + HANG_GUARD;
        while *n < at_least {
            let now = Instant::now();
            assert!(
                now < deadline,
                "count {} never reached {} within the hang guard",
                *n,
                at_least
            );
            let (woken, _) = self
                .signal
                .wait_timeout(n, deadline - now)
                .unwrap_or_else(PoisonError::into_inner);
            n = woken;
        }
        *n
    }
}

/// Bounded polling for states that publish no notification of their
/// own (capability flips, hook progress): a hang-guard timeout fails.
fn wait_until(mut cond: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + HANG_GUARD;
    while !cond() {
        assert!(
            Instant::now() < deadline,
            "{what} never happened within the hang guard"
        );
        thread::sleep(POLL_STEP);
    }
}

/// Bounded observation after a stop: retries the honest incomplete
/// outcomes within the hang guard; NEVER joins (`join_blocking` is not
/// re-exposed on the delivery) — the owner's later drop detaches.
fn observe_until_finished(delivery: &mut TrayDelivery) {
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        match delivery.observe_within(Duration::from_millis(200)) {
            Completion::ClosureFinished | Completion::Joined(_) | Completion::NoThread(_) => return,
            Completion::ThreadPending | Completion::TimedOut => {
                assert!(
                    Instant::now() < deadline,
                    "the loop never finished within the hang guard"
                );
            }
        }
    }
}

/// Counts its own drops: captured descriptor state must be RECLAIMED
/// guard-free, not merely stopped.
struct Sentinel(Arc<AtomicUsize>);

impl Drop for Sentinel {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// One scripted seam the fixture fully controls: the recorded capability
/// answer, optional gates that park `set_presentation` /
/// `cached_capability` / `stop_request` mid-call, optional panics, an
/// optional wake re-entered from inside the native calls, and a drop
/// sentinel proving guard-free reclamation. Every knob is settable
/// through the shared `Arc` (interior mutability only).
struct ScriptedSeam {
    core: Mutex<SeamCore>,
    presentations: Arc<Counter>,
    present_enters: Arc<Counter>,
    stops: Arc<Counter>,
    capability_reads: Arc<Counter>,
    cap_enters: Arc<Counter>,
    present_gate: Mutex<Option<Arc<Gate>>>,
    cap_gate: Mutex<Option<Arc<Gate>>>,
    stop_gate: Mutex<Option<Arc<Gate>>>,
    stop_panics: AtomicBool,
    re_wake: Mutex<Option<TrayWake>>,
    dropped: Arc<AtomicUsize>,
}

struct SeamCore {
    capability: TrayCapability,
    last: Option<Presentation>,
}

impl Drop for ScriptedSeam {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl ScriptedSeam {
    fn new(capability: TrayCapability) -> Arc<Self> {
        Arc::new(Self {
            core: Mutex::new(SeamCore {
                capability,
                last: None,
            }),
            presentations: Counter::new(),
            present_enters: Counter::new(),
            stops: Counter::new(),
            capability_reads: Counter::new(),
            cap_enters: Counter::new(),
            present_gate: Mutex::new(None),
            cap_gate: Mutex::new(None),
            stop_gate: Mutex::new(None),
            stop_panics: AtomicBool::new(false),
            re_wake: Mutex::new(None),
            dropped: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn set_capability(&self, capability: TrayCapability) {
        self.core
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .capability = capability;
    }

    fn set_present_gate(&self, gate: Arc<Gate>) {
        *self
            .present_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    fn set_cap_gate(&self, gate: Arc<Gate>) {
        *self.cap_gate.lock().unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    fn set_stop_gate(&self, gate: Arc<Gate>) {
        *self
            .stop_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    fn set_re_wake(&self, wake: TrayWake) {
        *self.re_wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    /// The view's `badge.unknown` of the last delivered presentation:
    /// the honest observable the freshness boundary flips.
    fn last_view_unknown(&self) -> Option<bool> {
        let core = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        core.last.as_ref().map(|p| p.view().badge.unknown)
    }

    /// The last delivered presentation, cloned.
    fn last_presentation(&self) -> Option<Presentation> {
        self.core
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last
            .clone()
    }
}

/// The concrete scripted seam AND its trait-object twin for install —
/// both point at the same allocation; the fixture keeps the typed Arc
/// for assertions and configuration.
fn scripted(capability: TrayCapability) -> (Arc<ScriptedSeam>, Arc<dyn NativeSeam>) {
    let seam = ScriptedSeam::new(capability);
    let seam_dyn: Arc<dyn NativeSeam> = Arc::clone(&seam) as _;
    (seam, seam_dyn)
}

fn valid_emblem() -> Emblem {
    Emblem::new(2, 2, vec![0; 2 * 2 * 4]).expect("a 2x2 RGBA emblem is valid")
}

fn hint_sink(counter: Arc<Counter>, panic_flag: Option<Arc<AtomicBool>>) -> HintSink {
    Arc::new(move || {
        counter.bump();
        if let Some(flag) = &panic_flag {
            if flag.load(Ordering::SeqCst) {
                panic!("the scripted hint unwinds");
            }
        }
    })
}

fn silent_hint() -> HintSink {
    hint_sink(Counter::new(), None)
}

/// What a queued-now source answers once its queue is empty.
enum End {
    /// Keep answering the last instant: steady state, no new facts.
    RepeatLast,
    /// The source is gone: the next sample ends the loop.
    #[allow(dead_code)]
    SourceGone,
}

fn queued_source(queue: Arc<Mutex<VecDeque<u64>>>, end: End) -> FactSource {
    Box::new(move || {
        let now_ms = {
            let mut q = queue.lock().unwrap_or_else(PoisonError::into_inner);
            match q.pop_front() {
                Some(now_ms) => now_ms,
                None => match end {
                    End::RepeatLast => q.back().copied().unwrap_or_default(),
                    End::SourceGone => return Sample::SourceGone,
                },
            }
        };
        facts_sample(now_ms)
    })
}

/// The authoritative sample body: one fresh published generation,
/// judged at the very instant returned with it.
fn facts_sample(now_ms: u64) -> Sample {
    Sample::Facts {
        now_ms,
        snapshot: Some(projected_snapshot(
            "prod",
            60_000,
            now_ms.saturating_sub(1_000),
            now_ms,
        )),
        badge: true,
        menu: LockMenu::Eligible,
    }
}

fn pulse(
    target: &str,
    enabled: bool,
    checked_at: Option<u64>,
    approvals: Option<u32>,
) -> TargetPulse {
    TargetPulse {
        target: target.to_string(),
        health: Health::Unknown,
        approvals,
        approvals_unknown_reason: None,
        reach: None,
        platform_version: None,
        checked_at,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

/// The AUTHORITATIVE fixture generation: the info and cadences go
/// through `Freshness::fresh_targets(&info, now_ms)` exactly as the
/// runtime's own publication answers — never a hand-filled fresh set.
fn projected_snapshot(
    target: &str,
    cadence: u64,
    checked_at: u64,
    now_ms: u64,
) -> NotifierSnapshot {
    let info = NotifierInfo {
        state: NotifierState::Running,
        targets: vec![pulse(target, true, Some(checked_at), Some(1))],
    };
    let freshness = Freshness::Current(BTreeMap::from([(target.to_string(), cadence)]));
    let fresh = freshness.fresh_targets(&info, now_ms);
    NotifierSnapshot {
        info,
        fresh_targets: fresh,
    }
}

/// Installs a concrete scripted seam's trait-object twin through the
/// handle, with the fixture's hint.
fn install_seam(
    handle: &super::DeliveryHandle,
    seam_dyn: &Arc<dyn NativeSeam>,
    hint: &HintSink,
) -> Result<(), InstallError> {
    handle.install(seam_dyn, valid_emblem(), hint)
}

impl NativeSeam for ScriptedSeam {
    fn set_presentation(&self, presentation: Presentation) {
        self.present_enters.bump();
        if let Some(gate) = self
            .present_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            gate.wait();
        }
        self.core
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last = Some(presentation);
        self.presentations.bump();
        if let Some(wake) = self
            .re_wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            wake.wake();
        }
    }

    fn cached_capability(&self) -> TrayCapability {
        self.cap_enters.bump();
        if let Some(gate) = self
            .cap_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            gate.wait();
        }
        self.capability_reads.bump();
        self.core
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .capability
            .clone()
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        // Delivery fixtures never close-check; the honest scripted fact
        // is fixed, and no permit is ever minted here.
        Box::pin(std::future::ready(CloseCheck {
            fact: ProofFact::Unknown {
                reason: "delivery fixtures never close-check",
            },
            permit: None,
            origin: CheckOrigin::Current,
        }))
    }

    fn admits(&self, _permit: &Permit) -> bool {
        false
    }

    fn stop_request(&self) {
        if self.stop_panics.load(Ordering::SeqCst) {
            panic!("the scripted seam stop unwinds");
        }
        if let Some(gate) = self
            .stop_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            gate.wait();
        }
        self.stops.bump();
    }
}

#[test]
fn exact_time_projection_crosses_future_stamp_and_expires_strictly() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("the fresh delivery installs once");
    // Four authoritative instants around one stamp: strictly before it
    // (future — never fresh), just after it (fresh), EXACTLY three
    // cadences (still fresh — expiry is strict), and one millisecond
    // past it (expired). The SAME instant judges snapshot and view.
    const CADENCE: u64 = 60_000;
    let stamp = 1_000_000u64;
    let queue = Arc::new(Mutex::new(VecDeque::from([
        stamp - 1_000,
        stamp + 1_000,
        stamp + CADENCE * 3,
        stamp + CADENCE * 3 + 1,
    ])));
    delivery
        .start(Box::new({
            let queue = Arc::clone(&queue);
            move || {
                let now_ms = queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .expect("the fixture queued exactly four instants");
                Sample::Facts {
                    now_ms,
                    snapshot: Some(projected_snapshot("prod", CADENCE, stamp, now_ms)),
                    badge: true,
                    menu: LockMenu::Eligible,
                }
            }
        }))
        .expect("start");
    wake.wake();
    seam.presentations.wait_for(1);
    assert_eq!(
        seam.last_view_unknown(),
        Some(true),
        "a future stamp is never fresh"
    );
    wake.wake();
    seam.presentations.wait_for(2);
    assert_eq!(
        seam.last_view_unknown(),
        Some(false),
        "a fresh stamp counts"
    );
    wake.wake();
    seam.presentations.wait_for(3);
    assert_eq!(
        seam.last_view_unknown(),
        Some(false),
        "exactly three cadences old is still fresh"
    );
    wake.wake();
    seam.presentations.wait_for(4);
    assert_eq!(
        seam.last_view_unknown(),
        Some(true),
        "one millisecond past three cadences expires strictly"
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    assert_eq!(seam.presentations.get(), 4, "exactly the four instants ran");
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
}

#[test]
fn no_pulse_backstop_drains_stay_hint_silent() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(SHORT_INTERVAL);
    let handle = delivery.handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    // Pure periodic drains — not one wake() call — keep delivering the
    // unchanged presentation and NEVER hint: the identical stored
    // Unknown{None} alone yields none.
    seam.presentations.wait_for(3);
    assert_eq!(hints.get(), 0, "no capability change, no hint");
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    assert_eq!(seam.stops.get(), 1, "the accepted seam was stopped once");
}

#[test]
fn no_target_drains_deliver_a_view_without_capability_change() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(Box::new(|| {
            let info = NotifierInfo {
                state: NotifierState::Running,
                targets: vec![],
            };
            let fresh = Freshness::Unknown.fresh_targets(&info, 5_000);
            Sample::Facts {
                now_ms: 5_000,
                snapshot: Some(NotifierSnapshot {
                    info,
                    fresh_targets: fresh,
                }),
                badge: true,
                menu: LockMenu::Eligible,
            }
        }))
        .expect("start");
    wake.wake();
    seam.presentations.wait_for(1);
    let last = seam
        .last_presentation()
        .expect("a targetless generation still has a view");
    assert!(
        !last.view().status_line.is_empty(),
        "the no-targets answer is a valid presentation"
    );
    assert_eq!(hints.get(), 0, "no capability change, no hint");
    delivery.stop_request();
    observe_until_finished(&mut delivery);
}

#[test]
fn idle_uninstalled_drains_still_sample_bound_source() {
    let samples = Counter::new();
    let mut delivery = TrayDelivery::with_interval(SHORT_INTERVAL);
    delivery
        .start(Box::new({
            let samples = Arc::clone(&samples);
            move || {
                samples.bump();
                facts_sample(1_000)
            }
        }))
        .expect("start");
    let handle = delivery.handle();
    // No seam installed: the source is still sampled every backstop —
    // presentation needs a seam, source-lifetime detection does not.
    samples.wait_for(3);
    assert!(handle.installed_seam().is_none());
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
}

#[test]
fn uninstalled_source_gone_stops_and_invalidates() {
    let samples = Counter::new();
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    delivery
        .start(Box::new({
            let samples = Arc::clone(&samples);
            move || {
                samples.bump();
                if samples.get() == 1 {
                    facts_sample(1_000)
                } else {
                    Sample::SourceGone
                }
            }
        }))
        .expect("start");
    wake.wake();
    samples.wait_for(1);
    wake.wake();
    samples.wait_for(2);
    // SourceGone ends the loop WITHOUT any install; the hook fired, and
    // the already-bound marker wins over the closed admission.
    observe_until_finished(&mut delivery);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert!(handle.installed_seam().is_none());
    assert_eq!(
        wake.phase(),
        Phase::Closed(TerminalCause::DrainStop),
        "the source-gone cause is the recorded terminal truth"
    );
    assert_eq!(
        delivery.start(Box::new(|| Sample::SourceGone)),
        Err(StartError::AlreadyStarted),
        "already-bound wins over admission-closed"
    );
}

#[test]
fn installed_source_gone_stops_loop_and_stops_seam() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    let mut sample_count = 0usize;
    delivery
        .start(Box::new(move || {
            sample_count += 1;
            if sample_count == 1 {
                facts_sample(1_000)
            } else {
                Sample::SourceGone
            }
        }))
        .expect("start");
    wake.wake();
    seam.presentations.wait_for(1);
    wake.wake();
    seam.stops.wait_for(1);
    observe_until_finished(&mut delivery);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert_eq!(
        hints.get(),
        0,
        "Unknown{{None}} to Unknown{{None}} is no change"
    );
    assert_eq!(wake.phase(), Phase::Closed(TerminalCause::DrainStop));
    assert_eq!(wake.terminal_state(), TerminalState::Done);
}

#[test]
fn late_install_replays_then_current_facts() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let clock = Arc::new(AtomicUsize::new(1_000));
    delivery
        .start(Box::new({
            let clock = Arc::clone(&clock);
            move || {
                clock.fetch_add(1_000, Ordering::SeqCst);
                facts_sample(clock.load(Ordering::SeqCst) as u64)
            }
        }))
        .expect("start");
    wake.wake();
    wait_until(|| clock.load(Ordering::SeqCst) >= 2_000, "the first sample");
    assert_eq!(
        seam.presentations.get(),
        0,
        "nothing is presented before an install"
    );
    // The install asks a fresh drain, which replays the THEN-current
    // facts into the newly installed seam.
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install");
    seam.presentations.wait_for(1);
    assert!(
        seam.last_view_unknown().is_some(),
        "current facts were replayed"
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
}

#[test]
fn first_installed_capability_change_then_unknown_none_silence() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    wait_until(
        || handle.capability() == TrayCapability::Available,
        "the first installed read changes the exposed capability",
    );
    assert_eq!(
        hints.wait_for(1),
        1,
        "the first real change yields one hint"
    );
    // Repeated identical reads stay silent.
    wake.wake();
    seam.presentations.wait_for(2);
    assert_eq!(hints.get(), 1, "an unchanged capability never hints again");
    // A DIFFERENT read yields exactly one more hint — then silence.
    seam.set_capability(TrayCapability::Unavailable {
        reason: "the watcher went away".to_string(),
    });
    wake.wake();
    wait_until(
        || {
            handle.capability()
                == TrayCapability::Unavailable {
                    reason: "the watcher went away".to_string(),
                }
        },
        "the changed read is committed",
    );
    wake.wake();
    seam.presentations.wait_for(3);
    assert_eq!(hints.get(), 2, "exactly one hint per actual change");
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None },
        "terminal invalidation never revives"
    );
}

#[test]
fn one_time_slot_rejects_second_install_and_mid_sample_install() {
    let (_seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("the first install consumes the slot");
    assert_eq!(
        install_seam(&handle, &seam_dyn, &silent_hint()),
        Err(InstallError::AlreadyInstalled),
        "the occupied descriptor itself is the install marker"
    );
    // Mid-sample: the descriptor stays occupied, so the rejection is
    // immediate and honest while a drain is between the sample and its
    // commit.
    let sample_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&sample_gate));
    let entered = Counter::new();
    delivery
        .start(Box::new({
            let sample_gate = Arc::clone(&sample_gate);
            let entered = Arc::clone(&entered);
            move || {
                entered.bump();
                sample_gate.wait();
                facts_sample(1_000)
            }
        }))
        .expect("start");
    wake.wake();
    entered.wait_for(1);
    assert_eq!(
        install_seam(&handle, &seam_dyn, &silent_hint()),
        Err(InstallError::AlreadyInstalled),
        "mid-sample the slot is still occupied"
    );
    sample_gate.open();
    delivery.stop_request();
    observe_until_finished(&mut delivery);
}

#[test]
fn before_start_install_replays_after_start() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install before start is admitted");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    seam.presentations.wait_for(1);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the replay observes the real installed read"
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
}

#[test]
fn install_stop_race_rejects_or_stops_accepted_seam() {
    // Phase 1: stop BEFORE install rejects the late install, and the
    // rejected seam stays entirely the caller's.
    let stopped = TrayDelivery::with_interval(IDLE_INTERVAL);
    let stopped_handle = stopped.handle();
    stopped.stop_request();
    let (seam_a, seam_a_dyn) = scripted(TrayCapability::Available);
    let seam_a_drops = Arc::clone(&seam_a.dropped);
    assert_eq!(
        install_seam(&stopped_handle, &seam_a_dyn, &silent_hint()),
        Err(InstallError::Terminal),
        "a closed delivery never installs"
    );
    drop(stopped_handle);
    drop(stopped);
    drop(seam_a_dyn);
    drop(seam_a);
    assert_eq!(
        seam_a_drops.load(Ordering::SeqCst),
        1,
        "the rejected seam stays caller-owned"
    );
    // Phase 2: a COMMITTED install is always stopped by the hook.
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install");
    delivery.stop_request();
    assert_eq!(
        seam.stops.wait_for(1),
        1,
        "no accepted seam is left unstopped"
    );
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    drop(handle);
    drop(delivery);
    // Phase 3: a TRUE simultaneous install/stop — serialized by the core
    // mutex, both outcomes honest, the invariant exact either way.
    let (race_seam, race_seam_dyn) = scripted(TrayCapability::Available);
    let raced = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle_a = raced.handle();
    let handle_b = raced.handle();
    let seam_for_install = Arc::clone(&race_seam_dyn);
    let installer = {
        let handle = handle_a.clone();
        thread::spawn(move || install_seam(&handle, &seam_for_install, &silent_hint()))
    };
    let stopper = thread::spawn(move || raced.stop_request());
    let installed = installer.join().expect("the installer never panics");
    stopper.join().expect("the stop never panics");
    assert_eq!(
        race_seam.stops.get(),
        match installed {
            Ok(()) => {
                assert_eq!(
                    handle_b.capability(),
                    TrayCapability::Unknown { reason: None }
                );
                1
            }
            Err(InstallError::Terminal) => 0,
            Err(other) => panic!("a fresh delivery can only reject with Terminal, got {other:?}"),
        },
        "either the hook stopped the accepted seam, or the install was refused"
    );
    assert_eq!(
        race_seam.dropped.load(Ordering::SeqCst),
        0,
        "the surviving handles keep the seam alive"
    );
}

#[test]
fn spawn_failure_via_real_start_invalidates_permanently() {
    let samples = Counter::new();
    let mut delivery = TrayDelivery::with_failing_spawn(SHORT_INTERVAL);
    let handle = delivery.handle();
    assert_eq!(
        delivery.start(Box::new({
            let samples = Arc::clone(&samples);
            move || {
                samples.bump();
                Sample::SourceGone
            }
        })),
        Err(StartError::SpawnFailed),
        "the failure rode the real production start handling"
    );
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert!(handle.installed_seam().is_none());
    assert_eq!(
        delivery.observe_within(HANG_GUARD),
        Completion::NoThread(NoThread::SpawnFailed),
    );
    assert_eq!(samples.get(), 0, "no source call without a loop");
    assert_eq!(
        delivery.start(Box::new(|| Sample::SourceGone)),
        Err(StartError::AlreadyStarted),
        "the permanent bound marker survives the spawn failure"
    );
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let seam_drops = Arc::clone(&seam.dropped);
    assert_eq!(
        install_seam(&handle, &seam_dyn, &silent_hint()),
        Err(InstallError::Terminal),
        "no install after a failed start"
    );
    drop(handle);
    drop(delivery);
    drop(seam_dyn);
    drop(seam);
    assert_eq!(
        seam_drops.load(Ordering::SeqCst),
        1,
        "the rejected seam was only the caller's"
    );
}

#[test]
fn drain_panic_is_looppanic_done_with_seam_stopped() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install");
    let mut sample_count = 0usize;
    delivery
        .start(Box::new(move || {
            sample_count += 1;
            if sample_count == 1 {
                facts_sample(1_000)
            } else {
                panic!("the fixture source unwinds mid-delivery");
            }
        }))
        .expect("start");
    wake.wake();
    seam.presentations.wait_for(1);
    wake.wake();
    wait_until(
        || wake.phase() == Phase::Closed(TerminalCause::LoopPanic),
        "the loop's own catch closes the admission",
    );
    // A HEALTHY delivery hook: Done, seam stopped, capability invalid —
    // Failed is reserved for a hook failure, not a drain panic.
    assert_eq!(wake.terminal_state(), TerminalState::Done);
    assert_eq!(seam.stops.get(), 1);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    observe_until_finished(&mut delivery);
    assert_eq!(
        delivery.start(Box::new(|| Sample::SourceGone)),
        Err(StartError::AlreadyStarted),
        "the bound marker survives a drain panic"
    );
}

#[test]
fn hook_stop_panic_still_attempts_hint_and_records_failed() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    seam.stop_panics.store(true, Ordering::SeqCst);
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    wait_until(
        || handle.capability() == TrayCapability::Available,
        "the first read is committed",
    );
    assert_eq!(hints.get(), 1);
    delivery.stop_request();
    // Wait for the loop closure (and the terminal hook's `Failed` recording)
    // before asserting final state; `Running` is honest while the hook is
    // still unwinding the panic (matching hook_hint_panic_still_stops_seam_and_records_failed).
    observe_until_finished(&mut delivery);
    // The hook recorded the invalidation BEFORE the external calls,
    // attempted BOTH independently, and rethrew after both: Failed is
    // the honest record, and the capability never revives.
    assert_eq!(wake.terminal_state(), TerminalState::Failed);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert_eq!(hints.wait_for(2), 2, "the hint was still attempted");
    assert_eq!(wake.phase(), Phase::Closed(TerminalCause::StopRequested));
}

#[test]
fn hook_hint_panic_still_stops_seam_and_records_failed() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    let panic_flag = Arc::new(AtomicBool::new(true));
    install_seam(
        &handle,
        &seam_dyn,
        &hint_sink(hints.clone(), Some(panic_flag)),
    )
    .expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    // The drain's own hint panics after its commit: the loop catch
    // closes the admission, and the hook STILL attempts the seam stop
    // and the hint again, rethrowing afterwards.
    wait_until(
        || wake.phase() == Phase::Closed(TerminalCause::LoopPanic),
        "the panicking hint closes the admission",
    );
    // The phase closes BEFORE the terminal hook runs; `Running` is the
    // honest answer while the hook is still in progress. The bounded
    // completion observation returns only once the loop closure — and with
    // it the hook's `Failed` recording — has finished, so every hook-effect
    // assertion below reads final state, not a mid-callback snapshot.
    observe_until_finished(&mut delivery);
    assert_eq!(seam.stops.get(), 1, "the seam stop was still attempted");
    assert!(hints.get() >= 2, "the hint was attempted in drain and hook");
    assert_eq!(wake.terminal_state(), TerminalState::Failed);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
}

#[test]
fn late_capability_read_across_stop_cannot_resurrect() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let cap_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&cap_gate));
    seam.set_cap_gate(Arc::clone(&cap_gate));
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    seam.cap_enters.wait_for(1);
    // Stop lands while the drain is parked inside the native read; the
    // hook invalidates and stops the seam, then the gate opens and the
    // LATE Available answer is refused by the closed admission.
    delivery.stop_request();
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert_eq!(seam.stops.get(), 1);
    cap_gate.open();
    observe_until_finished(&mut delivery);
    wait_until(
        || wake.terminal_state() == TerminalState::Done,
        "the hook finished",
    );
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the late read cannot resurrect terminal availability"
    );
    assert_eq!(hints.get(), 0, "a refused read yields no hint");
}

#[test]
fn blocked_native_handoff_times_out_then_recovers() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let present_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&present_gate));
    seam.set_present_gate(Arc::clone(&present_gate));
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    seam.present_enters.wait_for(1);
    // The drain is parked inside set_presentation: the bounded budget
    // observes an honest incomplete outcome — never a teardown claim.
    assert_eq!(
        delivery.observe_within(Duration::from_millis(50)),
        Completion::TimedOut,
    );
    present_gate.open();
    seam.presentations.wait_for(1);
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert_eq!(wake.terminal_state(), TerminalState::Done);
}

#[test]
fn native_and_hint_reentry_asks_are_safe() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let mut delivery = TrayDelivery::with_interval(SHORT_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    let hint_counter = Arc::clone(&hints);
    seam.set_re_wake(wake.clone());
    let hint_wake = wake.clone();
    let hint: HintSink = Arc::new(move || {
        hint_wake.wake();
        hint_counter.bump();
    });
    install_seam(&handle, &seam_dyn, &hint).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    // Both native-method and hint callbacks re-enter `wake` with no
    // guard held: the loop keeps draining, the first committed change
    // hints, and everything ends cleanly.
    seam.presentations.wait_for(3);
    wait_until(
        || handle.capability() == TrayCapability::Available,
        "the commit landed",
    );
    assert!(
        hints.get() >= 1,
        "the first change hinted and re-entered wake"
    );
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    assert_eq!(seam.stops.get(), 1);
}

#[test]
fn permanent_bound_marker_rejects_replacement_mid_sample_and_after_failure() {
    // Mid-sample: the accepted source is OUT of its slot and executing;
    // the marker is checked without the source mutex, so the rejection
    // neither blocks nor replaces.
    let sample_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&sample_gate));
    let entered = Counter::new();
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let wake = delivery.wake_handle();
    delivery
        .start(Box::new({
            let sample_gate = Arc::clone(&sample_gate);
            let entered = Arc::clone(&entered);
            move || {
                entered.bump();
                sample_gate.wait();
                Sample::SourceGone
            }
        }))
        .expect("start");
    wake.wake();
    entered.wait_for(1);
    let replacement_calls = Counter::new();
    assert_eq!(
        delivery.start(Box::new({
            let replacement_calls = Arc::clone(&replacement_calls);
            move || {
                replacement_calls.bump();
                Sample::SourceGone
            }
        })),
        Err(StartError::AlreadyStarted),
        "the executing source is still the accepted binding"
    );
    assert_eq!(
        replacement_calls.get(),
        0,
        "the replacement is never called"
    );
    sample_gate.open();
    observe_until_finished(&mut delivery);
    // After a spawn failure the marker is equally permanent.
    let failed_samples = Counter::new();
    let mut failed = TrayDelivery::with_failing_spawn(IDLE_INTERVAL);
    assert_eq!(
        failed.start(Box::new({
            let failed_samples = Arc::clone(&failed_samples);
            move || {
                failed_samples.bump();
                Sample::SourceGone
            }
        })),
        Err(StartError::SpawnFailed),
    );
    assert_eq!(
        failed.start(Box::new(|| Sample::SourceGone)),
        Err(StartError::AlreadyStarted),
    );
    assert_eq!(failed_samples.get(), 0);
}

#[test]
fn stopped_before_start_binds_then_admission_closed() {
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    delivery.stop_request();
    let samples = Counter::new();
    assert_eq!(
        delivery.start(Box::new({
            let samples = Arc::clone(&samples);
            move || {
                samples.bump();
                Sample::SourceGone
            }
        })),
        Err(StartError::AdmissionClosed),
        "a stopped-before-start first start binds, then refuses"
    );
    assert_eq!(
        samples.get(),
        0,
        "the bound source of a closed delivery never runs"
    );
    assert_eq!(
        delivery.start(Box::new(|| Sample::SourceGone)),
        Err(StartError::AlreadyStarted),
        "already-bound wins over admission-closed"
    );
    assert_eq!(
        delivery.observe_within(HANG_GUARD),
        Completion::NoThread(NoThread::NeverStarted),
    );
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
}

#[test]
fn rejected_install_keeps_caller_ownership() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let seam_drops = Arc::clone(&seam.dropped);
    let hint_counter = Counter::new();
    let hint_dropped = Arc::new(AtomicUsize::new(0));
    let hint: HintSink = {
        let counter = Arc::clone(&hint_counter);
        let sentinel = Sentinel(Arc::clone(&hint_dropped));
        Arc::new(move || {
            let _ = &sentinel;
            counter.bump();
        })
    };
    let delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    delivery.stop_request();
    let seam_before = Arc::strong_count(&seam_dyn);
    assert_eq!(
        install_seam(&handle, &seam_dyn, &hint),
        Err(InstallError::Terminal),
    );
    assert_eq!(
        Arc::strong_count(&seam_dyn),
        seam_before,
        "the rejected seam gained no reference"
    );
    assert_eq!(
        hint_dropped.load(Ordering::SeqCst),
        0,
        "the rejected hint is still the caller's"
    );
    drop(handle);
    drop(delivery);
    drop(seam_dyn);
    drop(seam);
    drop(hint);
    assert_eq!(seam_drops.load(Ordering::SeqCst), 1);
    assert_eq!(
        hint_dropped.load(Ordering::SeqCst),
        1,
        "drops land guard-free"
    );
}

#[test]
fn stop_during_native_handoff_invalidates_and_restores_bookkeeping_only() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let present_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&present_gate));
    seam.set_present_gate(Arc::clone(&present_gate));
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    let hints = Counter::new();
    install_seam(&handle, &seam_dyn, &hint_sink(hints.clone(), None)).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    seam.present_enters.wait_for(1);
    // The presenter is OUT (parked inside the native handoff): the stop
    // still invalidates and stops the real seam from the descriptor.
    delivery.stop_request();
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert_eq!(seam.stops.get(), 1);
    assert!(
        handle.installed_seam().is_some(),
        "the owned seam access survives in the descriptor"
    );
    present_gate.open();
    seam.presentations.wait_for(1);
    observe_until_finished(&mut delivery);
    // The handoff completed, but its commit after terminal closure is
    // refused: the restore was presenter bookkeeping only, never
    // capability/admission.
    wait_until(
        || wake.terminal_state() == TerminalState::Done,
        "the hook finished",
    );
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the late commit cannot revive the terminal delivery"
    );
    assert_eq!(hints.get(), 0, "a refused commit yields no hint");
}

#[test]
fn capability_unknown_at_admission_close_before_hook_done() {
    let (seam, seam_dyn) = scripted(TrayCapability::Available);
    let stop_gate = Gate::new();
    let _release = ReleaseOnDrop(Arc::clone(&stop_gate));
    seam.set_stop_gate(Arc::clone(&stop_gate));
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let wake = delivery.wake_handle();
    install_seam(&handle, &seam_dyn, &silent_hint()).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    wake.wake();
    wait_until(
        || handle.capability() == TrayCapability::Available,
        "the exposed capability is Available",
    );
    // Drop on a helper thread: the drop closes the admission FIRST, then
    // the hook parks inside the scripted stop. The capability must read
    // terminal-honest Unknown{None} the whole time.
    let dropper = {
        let delivery = delivery;
        thread::spawn(move || drop(delivery))
    };
    wait_until(
        || handle.capability() == TrayCapability::Unknown { reason: None },
        "the capability flips at admission close, hook still running",
    );
    assert_eq!(
        seam.stops.get(),
        0,
        "the hook is demonstrably still inside its stop"
    );
    assert_eq!(
        wake.terminal_state(),
        TerminalState::Running,
        "a hook in progress is not a completed callback"
    );
    stop_gate.open();
    dropper
        .join()
        .expect("the drop returned after its terminal completed");
    wait_until(
        || wake.terminal_state() == TerminalState::Done,
        "the terminal completed",
    );
    assert_eq!(seam.stops.get(), 1);
    assert_eq!(wake.terminal_state(), TerminalState::Done);
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None },
        "the handle outlives the owner honestly"
    );
}

#[test]
fn handle_survives_owner_drop_and_state_drops_are_guard_free() {
    let (seam, seam_dyn) = scripted(TrayCapability::Unknown { reason: None });
    let seam_drops = Arc::clone(&seam.dropped);
    let mut delivery = TrayDelivery::with_interval(IDLE_INTERVAL);
    let handle = delivery.handle();
    let hint_dropped = Arc::new(AtomicUsize::new(0));
    let hint: HintSink = {
        let sentinel = Sentinel(Arc::clone(&hint_dropped));
        Arc::new(move || {
            let _ = &sentinel;
        })
    };
    install_seam(&handle, &seam_dyn, &hint).expect("install");
    delivery
        .start(queued_source(
            Arc::new(Mutex::new(VecDeque::from([1_000]))),
            End::RepeatLast,
        ))
        .expect("start");
    delivery.stop_request();
    observe_until_finished(&mut delivery);
    drop(delivery);
    // The handle alone now keeps the state — and the descriptor — alive:
    assert_eq!(
        handle.capability(),
        TrayCapability::Unknown { reason: None }
    );
    assert!(
        handle.installed_seam().is_some(),
        "the owned seam access outlives the owner"
    );
    assert_eq!(seam_drops.load(Ordering::SeqCst), 0);
    assert_eq!(hint_dropped.load(Ordering::SeqCst), 0);
    // Dropping the remaining references reclaims the descriptor's
    // captures guard-free: both sentinels fire exactly once.
    drop(handle);
    drop(seam_dyn);
    drop(seam);
    drop(hint);
    wait_until(
        || seam_drops.load(Ordering::SeqCst) == 1 && hint_dropped.load(Ordering::SeqCst) == 1,
        "the descriptor captures were reclaimed guard-free",
    );
}
