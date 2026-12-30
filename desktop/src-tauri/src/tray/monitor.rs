// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Linux tray's owned loss monitor (WI-914, ADR 0073, NOTE 2213): one
//! bounded watcher that observes the session bus so a standing tray proof
//! can never silently outlive its facts. On a caller-owned [`Connection`]
//! — retained for the monitor's whole life, never a default session — it
//! installs every subscription *first* and only then counts as started
//! ([`start`]); a setup that fails or overruns its bound leaves nothing
//! trusted behind. It then feeds one typed [`MonitorEvent`] per observed
//! fact to the owner's [`EventSink`], send-and-return, in feed order,
//! serially, each before the next is processed: no event is dropped or
//! coalesced away, so no stale availability can hide behind a lost one.
//! The bus subscriptions and their shaping live in
//! [`super::monitor_bus`]; this module holds the event semantics and the
//! lifecycle.
//!
//! What is watched, and what each event means for the controller —
//! the exact integration semantics (the monitor holds no generation
//! policy of its own; the controller's portable policy stays the only
//! authority over capability truth):
//!
//! - The watcher's `org.kde.StatusNotifierWatcher` owner, through the
//!   bus's `NameOwnerChanged` filtered to that one name (the same shape
//!   ksni itself subscribes). Old owner present, new absent is
//!   [`MonitorEvent::WatcherGone`]; absent, then present is
//!   [`MonitorEvent::WatcherAppeared`] — a *recovery hint*, never a
//!   verified registration; present, then a *different* owner is
//!   [`MonitorEvent::WatcherReplaced`] — the direct replacement ksni's
//!   own loop never reports as a loss. All three demand fresh proof; the
//!   first two demand invalidation besides.
//! - The watcher's host word, two ways, because real watchers honour
//!   either: the `StatusNotifierHostRegistered` /
//!   `StatusNotifierHostUnregistered` signals
//!   ([`MonitorEvent::HostRegistered`] hints,
//!   [`MonitorEvent::HostUnregistered`] invalidates) and the bus's
//!   `PropertiesChanged` for the watcher's `IsStatusNotifierHostRegistered`
//!   ([`MonitorEvent::HostPropertyTrue`] hints;
//!   [`MonitorEvent::HostPropertyLost`] invalidates — a change to
//!   anything that is not an honest `true`, or an invalidated entry,
//!   voids the property's word). A property-only change needs no paired
//!   custom signal to be reported. Property *truth itself* is never read
//!   here — fresh host and item reads stay the probe's
//!   ([`super::probe`]), run by the controller.
//! - Any watch channel ending — signal or property stream failure or
//!   end, or the owned connection dying — ends the whole monitor with
//!   [`MonitorEvent::MonitorLost`] as the final event, naming which
//!   channel died. When more than one channel ends at once the reason
//!   names the first dead one the loop observed (poll order decides, so
//!   a dead connection usually surfaces as a single channel's end rather
//!   than [`MonitorLostReason::Connection`]); the demand is identical
//!   either way. Half-blind watching would let a standing proof look
//!   watched when it is not.
//!
//! Every demand is re-armed every cycle: a second loss after a recovery
//! demands invalidation exactly like the first — never one-shot. Nothing
//! here promotes availability from an event, reads or derives ksni's
//! stable id or its private instance counter, spawns a KSNI service, or
//! touches the bus outside its subscriptions; proofs are the probe's,
//! run by the controller only in its confirmed Primary state — this
//! monitor must be started (and stopped) only there. The lifecycle is
//! explicit and bounded: [`Monitor::stop`] ends the loop inside the
//! caller's bound, dropping the handle stops it too, and the stop path
//! makes no bus round trip at all.
//!
//! # The terminal/liveness handoff
//!
//! The event sink is the controller's own code, and if it panics the
//! watch thread dies with it — no [`MonitorEvent::MonitorLost`] can be
//! delivered through a sink that just failed. The monitor therefore
//! keeps an independent, sink-free terminal record:
//! [`Monitor::terminal`] reads, non-blocking, the outcome the watch
//! thread recorded as it left (intentional stop, natural end, or
//! [`MonitorTerminal::UnexpectedExit`]), and [`Monitor::live`] answers,
//! non-blocking, whether the watch is still running at all. The
//! controller's required use: treat an unexpected exit — and any
//! `live() == false` that is not its own stop request — as an observation
//! loss exactly like a delivered [`MonitorEvent::MonitorLost`]:
//! invalidate the cached capability and every queued permit, request the
//! hidden-window reveal, and start a new monitor before trusting any
//! further proof. A dead observer must never be read as ready or live.
//! The record is caught from the panic: that covers unwind builds only —
//! a panic-that-aborts (`panic = "abort"`) kills the whole process, where
//! no monitor state exists to read, and this limitation is accepted
//! honestly rather than papered over.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_lite::io::AsyncReadExt as _;
use futures_lite::stream::{Stream, StreamExt};
use zbus::Connection;

