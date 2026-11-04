// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! One underlying native read run (WI-796): the worker thread, the answer it makes
//! once for every consumer that joined it, and the close that discards a late answer.
//!
//! The run is the coalescing unit's engine room: the registry (`read_registry`) maps a
//! key to one run, and every consumer's interest hangs off the run's own small state —
//! never the registry's lock (B85: no Core read, delivery or channel send under it).
//! The worker dispatches the real read outside every lock; the answer is made once and
//! handed to each consumer that joined before it landed. A run a lock or a quit closed
//! delivers nothing: its answer, made after the close, is dropped at once, and its
//! tokens — each joined consumer's own and the underlying read's — were tripped by the
//! closer (B79, B84).

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::error::CoreError;

use crate::reads::{Dispatcher, ReadAnswer, ReadKind};

/// How long an interest's wait may hang before it gives up looking: a generous
/// deadlock guard and nothing else (B85). An answer, a trip or a close decides what a
/// wait returns — never the clock (GOTCHA-332).
pub const HANG_GUARD: Duration = Duration::from_secs(120);

/// The read worker's stack: the operation threads' own 8 MiB (the reads build the same
/// reports over `kubectl` children).
const READ_STACK_BYTES: usize = 8 << 20;

/// The threads that trip cancelled read tokens: `CancellationToken::cancel` runs
/// callbacks on the tripping thread, so no lock holder or reading thread ever trips
/// one inline (B85).
pub const CANCEL_THREAD: &str = "read-cancel";

/// One run's answer, made once and shared by every joined consumer: the read's own
/// typed result, the read's own error, or the run's own failure to run at all (a
/// panicked read, a thread that could not start) — never a fabricated report. The
/// error is shared because `CoreError` does not clone per consumer.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// The read made its answer: the result, or the read's own error.
    Made(Result<ReadAnswer, Arc<CoreError>>),
    /// The read itself failed to run: the panic's message or the thread error, never
    /// shown as a cluster answer.
    Failed(String),
    /// This interest went before any answer existed (its consumer cancelled or left,
    /// and it was the interest the channel belonged to). Wakes its wait at once; the
    /// wait answers `Cancelled`, never a report.
    Gone,
}

/// What an interest's wait ends with.
#[derive(Debug)]
pub enum Answer {
    /// The run made its answer for every consumer that joined it.
    Made(Outcome),
    /// This interest's own token tripped first: its consumer gave the interest up.
    Cancelled,
    /// The run closed with no answer for anyone — a lock or a quit landed mid-read,
    /// and any answer it made later was discarded.
    Discarded,
}

/// One joiner of an in-flight run: its channel and its own token, so the closer trips
/// both the underlying read and every consumer waiting on it in one sweep (B79, B84).
struct Joiner {
    id: u64,
    sender: Sender<Outcome>,
    token: CancellationToken,
}

/// The run's shared state: who is joined, the answer once made, and whether a lock or
/// a quit closed the run.
struct State {
    joiners: Vec<Joiner>,
    next_id: u64,
    result: Option<Outcome>,
    closed: bool,
}

/// One underlying read: created by the registry for a key's first consumer, joined by
/// every later consumer of the same key, removed once its last interest goes.
pub struct Run {
    target: String,
    kind: ReadKind,
    /// The dispatch seam: the real Core reads, or a test's fixture reader.
    dispatcher: Arc<dyn Dispatcher>,
    /// The underlying read's own token: tripped when the last interest goes (the read
    /// ends with its consumers) or a lock or a quit closes the run (B79).
    token: CancellationToken,
    state: Mutex<State>,
}

impl Run {
    /// The run for `target`/`kind`, not yet started.
    pub fn new(target: String, kind: ReadKind, dispatcher: Arc<dyn Dispatcher>) -> Self {
        Run {
            target,
            kind,
            dispatcher,
            token: CancellationToken::new(),
            state: Mutex::new(State {
                joiners: Vec::new(),
                next_id: 0,
                result: None,
                closed: false,
            }),
        }
    }

