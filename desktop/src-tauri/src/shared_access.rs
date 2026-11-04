// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The shared-access borrow algorithm (WI-801, B83): one open per target and store
//! generation for overlapping borrowers, run on its own worker, cancelled with its
//! last interested borrower, closed with its generation — the run half of the cell
//! whose storage lives in [`crate::access_cell`] and whose worker lives in
//! [`crate::shared_access_worker`]. The desktop's seams impose:
//! - the open runs on its dedicated worker with no cell or slot guard held (it may
//!   re-enter the shell — the desktop's `on_missing` reaches the store's lock
//!   through the vault), so nothing deadlocks against the pool, the registry, a run
//!   or the machine;
//! - EVERY caller — the first included — is the same cancellable waiter: its own
//!   token wakes it, and no driver-special interest exists. The open runs under the
//!   slot's token, so the last actual interest going retires the slot and cancels
//!   the open even when an earlier borrower cancelled first — no open outlives its
//!   last interested borrower, and no cancelled borrower poisons the one its
//!   survivors still want;
//! - EVERY terminal answer is accepted only under this caller's own untripped
//!   token, for the slot this caller originally joined — its liveness re-checked
//!   under the slot's lock (the join's check is its state match, under the same
//!   cell lock the retirement takes) — so no answer leaves a generation that closed
//!   between delivery and acceptance, and no waiter re-attaches to a generation it
//!   did not join;
//! - success AND failure coalesce from the ONE open: a failed wave hands every
//!   joined waiter the same shared error, identity and payload whole — no retry is
//!   patched on top, and a LATER independent read after the failed slot retired
//!   opens normally in its own right;
//! - a live generation runs ONE open per (target, generation) while its borrowers
//!   overlap, and nothing else: no idle strong resource, no screen-lifetime cache,
//!   no duplicated opens.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::sync::{Condvar, PoisonError};

use apprafter_core::cancel::CancellationToken;

use crate::access_cell::{BorrowError, CellLease, Message, Shared, Slot, SlotKey, SlotState};
use crate::read_runtime::HANG_GUARD;
use crate::shared_access_worker::spawn_open;

/// What a borrow starts as: a waiter on the slot it joined — every caller, the
/// first included, with `fresh` naming the caller that hands the open to its
/// dedicated worker — or a clone of an answer already open.
enum Start<R, E> {
    Borrow {
        sender: Sender<Message<R, E>>,
        receiver: Receiver<Message<R, E>>,
        slot: Arc<Slot<R, E>>,
        fresh: bool,
    },
    Cloned(R, Arc<Slot<R, E>>),
}

/// A fresh slot for `key`, its generation's first borrower holding the one
/// interest, not yet in the map.
fn fresh_slot<R, E>(key: SlotKey) -> Arc<Slot<R, E>> {
    Arc::new(Slot {
        key,
        token: CancellationToken::new(),
        state: Mutex::new(SlotState::Opening {
            interests: 1,
            waiters: Vec::new(),
        }),
        #[cfg(test)]
        recv_gate: Arc::new((Mutex::new(true), Condvar::new())),
    })
}

