// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The runtime's terminal/owner foundation (WI-933): the private
//! [`EndSignal`] — two monotone facts, one hook slot, zero locks — and the
//! owned [`NotifierTrayOwner`] lease pairing the REAL exclusive service
//! with the runtime's SAME signal. Pure: no IO, thread, timer, wait,
//! dependency or unsafe.
//!
//! Phase discipline: admission (`closed`) and delivery readiness
//! (`delivery_ready`) are separate monotone atomics. `mark_closed`
//! publishes admission — Release, state only, never a callback. Only an
//! actual producer — quit after `control.quit` returns, the failed
//! wind-down after its inner hold releases — calls `release_delivery`,
//! which validates admission, publishes readiness by an AcqRel RMW, and
//! attempts delivery. The binder never changes readiness: its own RMW
//! rewrites the same value, so a registration cannot fire the hook ahead
//! of its producer's safe point — and because both sides' RMWs order in
//! the ONE ready atomic's modification order, no stale pair of reads can
//! strand a delivery. An invalid release before any mark invokes nothing.
//!
//! Delivery is at-most-once and honest: the CAS's winner alone invokes the
//! hook — no lock of this type exists, so the call runs outside every
//! caller-held guard — catches a panic and publishes `Panicked` truthfully;
//! the loser reports the observed state (`Running` is NOT a completed
//! delivery; `AlreadyBound` is NOT a failure count); observation also
//! distinguishes `Unbound`. Reentrant bind/quit/observe recurses into
//! nothing and waits on nothing: the slot is a `OnceLock`, every state is
//! a plain atomic read.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

use crate::notifier::service::NotifierService;

/// The native terminal hook's type: the shell's once-only teardown entry,
/// invoked at most once, outside every guard.
pub type TerminalHook = Arc<dyn Fn() + Send + Sync>;

/// Why a second registration answered no: the hook slot is once-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyBound;

/// The honest delivery fact an observer sees right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryObservation {
    /// No hook registered: nothing can deliver yet.
    Unbound,
    /// Hook bound, nothing delivered yet (no producer release, or a
    /// refused early release): zero invocations so far.
    Pending,
    /// The winner is inside the hook right now. NOT a completed delivery.
    Running,
    /// The hook returned exactly once, without panicking.
    Done,
    /// The hook panicked: caught, published truthfully, never retried.
    Panicked,
}

/// Why off-main startup access answered no owner (WI-933): the typed facts
/// only — never an unreachable primary variant, never a parsed reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerUnavailable {
    /// No exclusive fact yet — including a missing service beside a later
    /// primary sample (acquisition linearizes at the clone): retryable.
    Pending,
    /// The typed busy lock: another instance owns the notifier.
    SecondInstance,
    /// Terminal — quit asked or the scheduler failed: never again, even
    /// while the wind-down still retains the service.
    Ended,
}

/// The delivery state's one atomic byte: the bound variants' values.
const PENDING: u8 = 0;
const RUNNING: u8 = 1;
const DONE: u8 = 2;
const PANICKED: u8 = 3;

/// The runtime's ONE terminal signal (WI-933): admission and delivery
/// phase as two monotone atomics, the hook in one `OnceLock`, the delivery
/// state in one atomic byte. No mutex, no loop, no join — reentrancy is
/// safe by construction and observation never blocks a reader.
pub(super) struct EndSignal {
    /// Admission (monotone): a producer's `mark_closed` publishes it,
    /// Release, state only.
    closed: AtomicBool,
    /// Delivery phase (monotone): only the producer's `swap` ever writes
    /// `true`, only after admission validated; the binder's `fetch_or`
    /// rewrites the current value without changing it.
    delivery_ready: AtomicBool,
    /// The once-only hook slot.
    hook: OnceLock<TerminalHook>,
    /// The delivery state: `PENDING`, `RUNNING`, `DONE` or `PANICKED`.
    delivery: AtomicU8,
}

impl EndSignal {
    /// Pure construction: every fact at its initial value.
    pub(super) fn new() -> Self {
        Self {
            closed: AtomicBool::new(false),
            delivery_ready: AtomicBool::new(false),
            hook: OnceLock::new(),
            delivery: AtomicU8::new(PENDING),
        }
    }

