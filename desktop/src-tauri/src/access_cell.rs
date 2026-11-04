// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The shared-access cell's storage (WI-801, B83): the slot table, per-slot state,
//! waiter messages, and the lease a borrower holds — the bookkeeping half whose
//! borrow algorithm lives in [`crate::shared_access`] and whose open worker lives in
//! [`crate::shared_access_worker`].
//!
//! One open resource per target and store generation, opened once for overlapping
//! borrowers on its own worker, gone with the last one: a borrower holds its own
//! clone, and once the last interest is gone the slot keeps no strong resource and
//! leaves the map — weak retention, never a screen-lifetime cache, the map bounded
//! by live slots. This leaf owns the invariants' books: the refcount whose fall to
//! zero cancels the slot's token (no open outlives its last interested borrower),
//! the retirement that takes a resource out and drops it outside every lock, and
//! the generation bump that closes a slot's world for good. Every drop and every
//! wake here runs outside the guards; the locks cover bookkeeping alone. The cell
//! is deliberately small — one map, one refcount, one channel per waiter — and not
//! a cache or a framework; it is generic so tests can drive this exact algorithm
//! with owned Drop/file fixtures (a real materialisation probes process metadata
//! and is prohibited in tests).

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::Sender;
#[cfg(test)]
use std::sync::Condvar;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::cancel::CancellationToken;

use crate::read_runtime::{trip, trip_all};

/// What one coalesced borrow is keyed by: the store generation it joined in and the
/// target's name. A closed generation's slot can never be joined again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SlotKey {
    pub(crate) generation: u64,
    pub(crate) target: String,
}

/// Why a borrow ended without a lease: this caller's own cancellation or a
/// generation closed under it ([`BorrowError::Cancelled`]), the ONE coalesced open
/// failing — its error shared whole, never cloned or rebuilt
/// ([`BorrowError::Failed`]) — or the open's worker being lost to a panic or a
/// refused spawn ([`BorrowError::Lost`]): the read failed to run, and says so.
#[derive(Debug)]
pub enum BorrowError<E> {
    /// The caller's token tripped, or its slot's generation was invalidated under
    /// it: the read answers its own cancellation.
    Cancelled,
    /// The coalesced open failed: the opener's own error, shared unchanged.
    Failed(Arc<E>),
    /// The open's worker was lost — it panicked, or no thread could start it. Not
    /// a cluster answer and not a cancellation: the read failed to run.
    Lost,
}

/// One waiter's wake: the coalesced open's answer, its failure (the opener's error,
/// shared whole), the worker being lost, the slot's retirement, or this waiter's
/// own cancellation (the wake its own token sends it).
pub(crate) enum Message<R, E> {
    Opened(R),
    Failed(Arc<E>),
    Lost,
    Retired,
    OwnCancel,
}

/// One slot's state: an open in flight (its waiters and its interests), the open
/// resource while interests hold it, or retired — out of the map, its resource
/// handed back or dropped. `Open`'s resource is `None` only between the take that
/// retires the slot and the state's own transition, both under one lock hold, so a
/// join can never observe it.
pub(crate) enum SlotState<R, E> {
    Opening {
        interests: u32,
        waiters: Vec<Sender<Message<R, E>>>,
    },
    Open {
        interests: u32,
        resource: Option<R>,
    },
    Retired,
}

/// One target's shared resource for one generation: created by the generation's
/// first borrower, joined by the rest, removed with the last interest. The slot's
/// token is the open's cancellation: a retirement trips it — the generation closed,
/// or the last interest went — and reaches the in-flight open at its next
/// cancellation check without re-entering anything.
pub(crate) struct Slot<R, E> {
    pub(crate) key: SlotKey,
    pub(crate) token: CancellationToken,
    pub(crate) state: Mutex<SlotState<R, E>>,
    /// Test-only acceptance barrier (starts open): a received or cloned result parks
    /// before its acceptance decision, so invalidation or cancellation can land first.
    #[cfg(test)]
    pub(crate) recv_gate: Arc<(Mutex<bool>, Condvar)>,
}

impl<R, E> Slot<R, E> {
    pub(crate) fn lock(&self) -> MutexGuard<'_, SlotState<R, E>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the slot is still a live `Open` holder of its resource: the
    /// acceptance check every answer takes under this lock, so a delivery that
    /// crossed a retirement is answered with the caller's own cancellation instead
    /// of a lease on a closed generation.
    pub(crate) fn live(&self) -> bool {
        matches!(&*self.lock(), SlotState::Open { .. })
    }

    /// The acceptance barrier's handle, tests only (see the field's doc).
    #[cfg(test)]
    pub(crate) fn recv_gate_handle(&self) -> Arc<(Mutex<bool>, Condvar)> {
        Arc::clone(&self.recv_gate)
    }
}

/// The cell's shared bookkeeping, behind its own short-lived lock.
pub(crate) struct Shared<R, E> {
    pub(crate) inner: Mutex<Inner<R, E>>,
}

pub(crate) struct Inner<R, E> {
    /// Bumped on every invalidation; each slot is keyed by the generation it
    /// opened in, so nothing of a closed generation answers again.
    pub(crate) generation: u64,
    /// The live slots, by key. A slot leaves when it retires: last interest gone,
    /// open failed, or the generation invalidated.
    pub(crate) slots: HashMap<SlotKey, Arc<Slot<R, E>>>,
}

