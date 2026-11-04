// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native live-read registry (WI-796): the one shared table of in-flight reads,
//! the interests consumers hold in them, and the lock/quit seam.
//!
//! Consumers join by target and kind: the first join starts the underlying read, every
//! later join of the same key coalesces onto it and shares its answer (B79). Each
//! consumer's interest owns a cancellation token of its own; the underlying read ends
//! only when every interest is gone, or a lock or a quit closes admission (B79).
//!
//! The lock seam is B84's: admission is checked and the interest is registered under
//! the same registry hold, and a lock (or a quit) closes admission and every open run
//! under one hold, tripping every token — so no read can start for the locked app and
//! no answer can land after the lock. The tokens trip on threads of their own, outside
//! this and every other lock (B85): the vault's missing-key hook re-enters the shell
//! from a reading thread and takes the lock machine there, so nothing here may hold a
//! registry lock across a token's callbacks, a Core read, or a delivery.
//!
//! An unlock reopens admission on a new epoch, and every run is keyed by the epoch it
//! started in: nothing of a closed generation — no run, no shared answer, no interest
//! — can be joined again after an unlock or a store change's lock transition
//! (generation-safe reuse). Foreground reads are the desktop's: the notifier's own
//! reading (its FILES-versus-PROTECTED distinction, O-d1) belongs to its runtime slice
//! and is deliberately not cancelled here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::cancel::CancellationToken;

use crate::read_interest::Interest;
use crate::read_runtime::{trip, trip_all, Answer, Outcome, Run};
use crate::reads::{Dispatcher, ReadKind};

/// What one coalesced read is keyed by: the epoch it started in, its target's name,
/// and its kind. The epoch half keeps a run of one generation from ever answering in
/// another.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ReadKey {
    pub(crate) epoch: u64,
    pub(crate) target: String,
    pub(crate) kind: ReadKind,
}

/// The registry's shared state, under one short-lived lock.
struct Inner {
    /// A lock or a quit closed admission: no join starts anything until an unlock.
    paused: bool,
    /// Bumped on every close and every reopen; each run is keyed by the epoch it
    /// started in.
    epoch: u64,
    /// The in-flight reads, by key. A run leaves when its last interest goes, or with
    /// a close.
    runs: HashMap<ReadKey, Arc<Run>>,
    /// The dispatch seam every run reads through: the real Core reads, or a test's
    /// fixture reader.
    dispatcher: Arc<dyn Dispatcher>,
}

/// The native live-read registry: built once per app on the shell's own context
/// (`CoreReads`), driven by the lock machine's hook and, later, by the read commands.
pub struct Registry {
    inner: Mutex<Inner>,
}

/// Why a join was refused: admission is closed — the app is locked or quitting.
/// Nothing started, nothing decrypted: the refusal is the whole effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinError {
    /// Admission is closed (locked or quitting); join again after the unlock.
    Closed,
}