    /// Admission (Release, state only, no callback): quit and the failed
    /// wind-down call it at their required points. Monotone.
    pub(super) fn mark_closed(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// The admission fact, Acquire: the lease's `live` and the owner
    /// acquisition's terminal check read exactly this.
    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// The producer's delivery point (WI-933): validates admission FIRST —
    /// an invalid release before any mark invokes nothing and publishes no
    /// readiness, and the caller reads the honest refusal — then publishes
    /// readiness by `swap(true, AcqRel)`: an RMW on the one ready atomic,
    /// ordered in its modification order against the binder's `fetch_or`;
    /// an RMW always reads the immediately preceding value there, so the
    /// two sides can never act as unrelated stale loads. Then attempts.
    pub(super) fn release_delivery(&self) -> DeliveryObservation {
        if !self.is_closed() {
            return self.observation();
        }
        self.delivery_ready.swap(true, Ordering::AcqRel);
        self.attempt()
    }

    /// The once-only registration. Tests READINESS, never admission, and
    /// NEVER changes it: `fetch_or(false)` rewrites the same value (the
    /// producer's `swap` stays the only false→true writer) yet sits ordered
    /// between the producer's swaps — second, it reads `true` and attempts
    /// here: a release that landed before the bind delivers, exactly once
    /// by the same CAS; first, the producer's Acquire RMW reads from this
    /// release RMW, so its attempt sees the `hook.set` sequenced before it.
    /// A bind before any release answers `Pending` with zero invocations.
    pub(super) fn bind(&self, hook: TerminalHook) -> Result<DeliveryObservation, AlreadyBound> {
        if self.hook.set(hook).is_err() {
            return Err(AlreadyBound);
        }
        if self.delivery_ready.fetch_or(false, Ordering::AcqRel) {
            return Ok(self.attempt());
        }
        Ok(self.observation())
    }

    /// The honest observation right now: `Unbound` without a hook,
    /// otherwise the delivery state — running is never `Done`.
    pub(super) fn observation(&self) -> DeliveryObservation {
        if self.hook.get().is_none() {
            return DeliveryObservation::Unbound;
        }
        self.observation_of(self.delivery.load(Ordering::Acquire))
    }

    fn observation_of(&self, state: u8) -> DeliveryObservation {
        match state {
            RUNNING => DeliveryObservation::Running,
            DONE => DeliveryObservation::Done,
            PANICKED => DeliveryObservation::Panicked,
            _ => DeliveryObservation::Pending,
        }
    }

    /// The one delivery attempt: the CAS's winner alone invokes the hook,
    /// catches its panic, publishes the truthful outcome; the loser reports
    /// the observed state. Without a hook (released but unbound) this is
    /// `Unbound` and changes nothing; the bind that follows delivers.
    fn attempt(&self) -> DeliveryObservation {
        let Some(hook) = self.hook.get() else {
            return DeliveryObservation::Unbound;
        };
        match self
            .delivery
            .compare_exchange(PENDING, RUNNING, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                let outcome = catch_unwind(AssertUnwindSafe(|| hook()));
                let state = if outcome.is_err() { PANICKED } else { DONE };
                self.delivery.store(state, Ordering::Release);
                self.observation_of(state)
            }
            Err(state) => self.observation_of(state),
        }
    }
}

/// The tray's owned lease (WI-933): the ACTUAL exclusive service and the
/// runtime's SAME end signal, paired only by the runtime's own successful
/// acquisition. `Clone` retains both — a competing open stays busy until
/// the last lease drops. No store IO, no runtime/Shell back-reference, no
/// public constructor, no store getter — and holding it promises only the
/// pairing: a terminal close after acquisition turns `live` false while
/// the service stays retained.
#[derive(Clone)]
pub struct NotifierTrayOwner {
    /// The retained exclusive service: the writer lock's RAII owner, held
    /// through Drop and every clone, never read for IO.
    _service: Arc<NotifierService>,
    /// The runtime's ONE signal, the same Arc the producers mark.
    ended: Arc<EndSignal>,
}

impl NotifierTrayOwner {
    /// The runtime's own pairing: the cloned real service with the ONE
    /// minted signal. Not nameable outside — no fabricated ownership.
    pub(super) fn pair(_service: Arc<NotifierService>, ended: Arc<EndSignal>) -> Self {
        Self { _service, ended }
    }

    /// The terminal admission fact, Acquire: no IO, no mutex, nothing
    /// sampled but the atomics. True through the pairing's own instant; a
    /// later close makes it false without ever revoking the held lock.
    pub fn live(&self) -> bool {
        !self.ended.is_closed()
    }
}
