// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The controller's production bridge to the accepted siblings (WI-915,
//! ADR 0073): the two contracts the controller and its worker share, and
//! their production impls. [`Face`] is every native ask the serialized
//! worker drives — each one operation, whole-operation bounded, answered
//! by the accepted [`NativeIo`] over one owned `Connection` (the same
//! uniquely identified connection across re-registrations) or the
//! accepted [`Monitor`] for the watch. [`Observer`] is the watch
//! liveness the Shell-facing paths read: non-blocking, no bus, the
//! accepted [`Monitor`]'s own sink-free handoff. [`bounded_watch`] races
//! every await against its whole budget in fixed slices so the owner's
//! liveness guard runs DURING busy IO — a dead watch or a stop is
//! observed mid-operation with a defined bound, not only when the queue
//! is idle. Nothing here holds a policy generation or a permit: truth
//! stays the policy's.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zbus::Connection;

use crate::tray::contract::{ActionSink, LossSink, Presentation};
use crate::tray::monitor::{self, EventSink, Monitor};
use crate::tray::native_io::{
    NativeIo, ProofOutcome, ShutdownOutcome, SpawnOutcome, UpdateOutcome,
};
use crate::tray::policy::{PreflightFact, ProofFact};
use crate::PRODUCT_NAME;

/// Fixed honest words: the owned session-bus connection did not come up.
pub(crate) const WORDS_NO_BUS: &str = "the session bus could not be reached in this session";

/// The watch's liveness as the controller asks it: non-blocking, no bus.
/// The production witness is the accepted [`Monitor`]; tests inject a
/// double. `stop` ends the watch bounded — the worker's stop path only,
/// and only after the slot has been released (never under a shared lock).
pub(crate) trait Observer: Send + Sync {
    /// `true` only while the watch is running, unstopped and unterminal.
    fn observation_live(&self) -> bool;
    /// Ends the watch, waiting up to `bound` (worker-side only).
    fn stop(self: Arc<Self>, bound: Duration);
}

impl Observer for Monitor {
    fn observation_live(&self) -> bool {
        Monitor::live(self)
    }

    fn stop(self: Arc<Self>, bound: Duration) {
        // The one owner drops its reference here, so the watch ends bounded.
        if let Ok(monitor) = Arc::try_unwrap(self) {
            let _ = Monitor::stop(monitor, bound);
        }
    }
}

/// Every native ask the serialized worker drives. Each method is one
/// operation, raced whole against the caller's budget by [`bounded_watch`]
/// (the accepted IO clamps to its own caps too). The production impl is
/// [`NativeFace`]; tests inject a deterministic double.
pub(crate) trait Face: Send {
    /// Whether a usable ksni handle is retained (updates are possible).
    fn presenting(&self) -> bool;
    /// The one bounded connect of the owned session-bus connection,
    /// idempotent: `true` once the retained connection stands.
    async fn connect(&mut self, budget: Duration) -> bool;
    /// Installs the loss observer on the owned connection — every
    /// subscription first, before any verdict is trusted. The fixed
    /// words name a failed or timed-out install honestly.
    fn install_observer(&mut self, sink: EventSink) -> Result<Arc<dyn Observer>, &'static str>;
    /// Observes the watcher and host as a portable fact.
    async fn preflight(&mut self, budget: Duration) -> PreflightFact;
    /// Proves this process's own item, folded against the anchor.
    async fn own_item_proof(&mut self, budget: Duration) -> ProofOutcome;
    /// The one spawn ask — the attempt is spent by this call itself.
    async fn spawn(
        &mut self,
        presentation: Presentation,
        sink: ActionSink,
        on_loss: Option<LossSink>,
        budget: Duration,
    ) -> SpawnOutcome;
    /// One bounded coalesced update.
    async fn update(&self, presentation: Presentation, budget: Duration) -> UpdateOutcome;
    /// The one shutdown ask — the handle is consumed, once.
    async fn shutdown(&mut self, budget: Duration) -> ShutdownOutcome;
}

/// The production face: the accepted [`NativeIo`] over one owned
/// [`Connection`], created here once and retained for the whole run —
/// the same uniquely identified connection across every re-registration.
pub(crate) struct NativeFace {
    io: NativeIo,
    connection: Option<Connection>,
}