impl Registry {
    /// The registry over `dispatcher`: the real reads in the app, a fixture reader in
    /// tests.
    pub fn new(dispatcher: Arc<dyn Dispatcher>) -> Arc<Self> {
        Arc::new(Registry {
            inner: Mutex::new(Inner {
                paused: false,
                epoch: 0,
                runs: HashMap::new(),
                dispatcher,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Join `target`'s read of `kind`: a shared interest in the in-flight read, or a
    /// refused join (`Closed`) when admission is shut. B84: admission is checked and
    /// the interest registered under the same hold, so a lock landing between them
    /// finds this interest there to trip.
    pub fn join(self: &Arc<Self>, target: &str, kind: ReadKind) -> Result<Interest, JoinError> {
        let (key, run, fresh, id, receiver, token) = {
            let mut inner = self.lock();
            if inner.paused {
                return Err(JoinError::Closed);
            }
            let key = ReadKey {
                epoch: inner.epoch,
                target: target.to_string(),
                kind,
            };
            let (run, fresh) = match inner.runs.get(&key) {
                Some(run) => (Arc::clone(run), false),
                None => {
                    let run = Arc::new(Run::new(
                        key.target.clone(),
                        key.kind,
                        Arc::clone(&inner.dispatcher),
                    ));
                    inner.runs.insert(key.clone(), Arc::clone(&run));
                    (run, true)
                }
            };
            let token = CancellationToken::new();
            let Some((id, receiver)) = run.register(token.clone()) else {
                // Unreachable while both hold the registry's lock (a closed run left
                // the map with the close), but honest if it ever stops being so: no
                // interest in a closed read.
                return Err(JoinError::Closed);
            };
            (key, run, fresh, id, receiver, token)
        };
        // The worker starts outside the registry's hold (B85).
        if fresh {
            run.spawn();
        }
        // The interest's own trip is its give-up: whoever trips this token — the
        // consumer, a future read_cancel command — releases the interest through the
        // registration, outside every lock. Dropped with the interest if the trip
        // never comes (then the interest's own going releases it).
        let trip_registry = Arc::clone(self);
        let trip_key = key.clone();
        let trip_run = Arc::clone(&run);
        let trip_link = token.on_cancel(move || {
            trip_registry.release_interest(&trip_key, &trip_run, id);
        });
        Ok(Interest::new(
            id,
            key,
            token,
            trip_link,
            receiver,
            run,
            Arc::clone(self),
        ))
    }

    /// A lock or a quit: admission closes and every in-flight read stops, in one
    /// registry hold (B84) — no join after it starts anything (so no target secret or
    /// kubeconfig can materialize for the locked app), and every run closes at once,
    /// so an answer made after this is discarded at acceptance. The caller MAY hold
    /// the machine mutex here (the lock hook does); what must hold is that nothing
    /// below acquires or waits on it — the release hooks and Core's own cancel
    /// callbacks never touch the machine — and that the registry's and runs' guards
    /// are released before anything trips or is sent: they are, under this hold and
    /// again after it. It RETURNS ONLY AFTER every collected token has actually
    /// tripped: prompt cancellation, not eventual — an in-flight read's own Core-side
    /// checks (a cancel that landed before the store is asked, a racing copy removed
    /// at once, B84) are certain by the time the caller goes on. A waiter already
    /// blocked in its receive is woken explicitly, before the trips, outside every
    /// guard; the vault's missing-key hook can re-enter the shell from a reading
    /// thread and take the lock machine without a deadlock (B85).
    ///
    /// After the trips, the dispatcher's shared-access generations retire too
    /// (B83) — outside this and every other guard: the pool's in-flight opens are
    /// cancelled, their results dropped, and the next join opens in the new
    /// generation. A fixture dispatcher's default is nothing.
    pub fn pause_and_cancel(&self) {
        let (tokens, wake, dispatcher) = {
            let mut inner = self.lock();
            inner.paused = true;
            inner.epoch += 1;
            let mut tokens = Vec::new();
            let mut wake = Vec::new();
            for (_, run) in inner.runs.drain() {
                let (run_tokens, run_wake) = run.close();
                tokens.extend(run_tokens);
                wake.extend(run_wake);
            }
            (tokens, wake, Arc::clone(&inner.dispatcher))
        };
        // The explicit wake, outside every guard: a blocked receive ends at once.
        for sender in wake {
            let _ = sender.send(Outcome::Gone);
        }
        trip_all(tokens);
        dispatcher.invalidate();
    }

    /// An unlock: admission reopens on a new epoch. The closed generation's runs and
    /// answers are gone (a close drained them); nothing of it can be joined again.
    /// The dispatcher's shared-access generations retire with the transition (B83),
    /// outside the registry's guard.
    pub fn resume(&self) {
        let dispatcher = {
            let mut inner = self.lock();
            inner.paused = false;
            inner.epoch += 1;
            Arc::clone(&inner.dispatcher)
        };
        dispatcher.invalidate();
    }

    /// Whether a join would be admitted: open between an unlock and the next lock.
    pub fn admission_open(&self) -> bool {
        !self.lock().paused
    }

    /// Whether this interest's generation is still the one admission serves: open,
    /// and the epoch the interest joined in. A wait's pre-receive check uses this to
    /// end at once on a world already closed.
    pub(crate) fn admission_for(&self, key: &ReadKey) -> bool {
        let inner = self.lock();
        !inner.paused && inner.epoch == key.epoch
    }

    /// The acceptance linearization point: the receive has happened, and this
    /// decides — under the registry's hold — whether the answer may reach this
    /// consumer. Admission still open on the interest's generation, and the interest
    /// not given up: accepted. A closed world refuses every answer, one queued
    /// before the lock included; a given-up interest's answer is its cancellation.
    /// The hold covers the decision alone; the caller may hold the machine mutex —
    /// this acquires and releases the registry's guard and nothing else.
    pub(crate) fn accept_for(
        &self,
        key: &ReadKey,
        token: &CancellationToken,
        outcome: Outcome,
    ) -> Answer {
        let inner = self.lock();
        if inner.paused || inner.epoch != key.epoch {
            return Answer::Discarded;
        }
        if token.is_cancelled() {
            return Answer::Cancelled;
        }
        drop(inner);
        Answer::Made(outcome)
    }

    /// One interest went, by whatever hand — its own drop, its own
    /// [`Interest::cancel`], a direct trip of its token (the read_cancel shape), or
    /// a lock's sweep. Under the registry's hold the run's count drops and the last
    /// interest takes the run out; outside it, the leaving interest's channel gets
    /// its `Gone` (its wait wakes at once) and the underlying read ends if this was
    /// the last. A run a close already drained is left alone — its tokens went with
    /// the close.
    pub(crate) fn release_interest(&self, key: &ReadKey, run: &Arc<Run>, id: u64) {
        let (last, gone) = {
            let mut inner = self.lock();
            if !inner
                .runs
                .get(key)
                .is_some_and(|kept| Arc::ptr_eq(kept, run))
            {
                return;
            }
            let (last, gone) = run.release(id);
            let token = if last {
                inner.runs.remove(key);
                Some(run.token().clone())
            } else {
                None
            };
            (token, gone)
        };
        if let Some(sender) = gone {
            let _ = sender.send(Outcome::Gone);
        }
        if let Some(token) = last {
            trip(token);
        }
    }
}