use super::monitor_bus::{setup as bus_setup, Feed, StreamKind, Ticked};

// The setup bound is the probe's own (`monitor_bus::SETUP_TIMEOUT`, =
// probe.rs `PROBE_TIMEOUT`); `monitor_bus::setup` races every
// subscription against it.

// How long `start` waits for the watch thread's ready verdict beyond the
// setup bound itself: the thread races that bound on the bus, then
// answers, so this only adds delivery slack for the verdict.
const SETUP_WAIT: Duration = Duration::from_millis(2500);

// How often a stopping `Monitor` checks whether its loop has ended, and
// the poll step while `start` waits for the ready verdict.
const STOP_POLL_STEP: Duration = Duration::from_millis(2);

/// The monitor's typed signals to its owner. Every variant states an
/// observed fact, never an availability claim; [`MonitorEvent::demand`]
/// states what the controller must do about it under its own generation
/// policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorEvent {
    /// The watcher's name gained an owner after absence. A recovery
    /// *hint*: request a fresh proof. This is never a verified
    /// registration — only the controller's own fresh probe verdict may
    /// publish anything.
    WatcherAppeared {
        /// The new owner's unique name, as observed on the bus.
        owner: zbus::names::OwnedUniqueName,
    },
    /// The watcher's name moved directly from one owner to another
    /// (old present, new present, different). ksni's loop re-registers
    /// here silently and reports no loss; the old proof was proved
    /// against a watcher that no longer exists, so this invalidates and
    /// demands fresh proof, with the ksni handle left waiting — never a
    /// respawn.
    WatcherReplaced {
        /// The owner that was replaced.
        old: zbus::names::OwnedUniqueName,
        /// The owner that replaced it.
        new: zbus::names::OwnedUniqueName,
    },
    /// The watcher's name lost its owner: invalidate and demand fresh
    /// proof (which will honestly observe absence until it returns).
    WatcherGone,
    /// The watcher signalled a host registered. A hint, like
    /// [`MonitorEvent::WatcherAppeared`]: request a fresh proof; the
    /// host's word alone proves no registration.
    HostRegistered,
    /// The watcher signalled a host unregistered: invalidate and demand
    /// fresh proof.
    HostUnregistered,
    /// The watcher's `IsStatusNotifierHostRegistered` changed to an
    /// honest `true`. A hint, exactly like
    /// [`MonitorEvent::WatcherAppeared`]: request a fresh proof; a
    /// property's word alone proves no registration, and this is never
    /// an availability claim.
    HostPropertyTrue,
    /// The watcher's host property lost its word: it changed to anything
    /// that is not an honest `true` (`false`, or a value this adapter
    /// cannot honestly parse), or the watcher invalidated its cached
    /// value. Invalidate and demand fresh proof — the standing proof
    /// leaned on a word that is no longer affirmed.
    HostPropertyLost,
    /// A watch channel ended — signal or property stream failure or
    /// end, or the owned connection dying. The final event the monitor
    /// ever delivers: invalidate, and start a new monitor before
    /// trusting any further proof. Which channel died is named; when
    /// several die at once, the first dead one the loop observed is
    /// named. A dead connection usually surfaces here as a single
    /// channel's end rather than [`MonitorLostReason::Connection`].
    MonitorLost {
        /// The channel whose end ended the monitor.
        why: MonitorLostReason,
    },
}

