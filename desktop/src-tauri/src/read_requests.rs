// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The page's read-id ownership (WI-813): one small map of the live reads a page has
//! in flight, keyed by the id the page itself chose. The reservation is made
//! SYNCHRONOUSLY in the invoke wrapper ([`crate::app::builder`]) — before Tauri's
//! async runtime can poll the command's future, which `respond_async` only spawns —
//! so a `read_cancel` racing a queued `cluster_status` cannot fall into an empty map:
//! the id is owned from dispatch until the command's answer, whatever phase it is in
//! (queued, joined, attached or waiting).
//!
//! `read_cancel` trips the reservation's token and nothing else; the token's relay
//! (registered when the command attaches its joined interest) carries the trip to the
//! read the page owns — and to it alone (B79: a coalesced run's other interests stay;
//! the last interest's release is the [`crate::read_registry::Registry`]'s job, never
//! ours). Tokens are cloned and tripped OUTSIDE the map's guard: a trip's callbacks
//! take the registry's lock (B85), and no registry work ever runs under ours. The
//! guard's drop ends the ownership whatever the answer was — cancel, discard, made —
//! so no tombstone outlives its read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::cancel::{CancellationToken, Registration};
use apprafter_desktop_ipc::ReadId;

use crate::read_interest::Interest;

/// Why a reservation was refused, before any read exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveError {
    /// The id already belongs to an active read: the original keeps it — a
    /// duplicate is refused, never a replacement (B20).
    Duplicate,
}

/// One reserved read: its captured admission, its cancellation and the relay that
/// carries the cancellation to the command's interest once there is one.
struct Entry {
    /// The foreground admission stamp captured synchronously at dispatch (WI-813
    /// correction pass): the command's join validates it under the registry's own
    /// hold, so a lock that closed and reopened between dispatch and the join
    /// cannot admit the read into a world it was never owned by.
    stamp: u64,
    /// Tripped by `read_cancel` in any phase — queued, joined, attached, waiting.
    cancel: CancellationToken,
    /// The relay: registered at attach under the relay's own guard (never under
    /// the page map's), it cancels the interest's token the moment `cancel`
    /// trips — at once, if it already had (the attach-phase race's answer).
    /// Dropped with the entry: a read that ended relays nothing.
    relay: Mutex<Option<Registration>>,
}

impl Entry {
    fn new(stamp: u64) -> Self {
        Self {
            stamp,
            cancel: CancellationToken::new(),
            relay: Mutex::new(None),
        }
    }
}

/// The page's active live reads (WI-813). Held by the [`crate::app::Shell`]; the
/// wrapper reserves, the command claims and waits, `read_cancel` trips.
pub struct PageReads {
    inner: Mutex<HashMap<u64, Arc<Entry>>>,
}

impl Default for PageReads {
    fn default() -> Self {
        Self::new()
    }
}

/// One command's hold on its reservation: the entry stays in the map while the read
/// runs (a `read_cancel` must find it), and dropping the guard ends the ownership —
/// whatever the answer was.
pub struct ReadGuard {
    map: Arc<PageReads>,
    id: u64,
    entry: Arc<Entry>,
}

impl PageReads {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Arc<Entry>>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Own `read_id` from now, under the captured `stamp`: the wrapper's
    /// synchronous reservation, before the command's future exists. The stamp was
    /// sampled under the registry's guard at this same dispatch boundary — before
    /// any gate/reservation gap — so the join can demand exactly that generation.
    /// A duplicate active id is refused without touching the original. There is no
    /// cap to outgrow: the map holds active owned requests only, each bounded by
    /// its guard's RAII life — the wrapper reserves a shape the command will run,
    /// and the command always claims it.
    pub fn reserve(&self, read_id: ReadId, stamp: u64) -> Result<(), ReserveError> {
        let mut inner = self.lock();
        if inner.contains_key(&read_id.0) {
            return Err(ReserveError::Duplicate);
        }
        inner.insert(read_id.0, Arc::new(Entry::new(stamp)));
        Ok(())
    }

    /// The command body's claim on its reservation. `None` when the id is not
    /// active — the dispatch's reservation is gone (answered, removed, or a bug):
    /// an honest refusal, never a read without an owner.
    pub fn guard(self: &Arc<Self>, read_id: ReadId) -> Option<ReadGuard> {
        let entry = {
            let inner = self.lock();
            Arc::clone(inner.get(&read_id.0)?)
        };
        Some(ReadGuard {
            map: Arc::clone(self),
            id: read_id.0,
            entry,
        })
    }

    /// `read_cancel`'s whole body: trip the named active read's reservation, and
    /// nothing else. An ended or unknown id is a no-op (§4.12: the answer carries
    /// nothing). The trip runs INLINE, on the caller's thread, with no page-map
    /// guard held and nothing of ours below it (the relay's work is the quick
    /// token-cancellation B85 asks callbacks to be): the trip is thus a fact when
    /// this returns, and a command that runs after a queued-phase cancel sees it
    /// before the registry ever does — the read is never started.
    pub fn cancel(&self, read_id: ReadId) {
        let token = {
            let inner = self.lock();
            inner.get(&read_id.0).map(|entry| entry.cancel.clone())
        };
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Every active reservation goes at once — the shell's own acts on the page's
    /// reads: a lock transition and the quit cancel what is queued (before any
    /// registry join) as well as what is already waiting, and a page reload ends
    /// the old page's reads. Trips are cloned under the guard and run inline,
    /// outside it, exactly as [`cancel`](Self::cancel) does.
    pub fn cancel_all(&self) {
        let tokens: Vec<_> = {
            let inner = self.lock();
            inner.values().map(|entry| entry.cancel.clone()).collect()
        };
        for token in tokens {
            token.cancel();
        }
    }
}

impl ReadGuard {
    /// The reservation was cancelled before the command claimed it: the read is
    /// given up before the registry ever sees it (the queued phase).
    pub fn cancelled(&self) -> bool {
        self.entry.cancel.is_cancelled()
    }

    /// The stamp this reservation captured at dispatch: the only admission the
    /// command's join may ask for.
    pub fn stamp(&self) -> u64 {
        self.entry.stamp
    }

    /// The reservation's cancellation token, tripped when `read_cancel` or a
    /// lifecycle transition retires the read.
    pub fn token(&self) -> &CancellationToken {
        &self.entry.cancel
    }

    /// From now, a trip of the reservation reaches this interest: the relay's
    /// registration is made under the relay's own guard alone — no page-map lock,
    /// no registry work (B85) — and `on_cancel` fires at once when the reservation
    /// was already tripped, which closes the attach-phase race. The answer says
    /// whether the interest was cancelled in that race; the caller gives it up if
    /// so, before any wait.
    pub fn attach(&self, interest: &Interest) -> bool {
        let token = interest.token().clone();
        let mut relay = self
            .entry
            .relay
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *relay = Some(self.entry.cancel.on_cancel(move || token.cancel()));
        interest.token().is_cancelled()
    }
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut inner = self.map.lock();
        // Only this read's own entry goes. Duplicates are refused while active, so
        // the entry cannot have been replaced; the pointer check is the guard's own
        // proof that an old completion never removes a newer registration.
        if inner
            .get(&self.id)
            .is_some_and(|kept| Arc::ptr_eq(kept, &self.entry))
        {
            inner.remove(&self.id);
        }
    }
}