impl<R, E> Shared<R, E> {
    pub(crate) fn new() -> Self {
        Shared {
            inner: Mutex::new(Inner {
                generation: 0,
                slots: HashMap::new(),
            }),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner<R, E>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One interest went: the count drops under the cell's hold, and the last
    /// interest takes the slot out — its open cancelled through the token's trip,
    /// its resource dropped outside every lock (for the last borrower, that is the
    /// cleartext copy going). A slot already out of the map is left alone: its
    /// counter went with it.
    pub(crate) fn release_interest(&self, slot: &Arc<Slot<R, E>>) {
        let mut retire = None;
        {
            let mut inner = self.lock();
            if !inner
                .slots
                .get(&slot.key)
                .is_some_and(|kept| Arc::ptr_eq(kept, slot))
            {
                return;
            }
            let mut state = slot.lock();
            let last = match &mut *state {
                SlotState::Opening { interests, .. } | SlotState::Open { interests, .. } => {
                    *interests -= 1;
                    *interests == 0
                }
                SlotState::Retired => return,
            };
            if last {
                inner.slots.remove(&slot.key);
                let mut resource = None;
                if let SlotState::Open { resource: kept, .. } = &mut *state {
                    resource = kept.take();
                }
                *state = SlotState::Retired;
                retire = Some((slot.token.clone(), resource));
            }
        }
        if let Some((token, resource)) = retire {
            drop(resource);
            trip(token);
        }
    }

    /// Retire every slot of the generations gone by: waiters wake at once,
    /// in-flight opens are cancelled through their slot tokens and their results
    /// dropped when they land, and the next borrow opens in the new generation,
    /// while leases keep their own clones until they end. The callers (the
    /// registry's lock seam) may hold the machine mutex: the guard here covers
    /// bookkeeping alone — the wake sends and the trips run outside it.
    pub(crate) fn invalidate(&self) {
        let (tokens, wake, gone) = {
            let mut inner = self.lock();
            inner.generation += 1;
            let mut tokens = Vec::new();
            let mut wake = Vec::new();
            let mut gone = Vec::new();
            for (_, slot) in inner.slots.drain() {
                let mut state = slot.lock();
                match &mut *state {
                    SlotState::Opening { waiters, .. } => {
                        wake.extend(std::mem::take(waiters));
                        *state = SlotState::Retired;
                        tokens.push(slot.token.clone());
                    }
                    SlotState::Open { resource, .. } => {
                        gone.push(resource.take());
                        *state = SlotState::Retired;
                        tokens.push(slot.token.clone());
                    }
                    SlotState::Retired => {}
                }
            }
            (tokens, wake, gone)
        };
        for sender in wake {
            let _ = sender.send(Message::Retired);
        }
        trip_all(tokens);
        drop(gone);
    }

    /// A slot lost its open before any answer existed — a refused spawn, or an
    /// opening panic surfaced as [`Message::Lost`]: it leaves the map retired and
    /// every joined waiter wakes typed, outside the locks. No waiter hangs; no
    /// orphaned `Opening` slot survives.
    pub(crate) fn abandon(&self, slot: &Arc<Slot<R, E>>) {
        let wake = {
            let mut inner = self.lock();
            if !inner
                .slots
                .get(&slot.key)
                .is_some_and(|kept| Arc::ptr_eq(kept, slot))
            {
                return;
            }
            let mut state = slot.lock();
            let waiters = match &mut *state {
                SlotState::Opening { waiters, .. } => std::mem::take(waiters),
                _ => return,
            };
            *state = SlotState::Retired;
            inner.slots.remove(&slot.key);
            waiters
        };
        for sender in wake {
            let _ = sender.send(Message::Lost);
        }
    }
}

/// One borrower's hold on the shared resource. Dropping it releases this borrower's
/// clone first, then its interest in the slot — so "the last active borrower
/// releases" holds in that order, and the copy goes when the last hold does.
pub struct CellLease<R, E> {
    resource: Option<R>,
    slot: Option<Arc<Slot<R, E>>>,
    shared: Arc<Shared<R, E>>,
}

impl<R, E> CellLease<R, E> {
    pub(crate) fn lease(
        resource: R,
        slot: Option<Arc<Slot<R, E>>>,
        shared: Arc<Shared<R, E>>,
    ) -> Self {
        CellLease {
            resource: Some(resource),
            slot,
            shared,
        }
    }

    /// The borrowed resource itself.
    pub fn resource(&self) -> &R {
        self.resource
            .as_ref()
            .expect("a live lease holds its resource")
    }
}

impl<R, E> Drop for CellLease<R, E> {
    fn drop(&mut self) {
        self.resource = None;
        if let Some(slot) = self.slot.take() {
            self.shared.release_interest(&slot);
        }
    }
}

impl<R, E> fmt::Debug for CellLease<R, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The borrow's shape, never its contents: the resource may carry cleartext.
        f.debug_struct("CellLease")
            .field("resource", &self.resource.is_some())
            .field("slot", &self.slot.is_some())
            .finish()
    }
}