/// What an event demands of the controller, every cycle it occurs. The
/// monitor never applies the demand — generations, reveals and
/// capability truth stay the controller's portable policy's alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Demand {
    /// Invalidate any standing proof now, then request a fresh proof
    /// under the controller's current generation. The same demand again
    /// after a recovery: never one-shot.
    InvalidateAndRecheck,
    /// Request a fresh proof; nothing standing is claimed invalid by
    /// this event. A hint, not a verified registration.
    Recheck,
    /// Invalidate now; the monitor itself is gone. Start a new monitor —
    /// on a connection that still lives — before any further proof is
    /// trusted.
    InvalidateAndRestartMonitor,
}

impl MonitorEvent {
    /// The demand this event carries, per the semantics in the module
    /// documentation.
    pub fn demand(&self) -> Demand {
        match self {
            Self::WatcherAppeared { .. } | Self::HostRegistered | Self::HostPropertyTrue => {
                Demand::Recheck
            }
            Self::WatcherReplaced { .. }
            | Self::WatcherGone
            | Self::HostUnregistered
            | Self::HostPropertyLost => Demand::InvalidateAndRecheck,
            Self::MonitorLost { .. } => Demand::InvalidateAndRestartMonitor,
        }
    }
}

/// Why the monitor ended: which watch channel died.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorLostReason {
    /// The watcher-owner watch ended: watcher loss and direct
    /// replacement can no longer be seen.
    OwnerWatch,
    /// The host-property watch ended: host property changes and
    /// invalidations can no longer be seen.
    PropertiesWatch,
    /// The host-signal watch ended: host registration signals can no
    /// longer be seen.
    HostWatch,
    /// Every watch ended at once — the owned connection is gone.
    Connection,
}

/// Why the watch could not be installed. Fixed honest words, never raw
/// bus error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupFailure {
    /// A subscription did not finish within the setup bound.
    Timeout,
    /// The session bus would not give the watch, or the watch thread
    /// could not be brought up.
    BusError,
}

impl SetupFailure {
    /// The fixed user-facing words for a setup failure.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Timeout => "the tray monitor's watch did not start in its time",
            Self::BusError => "the tray monitor's session-bus watch could not start",
        }
    }
}

/// The event sink: send and return, never wait — the monitor's loop runs
/// alone on its thread, and a blocking sink would stall every later
/// event behind it. Called in feed order, serially; the sink must not
/// re-enter the monitor. A panicking sink kills the watch thread; the
/// independent terminal record ([`Monitor::terminal`],
/// [`Monitor::live`]) is how the controller observes that.
pub type EventSink = Arc<dyn Fn(MonitorEvent) + Send + Sync>;

/// A pure owner-change and host-signal/property classification: the bus
/// names a watcher or host generation move, the monitor names the fact.
/// `None → None` is no fact (the bus never sends it; if it ever did, it
/// says nothing).
pub(crate) fn classify(feed: Feed) -> Option<MonitorEvent> {
    match feed {
        Feed::OwnerChanged { old, new } => match (old, new) {
            (Some(old), Some(new)) => Some(MonitorEvent::WatcherReplaced { old, new }),
            (Some(_), None) => Some(MonitorEvent::WatcherGone),
            (None, Some(owner)) => Some(MonitorEvent::WatcherAppeared { owner }),
            (None, None) => None,
        },
        Feed::HostSignal { registered: true } => Some(MonitorEvent::HostRegistered),
        Feed::HostSignal { registered: false } => Some(MonitorEvent::HostUnregistered),
        Feed::HostProperty { affirmed: true } => Some(MonitorEvent::HostPropertyTrue),
        Feed::HostProperty { affirmed: false } => Some(MonitorEvent::HostPropertyLost),
    }
}

/// The terminal outcome of a started monitor's watch thread, recorded by
/// the thread itself as it left — independent of the event sink, whose
/// failure may have been the cause. Read with [`Monitor::terminal`] and
/// [`Monitor::live`]; the controller's required use is documented on the
/// module and on those methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorTerminal {
    /// The owner's intentional stop (a `stop()` call, or the handle
    /// being dropped) took effect: the loop ended because the owner
    /// asked it to. Not an observation loss.
    Stopped,
    /// The watch ended on its own — a channel ended, the feeds ended, or
    /// the connection died — and the final
    /// [`MonitorEvent::MonitorLost`] was (or was about to be)
    /// delivered through the sink. An observation loss the controller
    /// may already know through that event.
    Ended,
    /// The watch thread exited unexpectedly — most plausibly the event
    /// sink panicked. No [`MonitorEvent::MonitorLost`] could be
    /// delivered, and no further delivery can ever begin: the
    /// controller must invalidate its cached capability and every
    /// queued permit, request the hidden-window reveal, and start a new
    /// monitor before trusting any further proof. Never read a monitor
    /// in this state as ready or live.
    UnexpectedExit,
}