/// The shared-access cell: the algorithm the concrete
/// [`ClusterAccess`](apprafter_core::cluster::ClusterAccess) pool puts Core's own
/// opener on, and tests drive with owned fixtures.
pub struct ResourceCell<R, E, F> {
    shared: Arc<Shared<R, E>>,
    open: Arc<F>,
    /// Test-only barrier: the next fresh slot's open is refused (never spawned), so
    /// the spawn-refusal handoff is deterministic. Production never reads it.
    #[cfg(test)]
    refuse_next_spawn: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    acceptances: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    before_spawn: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl<R, E, F> ResourceCell<R, E, F>
where
    R: Clone + Send + Sync + 'static,
    E: Send + Sync + 'static,
    F: Fn(&str, &CancellationToken) -> Result<R, E> + Send + Sync + 'static,
{
    /// The cell over `open`: the one opener every slot's worker runs. It is held
    /// behind an `Arc` so the dedicated worker can own it without the opener being
    /// clonable.
    pub fn new(open: F) -> Self {
        ResourceCell {
            shared: Arc::new(Shared::new()),
            open: Arc::new(open),
            #[cfg(test)]
            refuse_next_spawn: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            acceptances: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            before_spawn: Mutex::new(None),
        }
    }

    /// Borrow the target's shared resource in this generation: one open on its own
    /// worker, coalesced with whoever else is borrowing — success and failure
    /// alike — held by the lease until it drops. A caller whose token already
    /// tripped opens nothing (B84's own gate); a waiter wakes on its own
    /// cancellation; a closed generation refuses the borrow.
    pub fn access(
        &self,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<CellLease<R, E>, BorrowError<E>> {
        let start = {
            let mut inner = self.shared.lock();
            // Admission and this check share invalidation's hold: a cancelled old
            // read cannot wait for the lock and then open in the new generation.
            cancel.check().map_err(|_| BorrowError::Cancelled)?;
            let key = SlotKey {
                generation: inner.generation,
                target: target.to_string(),
            };
            let joined = inner.slots.get(&key).cloned().and_then(|slot| {
                let mut state = slot.lock();
                // The join's liveness check IS this match: only a state the cell
                // lock still holds as live is joined, so no clone leaves a slot a
                // retirement has already closed. A leftover `Retired` entry (a
                // state no retirement should leave in the map) is replaced with a
                // fresh slot, in this same hold.
                let joined = match &mut *state {
                    SlotState::Opening { interests, waiters } => {
                        *interests += 1;
                        let (sender, receiver) = channel();
                        waiters.push(sender.clone());
                        Some(Start::Borrow {
                            sender,
                            receiver,
                            slot: Arc::clone(&slot),
                            fresh: false,
                        })
                    }
                    SlotState::Open {
                        interests,
                        resource,
                    } => {
                        *interests += 1;
                        let resource = resource
                            .as_ref()
                            .expect("a listed slot holds its resource")
                            .clone();
                        Some(Start::Cloned(resource, Arc::clone(&slot)))
                    }
                    SlotState::Retired => {
                        drop(state);
                        inner.slots.remove(&slot.key);
                        None
                    }
                };
                joined
            });
            joined.unwrap_or_else(|| {
                // No live slot for this key: this generation's first borrower
                // creates the slot, joins it like every other caller, and only
                // then — outside the lock — hands the open to its dedicated worker.
                let slot = fresh_slot(key.clone());
                let (sender, receiver) = channel();
                if let SlotState::Opening { waiters, .. } = &mut *slot.lock() {
                    waiters.push(sender.clone());
                }
                inner.slots.insert(key, Arc::clone(&slot));
                Start::Borrow {
                    sender,
                    receiver,
                    slot,
                    fresh: true,
                }
            })
        };
        match start {
            Start::Cloned(resource, slot) => {
                if !self.accepted(&slot, cancel) || !slot.live() {
                    self.shared.release_interest(&slot);
                    return Err(BorrowError::Cancelled);
                }
                Ok(CellLease::lease(
                    resource,
                    Some(slot),
                    Arc::clone(&self.shared),
                ))
            }
            Start::Borrow {
                sender,
                receiver,
                slot,
                fresh,
            } => {
                #[cfg(test)]
                if fresh {
                    let hook = self.before_spawn.lock().unwrap().clone();
                    if let Some(hook) = hook {
                        hook();
                    }
                }
                #[cfg(test)]
                let refused = fresh
                    && self
                        .refuse_next_spawn
                        .swap(false, std::sync::atomic::Ordering::SeqCst);
                #[cfg(not(test))]
                let refused = false;
                if fresh
                    && (refused
                        || !spawn_open(
                            Arc::clone(&self.shared),
                            Arc::clone(&self.open),
                            Arc::clone(&slot),
                        ))
                {
                    // No thread: the open never ran, and every joined waiter — this
                    // caller included — gets the typed loss, never a hang.
                    self.shared.abandon(&slot);
                }
                self.await_open(slot, sender, receiver, cancel)
            }
        }
    }

    /// Retire every slot of the generations gone by; see [`Shared::invalidate`].
    pub fn invalidate(&self) {
        self.shared.invalidate();
    }

    /// A joined borrower's wait for the open it coalesced onto. Its own token wakes
    /// it (the registration's callback only sends); EVERY terminal answer — the
    /// resource, the shared failure, the worker's loss, the retirement — is accepted
    /// only under this caller's own untripped token and original generation;
    /// a successful answer also requires a live slot. The only time
    /// limit is the generous hang guard — the answer, the trip, the loss or the
    /// retirement decides, never the clock.
    fn await_open(
        &self,
        slot: Arc<Slot<R, E>>,
        sender: Sender<Message<R, E>>,
        receiver: Receiver<Message<R, E>>,
        cancel: &CancellationToken,
    ) -> Result<CellLease<R, E>, BorrowError<E>> {
        let _wake = cancel.on_cancel({
            let sender = sender.clone();
            move || {
                let _ = sender.send(Message::OwnCancel);
            }
        });
        loop {
            if cancel.is_cancelled() {
                self.shared.release_interest(&slot);
                return Err(BorrowError::Cancelled);
            }
            let message = match receiver.recv_timeout(HANG_GUARD) {
                Ok(message) => message,
                // The guard, not a timing assertion: look once more.
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => Message::Retired,
            };
            // THE acceptance, one helper for every terminal answer: this caller's
            // own untripped token, and the generation it originally joined still
            // the cell's current one — a Failed/Lost slot is already out of the
            // map, so liveness alone proves nothing there. `Opened` additionally
            // re-checks the slot's liveness under its lock (a delivery can cross a
            // retirement). Anything refused is this caller's own cancellation:
            // never a fabricated answer, never a stale-generation attachment.
            if !self.accepted(&slot, cancel) {
                self.shared.release_interest(&slot);
                return Err(BorrowError::Cancelled);
            }
            match message {
                Message::Opened(resource) => {
                    if !slot.live() {
                        self.shared.release_interest(&slot);
                        return Err(BorrowError::Cancelled);
                    }
                    return Ok(CellLease::lease(
                        resource,
                        Some(slot),
                        Arc::clone(&self.shared),
                    ));
                }
                Message::Failed(shared) => {
                    self.shared.release_interest(&slot);
                    return Err(BorrowError::Failed(shared));
                }
                Message::Lost => {
                    self.shared.release_interest(&slot);
                    return Err(BorrowError::Lost);
                }
                Message::Retired => {
                    self.shared.release_interest(&slot);
                    return Err(BorrowError::Cancelled);
                }
                Message::OwnCancel => continue,
            }
        }
    }

    /// The unified acceptance: this caller's own token untripped, and the
    /// generation it originally joined still the cell's current one. Every
    /// terminal answer goes through it; `Opened` adds the slot-liveness re-check.
    fn accepted(&self, slot: &Slot<R, E>, cancel: &CancellationToken) -> bool {
        // Tests park AFTER receipt (or cloning), before the common acceptance decision.
        #[cfg(test)]
        {
            self.acceptances
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (open, wake) = &*slot.recv_gate;
            let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
            let mut strikes = 0;
            while !*open {
                let (guard, timeout) = wake
                    .wait_timeout(open, HANG_GUARD)
                    .unwrap_or_else(PoisonError::into_inner);
                open = guard;
                if timeout.timed_out() {
                    strikes += 1;
                    assert!(strikes < 2, "the test's acceptance gate never opened");
                } else {
                    strikes = 0;
                }
            }
        }
        let inner = self.shared.lock();
        !cancel.is_cancelled() && inner.generation == slot.key.generation
    }

    /// How many borrowers wait on `target`'s in-flight open this generation. A test
    /// probe (mounted leaves compile their `#[cfg(test)]` items into the test
    /// crate, like [`crate::read_interest::Interest`]'s receive-entry latch): a
    /// test waits for a waiter to have JOINED as an event, never on the clock.
    /// Production never reads it.
    #[cfg(test)]
    pub fn waiting_on(&self, target: &str) -> usize {
        let inner = self.shared.lock();
        let Some(slot) = inner
            .slots
            .values()
            .find(|slot| slot.key.generation == inner.generation && slot.key.target == target)
        else {
            return 0;
        };
        let state = slot.lock();
        match &*state {
            SlotState::Opening { waiters, .. } => waiters.len(),
            _ => 0,
        }
    }

    /// The acceptance barrier handle of `target`'s slot, tests only: arm it before
    /// publication to hold received or cloned answers before their acceptance.
    #[cfg(test)]
    pub fn test_recv_gate(&self, target: &str) -> Arc<(Mutex<bool>, std::sync::Condvar)> {
        let inner = self.shared.lock();
        let slot = inner
            .slots
            .values()
            .find(|slot| slot.key.generation == inner.generation && slot.key.target == target)
            .expect("the slot to barrier exists");
        slot.recv_gate_handle()
    }

    /// Refuse the next fresh slot's open spawn, tests only: the deterministic
    /// spawn-refusal handoff (typed loss, no orphaned slot).
    #[cfg(test)]
    pub fn test_refuse_next_spawn(&self) {
        self.refuse_next_spawn
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn test_acceptances(&self) -> usize {
        self.acceptances.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn test_before_spawn(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.before_spawn.lock().unwrap() = hook;
    }
}