    /// The underlying read's token, for the closer and the last interest's owner.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One consumer joins: its channel and its own token stay with the run, so a
    /// closer trips them with the rest (B84: the registry checks admission and
    /// registers under one hold, and this runs inside that hold). A run a lock closed
    /// registers nobody. Every joiner counts — a consumer that joins an already-made
    /// answer is a real interest too: it is registered like any other, so the run
    /// lives until its actual last interest goes, and that consumer receives the
    /// made answer at once.
    pub fn register(&self, token: CancellationToken) -> Option<(u64, Receiver<Outcome>)> {
        let mut state = self.lock();
        if state.closed {
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        let (sender, receiver) = channel();
        let made = state.result.clone();
        state.joiners.push(Joiner {
            id,
            sender: sender.clone(),
            token,
        });
        drop(state);
        if let Some(result) = made {
            let _ = sender.send(result);
        }
        Some((id, receiver))
    }

    /// One consumer's interest went: its entry leaves, and its channel comes back so
    /// the caller can hand it a `Gone` (outside every lock). `true` when it was the
    /// last interest — the run retires with it.
    pub fn release(&self, id: u64) -> (bool, Option<Sender<Outcome>>) {
        let mut state = self.lock();
        let at = state.joiners.iter().position(|joiner| joiner.id == id);
        let gone = at.map(|at| state.joiners.remove(at).sender);
        (state.joiners.is_empty(), gone)
    }

    /// Close for a lock or a quit: no answer lands after this, and every token goes —
    /// each joined consumer's own and the underlying read's, whose Core-side checks
    /// drop any kubeconfig copy that raced the lock (B84). Called under the registry's
    /// hold; nothing is sent and no token trips here. The callers get the tokens to
    /// trip and every joined consumer's channel, so they can wake the waits
    /// explicitly — a blocked receive ends at once, on the close's own say-so and not
    /// on how sender drops happen to order — outside every guard.
    pub fn close(&self) -> (Vec<CancellationToken>, Vec<Sender<Outcome>>) {
        let mut state = self.lock();
        state.closed = true;
        let mut tokens: Vec<CancellationToken> =
            state.joiners.iter().map(|j| j.token.clone()).collect();
        let wake: Vec<Sender<Outcome>> = state
            .joiners
            .drain(..)
            .map(|joiner| joiner.sender)
            .collect();
        tokens.push(self.token.clone());
        (tokens, wake)
    }

    /// Start the run's worker on a thread of its own, outside every lock (B85).
    pub fn spawn(self: &Arc<Self>) {
        let run = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("native-read".into())
            .stack_size(READ_STACK_BYTES)
            .spawn(move || worker(run));
        if let Err(e) = spawned {
            // No thread: the run fails instead of hanging every consumer on it.
            self.deliver(Outcome::Failed(format!(
                "could not start the read's thread: {e}"
            )));
        }
    }

    /// The worker's end: the outcome goes once to every consumer joined before it
    /// landed, each a real interest that now holds its copy. A closed run delivers
    /// nothing — its answer is dropped here, the late-result discard — and its
    /// receivers see the close instead. The joiners' entries stay (their interests
    /// still hold the run, and a later one going hands its channel a `Gone`).
    fn deliver(&self, outcome: Outcome) {
        let senders = {
            let mut state = self.lock();
            if state.closed {
                return;
            }
            state.result = Some(outcome.clone());
            state
                .joiners
                .iter()
                .map(|joiner| joiner.sender.clone())
                .collect::<Vec<_>>()
        };
        for sender in senders {
            let _ = sender.send(outcome.clone());
        }
    }
}

/// The run's worker: dispatch the read once, then deliver. A panicked read is caught
/// and delivered as the run's own failure — never a fabricated report, never a hung
/// consumer. The dispatcher's error already arrives shared (`Arc<CoreError>`, WI-801's
/// coalesced open), so it moves through whole — no second wrap, no clone of an
/// unclonable error.
fn worker(run: Arc<Run>) {
    let made = panic::catch_unwind(AssertUnwindSafe(|| {
        run.dispatcher.read(&run.target, run.kind, &run.token)
    }));
    let outcome = match made {
        Ok(Ok(answer)) => Outcome::Made(Ok(answer)),
        Ok(Err(shared)) => Outcome::Made(Err(shared)),
        Err(payload) => Outcome::Failed(panic_text(&payload)),
    };
    run.deliver(outcome);
}

/// A panic payload's own text, as `ops` reports one: the `&str`/`String` a panic
/// carries, or a plain word when it carries neither.
fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "the read panicked".into()
    }
}

/// Trip `token` on a short-lived thread of its own: `cancel` runs callbacks on the
/// tripping thread, so a lock's sweep and an interest's release never trip inline
/// (B85). Fire-and-forget — whoever needs the trip to have HAPPENED before going on
/// uses [`trip_all`]. No thread after three tries (thread exhaustion): trip here
/// rather than not at all, as the operations' own tripper does — the callbacks'
/// contract (signal a child, defer slow work) bounds what runs on this thread.
pub fn trip(token: CancellationToken) {
    spawn_cancel(token);
}

/// Trip every token and WAIT for the trips: `cancel` runs callbacks on the tripping
/// thread, so when this returns, every token has tripped and every callback has run
/// — a lock's pause can claim "nothing materializes after me" only on these terms.
/// The caller may hold the machine mutex here (the lock hook does); what must hold is
/// that nothing the callbacks do acquires or waits on that mutex — Core's cancel
/// callbacks and this registry's release hooks never touch the machine — and that no
/// registry or run guard is held across the trips: `pause_and_cancel` releases its
/// hold before calling. A reading thread re-entering here (the vault's missing-key
/// shape) cannot deadlock, for the trip threads take none of those locks either.
/// Spawn-refusal retry and its last resort are [`trip`]'s.
pub fn trip_all(tokens: Vec<CancellationToken>) {
    let mut trips = Vec::with_capacity(tokens.len());
    for token in tokens {
        // A `None` already tripped inline (the last resort): nothing to wait for.
        if let Some(trip) = spawn_cancel(token) {
            trips.push(trip);
        }
    }
    for trip in trips {
        let _ = trip.join();
    }
}

/// Spawn the token's trip on its own thread, three tries; `None` only when every
/// spawn was refused, and then the token was tripped inline (the last resort above).
fn spawn_cancel(token: CancellationToken) -> Option<thread::JoinHandle<()>> {
    for _ in 0..3 {
        if let Ok(trip) = thread::Builder::new().name(CANCEL_THREAD.into()).spawn({
            let token = token.clone();
            move || token.cancel()
        }) {
            return Some(trip);
        }
        thread::yield_now();
    }
    let _ = panic::catch_unwind(AssertUnwindSafe(|| token.cancel()));
    None
}