/// The sink-free terminal record: one written slot, written once by the
/// watch thread as it left, read non-blocking by the owner. A plain
/// mutex over an option — no async, no second task, no bus.
#[derive(Debug, Clone)]
struct TerminalSlot(Arc<Mutex<Option<MonitorTerminal>>>);

impl TerminalSlot {
    fn shared() -> Self {
        Self(Arc::new(Mutex::new(None)))
    }

    /// Records the outcome the watch thread ended with: a panic (an
    /// unwind out of the loop — unwind builds only; a `panic = "abort"`
    /// build kills the process, where nothing can be recorded) is an
    /// [`MonitorTerminal::UnexpectedExit`]; a normal exit is a
    /// [`MonitorTerminal::Stopped`] when the owner had asked for a stop
    /// and otherwise a natural [`MonitorTerminal::Ended`]. Pure, so the
    /// handoff's decision table is testable without a bus.
    pub(crate) fn record(slot: &TerminalSlot, stopped: bool, result: &thread::Result<()>) {
        let outcome = match result {
            Err(_) => MonitorTerminal::UnexpectedExit,
            Ok(()) if stopped => MonitorTerminal::Stopped,
            Ok(()) => MonitorTerminal::Ended,
        };
        // A poisoned lock can only mean a reader panicked mid-read; the
        // recorded truth inside is still the truth to keep.
        *slot.0.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(outcome);
    }

