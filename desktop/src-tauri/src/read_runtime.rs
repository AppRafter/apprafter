// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! One underlying native read (WI-796, WI-806): one worker, one result, and the
//! interests sharing it. A files-store lock removes foreground interests only;
//! notifier interests keep the same read and result. Admission stamps belong to
//! interests and the registry, not to a second read-generation engine here.
//!
//! Registration and close bookkeeping can run under the registry's guard. They
//! return deliveries and cancellation tokens to their caller: no callback, send or
//! Core read runs under either guard. The worker also delivers outside its guard.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::error::CoreError;

use crate::read_interest::InterestClass;
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};

/// A deadlock guard, never a rule deciding which answer a consumer accepts.
pub const HANG_GUARD: Duration = Duration::from_secs(120);
const READ_STACK_BYTES: usize = 8 << 20;

/// Cancellation callbacks run on their own threads (B85).
pub const CANCEL_THREAD: &str = "read-cancel";

/// The underlying read's result, shared whole; failures to run are not reports.
#[derive(Debug, Clone)]
pub enum Outcome {
    Made(Result<ReadAnswer, Arc<CoreError>>),
    Failed(String),
    /// This interest left; wake its receiver without manufacturing a report.
    Gone,
}

/// What an interest's wait ends with.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Answer {
    Made(Outcome),
    Cancelled,
    Discarded,
}

struct Joiner {
    id: u64,
    sender: Sender<Outcome>,
    token: CancellationToken,
    class: InterestClass,
}

struct State {
    joiners: Vec<Joiner>,
    next_id: u64,
    result: Option<Outcome>,
    closed: bool,
}

/// Registration's channel and any already-made answer. The registry sends `ready`
/// only after releasing its own guard, just as the worker delivers outside guards.
pub(crate) struct Joined {
    pub(crate) id: u64,
    pub(crate) receiver: Receiver<Outcome>,
    pub(crate) ready: Option<(Sender<Outcome>, Outcome)>,
}

/// One target×kind read, retained until its last actual interest leaves.
pub struct Run {
    target: String,
    kind: ReadKind,
    dispatcher: Arc<dyn Dispatcher>,
    token: CancellationToken,
    state: Mutex<State>,
}

impl Run {
    pub fn new(target: String, kind: ReadKind, dispatcher: Arc<dyn Dispatcher>) -> Self {
        Self {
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

    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The registry checks admission and registers under one hold (B84). Every
    /// join counts, including a join of a result already made for a notifier.
    pub(crate) fn register(
        &self,
        class: InterestClass,
        token: CancellationToken,
    ) -> Option<Joined> {
        let mut state = self.lock();
        if state.closed {
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        let (sender, receiver) = channel();
        let ready = state.result.clone().map(|result| (sender.clone(), result));
        state.joiners.push(Joiner {
            id,
            sender,
            token,
            class,
        });
        Some(Joined {
            id,
            receiver,
            ready,
        })
    }

    /// Remove one interest and return its wake channel. The last one retires the
    /// run; the registry trips the underlying token outside its guard.
    pub fn release(&self, id: u64) -> (bool, Option<Sender<Outcome>>) {
        let mut state = self.lock();
        let at = state.joiners.iter().position(|joiner| joiner.id == id);
        let gone = at.map(|at| state.joiners.remove(at).sender);
        (state.joiners.is_empty(), gone)
    }

    /// Close both classes. Return all tokens and wakes without invoking them.
    pub fn close(&self) -> (Vec<CancellationToken>, Vec<Sender<Outcome>>) {
        let mut state = self.lock();
        state.closed = true;
        let mut tokens: Vec<_> = state.joiners.iter().map(|j| j.token.clone()).collect();
        let wake = state.joiners.drain(..).map(|j| j.sender).collect();
        tokens.push(self.token.clone());
        (tokens, wake)
    }

    /// Files-store lock: notifier interests, the read and its result stay intact.
    /// An empty run closes and returns its underlying token as well.
    pub(crate) fn close_foreground(&self) -> (Vec<CancellationToken>, Vec<Sender<Outcome>>, bool) {
        let mut state = self.lock();
        let mut tokens = Vec::new();
        let mut wake = Vec::new();
        let mut kept = Vec::new();
        for joiner in state.joiners.drain(..) {
            if joiner.class == InterestClass::Foreground {
                tokens.push(joiner.token);
                wake.push(joiner.sender);
            } else {
                kept.push(joiner);
            }
        }
        state.joiners = kept;
        let empty = state.joiners.is_empty();
        if empty {
            state.closed = true;
            tokens.push(self.token.clone());
        }
        (tokens, wake, empty)
    }

    /// Start exactly once, outside the registry guard. A spawn failure wakes every
    /// joiner with the typed run failure rather than leaving a hung interest.
    pub fn spawn(self: &Arc<Self>) {
        let run = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("native-read".into())
            .stack_size(READ_STACK_BYTES)
            .spawn(move || worker(run));
        if let Err(e) = spawned {
            self.deliver(Outcome::Failed(format!(
                "could not start the read's thread: {e}"
            )));
        }
    }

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
                .map(|j| j.sender.clone())
                .collect::<Vec<_>>()
        };
        for sender in senders {
            let _ = sender.send(outcome.clone());
        }
    }
}

fn worker(run: Arc<Run>) {
    let made = panic::catch_unwind(AssertUnwindSafe(|| {
        run.dispatcher
            .read(&run.target, run.kind.clone(), &run.token)
    }));
    let outcome = match made {
        Ok(Ok(answer)) => Outcome::Made(Ok(answer)),
        Ok(Err(shared)) => Outcome::Made(Err(shared)),
        Err(payload) => Outcome::Failed(panic_text(&*payload)),
    };
    run.deliver(outcome);
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "the read panicked".into()
    }
}

/// Fire-and-forget cancellation on its own thread. Callers requiring a completed
/// trip use `trip_all`; neither function may run under a registry or run guard.
pub fn trip(token: CancellationToken) {
    spawn_cancel(token);
}

/// Wait for every trip. The shell may hold its lock-machine mutex: callbacks must
/// not acquire that mutex, while their registry release hooks run freely (B85).
pub fn trip_all(tokens: Vec<CancellationToken>) {
    let mut trips = Vec::with_capacity(tokens.len());
    for token in tokens {
        if let Some(trip) = spawn_cancel(token) {
            trips.push(trip);
        }
    }
    for trip in trips {
        let _ = trip.join();
    }
}

/// The existing three-attempt fallback: if spawning fails, trip inline rather
/// than leave the read alive. Callback work is bounded by its existing contract.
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