impl NativeFace {
    /// Builds the face over the accepted stable id and this process's
    /// own pid; nothing happens until an operation is asked for.
    pub(crate) fn new() -> Self {
        Self {
            io: NativeIo::new(PRODUCT_NAME.to_lowercase(), std::process::id()),
            connection: None,
        }
    }
}

impl Face for NativeFace {
    fn presenting(&self) -> bool {
        self.io.has_handle()
    }

    async fn connect(&mut self, budget: Duration) -> bool {
        if self.connection.is_some() {
            return true;
        }
        match bounded_watch(budget, Duration::ZERO, Connection::session(), &mut || {}).await {
            Timed::Reply(Ok(connection)) => {
                self.connection = Some(connection);
                true
            }
            _ => false,
        }
    }

    fn install_observer(&mut self, sink: EventSink) -> Result<Arc<dyn Observer>, &'static str> {
        let Some(connection) = self.connection.as_ref() else {
            return Err(WORDS_NO_BUS);
        };
        monitor::start(connection, sink)
            .map(|monitor| Arc::new(monitor) as Arc<dyn Observer>)
            .map_err(|failure| failure.reason())
    }

    async fn preflight(&mut self, budget: Duration) -> PreflightFact {
        let Some(connection) = self.connection.as_ref() else {
            return PreflightFact::Unknown {
                reason: WORDS_NO_BUS,
            };
        };
        self.io.preflight(connection, budget).await
    }

    async fn own_item_proof(&mut self, budget: Duration) -> ProofOutcome {
        let Some(connection) = self.connection.as_ref() else {
            return ProofOutcome::Anchored(ProofFact::Unknown {
                reason: WORDS_NO_BUS,
            });
        };
        self.io.own_item_proof(connection, budget).await
    }

    async fn spawn(
        &mut self,
        presentation: Presentation,
        sink: ActionSink,
        on_loss: Option<LossSink>,
        budget: Duration,
    ) -> SpawnOutcome {
        self.io.spawn(presentation, sink, on_loss, budget).await
    }

    async fn update(&self, presentation: Presentation, budget: Duration) -> UpdateOutcome {
        self.io.update(presentation, budget).await
    }

    async fn shutdown(&mut self, budget: Duration) -> ShutdownOutcome {
        self.io.shutdown(budget).await
    }
}

/// The racer's two answers: the operation's own reply, or the whole
/// budget won. A timeout drops the operation future — cancellation is
/// always reported, never papered over.
pub(crate) enum Timed<T> {
    Reply(T),
    TimedOut,
}

/// Races the whole operation against `budget`, waking every `slice` to
/// run `guard` DURING the await — the bounded-latency liveness guard for
/// busy IO. A zero slice skips the guard (a quick operation needs none).
/// The guard's work must stay pure locks and wakeup bits: it runs on the
/// serialized worker's thread while the native future is parked.
pub(crate) async fn bounded_watch<T, F>(
    budget: Duration,
    slice: Duration,
    fut: F,
    guard: &mut dyn FnMut(),
) -> Timed<T>
where
    F: Future<Output = T>,
{
    let mut fut = pin!(fut);
    let deadline = Instant::now() + budget;
    if slice.is_zero() {
        // No guard was asked for: one race against the whole budget.
        let attempt = async { Timed::Reply(fut.await) };
        let woke = async {
            async_io::Timer::after(budget).await;
            Timed::TimedOut
        };
        return futures_lite::future::or(attempt, woke).await;
    }
    loop {
        let now = Instant::now();
        if now >= deadline {
            guard();
            return Timed::TimedOut;
        }
        let step = slice.min(deadline - now);
        let attempt = {
            let fut = fut.as_mut();
            async move { Timed::Reply(fut.await) }
        };
        let woke = async {
            async_io::Timer::after(step).await;
            Timed::TimedOut
        };
        match futures_lite::future::or(attempt, woke).await {
            Timed::Reply(reply) => return Timed::Reply(reply),
            Timed::TimedOut => guard(),
        }
    }
}