    /// The recorded outcome, if the thread has left.
    fn read(&self) -> Option<MonitorTerminal> {
        *self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

/// What the loop is waiting on: the stop mail, the next tick, or the end
/// of every channel at once (each channel announces its own end first; a
/// plain end is the test doubles' shape and means the whole observation
/// went away).
enum Wait {
    Stop,
    Tick(Ticked),
    Done,
}

/// The monitor's loop: take one tick at a time, deliver its event before
/// looking at the next, and end at the first stop, the first dead
/// channel, or the end of every channel. The stop flag is checked before
/// every delivery, so once a stop is requested no delivery can begin —
/// a stop that arrives while a sink call is already running lets that
/// one delivery finish, as it must (it began before the stop). Generic
/// over the tick stream so tests drive the same loop with doubles;
/// production passes [`bus_setup`]'s merged stream.
async fn run<S>(
    mut feeds: S,
    sink: EventSink,
    stopped: Arc<AtomicBool>,
    stop_read: &mut async_io::Async<UnixStream>,
) where
    S: Stream<Item = Ticked> + Unpin,
{
    let mut byte = [0u8; 1];
    loop {
        if stopped.load(Ordering::Acquire) {
            break;
        }
        // Synchronously probe the non-blocking stop mailbox before polling `feeds`:
        // `async_io::Async::read` may yield `Pending` once before observing EOF/byte.
        loop {
            match std::io::Read::read(&mut stop_read.get_ref(), &mut byte) {
                Ok(_) => return,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return,
            }
        }
        let wait = futures_lite::future::or(
            // The stop mail: one byte, or the write end's EOF when the
            // handle is dropped. A broken mailbox counts as a stop: no
            // delivery may begin after the owner side is gone.
            async {
                let _ = stop_read.read(&mut byte).await;
                Wait::Stop
            },
            async { feeds.next().await.map_or(Wait::Done, Wait::Tick) },
        )
        .await;
        match wait {
            Wait::Stop => break,
            Wait::Done => {
                deliver(
                    &sink,
                    &stopped,
                    MonitorEvent::MonitorLost {
                        why: MonitorLostReason::Connection,
                    },
                );
                break;
            }
            Wait::Tick(Ticked::Ended(kind)) => {
                deliver(
                    &sink,
                    &stopped,
                    MonitorEvent::MonitorLost {
                        why: match kind {
                            StreamKind::Owner => MonitorLostReason::OwnerWatch,
                            StreamKind::Properties => MonitorLostReason::PropertiesWatch,
                            StreamKind::Host => MonitorLostReason::HostWatch,
                        },
                    },
                );
                break;
            }
            Wait::Tick(Ticked::Feed(feed)) => {
                if let Some(event) = classify(feed) {
                    deliver(&sink, &stopped, event);
                }
            }
        }
    }
}

/// One delivery: skipped whole once a stop is requested, otherwise
/// send-and-return before the loop looks at anything else.
fn deliver(sink: &EventSink, stopped: &AtomicBool, event: MonitorEvent) {
    if stopped.load(Ordering::Acquire) {
        return;
    }
    sink(event);
}

/// A started monitor: the explicit handle owning the watch's lifetime.
/// Dropping it stops the loop; [`Monitor::stop`] stops it and waits for
/// the thread, bounded by the caller's own bound. The stop path makes no
/// bus round trip: the watch's match rules are the connection's, and the
/// bus drops them when the connection closes. The terminal record is
/// independent of the event sink — see the module's terminal handoff
/// section for the controller's required use.
pub struct Monitor {
    stopped: Arc<AtomicBool>,
    /// The stop mail's write end: one byte ends the loop, dropping this
    /// end ends it by EOF.
    stop_mail: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
    terminal_slot: TerminalSlot,
}

impl Monitor {
    /// Non-blocking liveness: `true` only while the watch thread is
    /// still running, no stop has been requested, and no terminal
    /// outcome has been recorded. `false` is not yet a diagnosis — read
    /// [`Monitor::terminal`] for it — but a controller that finds the
    /// monitor not live without having stopped it must treat the
    /// observation as lost (invalidate, reveal, restart) and must never
    /// read a not-live monitor as ready.
    pub fn live(&self) -> bool {
        self.terminal_slot.read().is_none()
            && !self.stopped.load(Ordering::Acquire)
            && !self
                .thread
                .as_ref()
                .is_some_and(|thread| thread.is_finished())
    }

    /// The recorded terminal outcome, if the watch thread has left:
    /// [`MonitorTerminal::Stopped`] for the owner's own stop,
    /// [`MonitorTerminal::Ended`] for a watch that ended on its own,
    /// [`MonitorTerminal::UnexpectedExit`] for a thread that died
    /// without being asked — the case where no
    /// [`MonitorEvent::MonitorLost`] can have reached the sink. The
    /// read never blocks.
    pub fn terminal(&self) -> Option<MonitorTerminal> {
        self.terminal_slot.read()
    }

    /// Signals the loop to stop, then waits up to `bound` for the watch
    /// thread to end, answering with the terminal it recorded:
    /// [`MonitorTerminal::Stopped`] when the intentional stop took
    /// effect inside the bound, [`MonitorTerminal::Ended`] or
    /// [`MonitorTerminal::UnexpectedExit`] when the thread had left on
    /// its own before (or while) the stop arrived, and `None` when the
    /// bound ran out first — the thread is then left detached, already
    /// told to stop and unable to begin a further delivery, but its
    /// outcome is simply not (yet) known. `bound` is the caller's own
    /// quit budget, not a constant of this module.
    pub fn stop(mut self, bound: Duration) -> Option<MonitorTerminal> {
        self.halt();
        let started = Instant::now();
        while started.elapsed() < bound {
            match self.thread.as_ref() {
                None => break,
                Some(thread) if thread.is_finished() => {
                    if let Some(thread) = self.thread.take() {
                        let _ = thread.join();
                    }
                    break;
                }
                Some(_) => {}
            }
            thread::sleep(STOP_POLL_STEP);
        }
        self.terminal_slot.read()
    }

    /// The stop signal itself: flag first, then the byte. Flag first so
    /// a delivery that races the byte cannot begin after the stop.
    fn halt(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(mail) = self.stop_mail.as_ref() {
            // One byte into a socketpair buffer: never blocks, and a
            // broken mailbox is harmless — the flag already governs.
            let _ = (&*mail).write_all(&[0]);
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // Dropping the handle is a stop: the loop ends by the flag and
        // the mail's EOF, and the thread is left to finish on its own.
        self.halt();
    }
}

/// Starts the monitor on the caller's connection: installs every
/// subscription first (bounded by the shared setup bound —
/// `monitor_bus::SETUP_TIMEOUT`, the probe's own), and only a full
/// `Ok` return means the
/// watch is up and fresh proofs may be trusted from here on. A failed or
/// timed-out start leaves nothing watching, delivers nothing, and
/// answers with fixed words, never raw bus text. Call this only in the
/// controller's confirmed Primary state, with a connection the caller
/// keeps alive: the monitor retains a clone, but the watch dies with the
/// connection, and its [`MonitorEvent`]s are only as live as it is.
/// From here on, the controller must keep reading [`Monitor::live`] and
/// [`Monitor::terminal`] alongside the event sink: an unexpectedly dead
/// watch (a sink that panicked, most plausibly) delivers nothing, and
/// only this handoff can say so.
pub fn start(connection: &Connection, sink: EventSink) -> Result<Monitor, SetupFailure> {
    let stopped = Arc::new(AtomicBool::new(false));
    let terminal_slot = TerminalSlot::shared();
    // The stop mailbox: a socketpair so the loop can wait on feeds and
    // stop with one primitive — a byte or the write end's EOF — with no
    // bus round trip and no extra dependency.
    let (stop_mail, stop_read) = UnixStream::pair().map_err(|_| SetupFailure::BusError)?;
    let stop_read = async_io::Async::new(stop_read).map_err(|_| SetupFailure::BusError)?;
    let (verdict_tx, verdict_rx) = mpsc::channel();
    let watch = {
        let connection = connection.clone();
        let stopped_for_loop = Arc::clone(&stopped);
        let stopped_for_record = Arc::clone(&stopped);
        let terminal_slot_for_thread = terminal_slot.clone();
        thread::Builder::new()
            .name("tray-monitor".into())
            .spawn(move || {
                // The monitor's thread runs on the async-io executor
                // zbus itself drives here, exactly like the accepted
                // portal watch: the loop ends when the feed ends or the
                // stop mail answers, and the thread ends with it. The
                // unwind catch is what keeps a panicking sink from
                // dying unobserved: the catch covers unwind builds
                // only — a `panic = "abort"` build kills the process,
                // where nothing can be recorded (stated honestly in
                // the module documentation).
                let result = panic::catch_unwind(AssertUnwindSafe(|| {
                    zbus::block_on(async move {
                        let feeds = match bus_setup(&connection).await {
                            Ok(feeds) => feeds,
                            Err(failure) => {
                                let _ = verdict_tx.send(Err(failure));
                                return;
                            }
                        };
                        let _ = verdict_tx.send(Ok(()));
                        let mut mail = stop_read;
                        run(feeds, sink, stopped_for_loop, &mut mail).await;
                    })
                }));
                TerminalSlot::record(
                    &terminal_slot_for_thread,
                    stopped_for_record.load(Ordering::Acquire),
                    &result,
                );
            })
            .map_err(|_| SetupFailure::BusError)?
    };
    // Bounded wait for the ready verdict. On timeout the half-started
    // thread is stopped eagerly — the loop it may still enter reads the
    // mail before it can deliver anything, so a timed-out start leaks
    // neither a watch nor an event.
    let waited = Instant::now();
    loop {
        match verdict_rx.recv_timeout(STOP_POLL_STEP.max(Duration::from_millis(20))) {
            Ok(Ok(())) => {
                return Ok(Monitor {
                    stopped,
                    stop_mail: Some(stop_mail),
                    thread: Some(watch),
                    terminal_slot,
                });
            }
            Ok(Err(failure)) => {
                let mut monitor = Monitor {
                    stopped,
                    stop_mail: Some(stop_mail),
                    thread: Some(watch),
                    terminal_slot,
                };
                monitor.halt();
                return Err(failure);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if waited.elapsed() < SETUP_WAIT => continue,
            Err(_) => {
                let mut monitor = Monitor {
                    stopped,
                    stop_mail: Some(stop_mail),
                    thread: Some(watch),
                    terminal_slot,
                };
                monitor.halt();
                return Err(SetupFailure::Timeout);
            }
        }
    }
}

#[cfg(test)]
#[path = "monitor_tests.rs"]
mod tests;
