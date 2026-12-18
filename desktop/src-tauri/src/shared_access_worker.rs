// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The shared access's open worker (WI-801, B83): the dedicated thread every slot's
//! ONE open runs on, outside all guards — pool, registry, run, machine — because the
//! open may re-enter the shell (the desktop's `on_missing` reaches the store's lock
//! through the vault). It reuses the run conventions: spawn retried three times, a
//! panicked opener caught and turned into a typed wake, the answer delivered once to
//! every joined waiter, and a result racing a retirement dropped instead of
//! published. Success and failure coalesce alike: one open, one error, shared whole
//! — never rerun under existing borrowers, never cloned or rebuilt.

use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;

use apprafter_core::cancel::CancellationToken;

use crate::access_cell::{Message, Shared, Slot, SlotState};

/// One worker's wake list: each joined waiter's channel and its typed wake.
type Delivery<R, E> = Vec<(std::sync::mpsc::Sender<Message<R, E>>, Message<R, E>)>;

/// The open worker's thread, retried three times like the run worker's own spawner;
/// `false` when every spawn was refused — the caller then abandons the slot so no
/// waiter hangs on an open that will never run.
pub(crate) fn spawn_open<R, E, F>(
    shared: Arc<Shared<R, E>>,
    open: Arc<F>,
    slot: Arc<Slot<R, E>>,
) -> bool
where
    R: Clone + Send + Sync + 'static,
    E: Send + Sync + 'static,
    F: Fn(&str, &CancellationToken) -> Result<R, E> + Send + Sync + 'static,
{
    for _ in 0..3 {
        if thread::Builder::new()
            .name("open-worker".into())
            .spawn({
                let shared = Arc::clone(&shared);
                let open = Arc::clone(&open);
                let slot = Arc::clone(&slot);
                move || run_open(shared, open, slot)
            })
            .is_ok()
        {
            return true;
        }
        thread::yield_now();
    }
    false
}

/// The slot's ONE open, on the worker's own thread. It runs under the slot's token —
/// a retirement trips it, so the generation closing or the last interest going
/// cancels it at its next check — and its answer is published under no guard
/// delivery either: published for the generation that joined it, or dropped if the
/// generation closed under it.
fn run_open<R, E, F>(shared: Arc<Shared<R, E>>, open: Arc<F>, slot: Arc<Slot<R, E>>)
where
    R: Clone + Send + Sync + 'static,
    E: Send + Sync + 'static,
    F: Fn(&str, &CancellationToken) -> Result<R, E> + Send + Sync + 'static,
{
    // A panicked opener is the run's own failure shape: caught here, typed as
    // [`Message::Lost`], so no waiter hangs on an answer that will never exist.
    let opened = panic::catch_unwind(AssertUnwindSafe(|| (open)(&slot.key.target, &slot.token)));
    let mut deliver: Delivery<R, E> = Vec::new();
    // A result the generation closed under: taken here, dropped OUTSIDE every
    // guard once the bookkeeping is done — no drop, no logging, ever under a lock.
    let mut orphan: Option<std::result::Result<Result<R, E>, Box<dyn std::any::Any + Send>>> = None;
    let mut lost: Option<Box<dyn std::any::Any + Send>> = None;
    {
        let mut inner = shared.lock();
        let mut state = slot.lock();
        if let SlotState::Opening { interests, waiters } = &mut *state {
            match opened {
                Ok(Ok(resource)) => {
                    let interests = *interests;
                    let waiters = std::mem::take(waiters);
                    deliver = waiters
                        .into_iter()
                        .map(|sender| (sender, Message::Opened(resource.clone())))
                        .collect();
                    // The slot takes the original; the worker retains no extra hold
                    // after delivery that could outlive the last active lease.
                    *state = SlotState::Open {
                        interests,
                        resource: Some(resource),
                    };
                }
                Ok(Err(e)) => {
                    let failed = Arc::new(e);
                    deliver = std::mem::take(waiters)
                        .into_iter()
                        .map(|sender| (sender, Message::Failed(Arc::clone(&failed))))
                        .collect();
                    *state = SlotState::Retired;
                    inner.slots.remove(&slot.key);
                }
                Err(payload) => {
                    deliver = std::mem::take(waiters)
                        .into_iter()
                        .map(|sender| (sender, Message::Lost))
                        .collect();
                    *state = SlotState::Retired;
                    inner.slots.remove(&slot.key);
                    lost = Some(payload);
                }
            }
        } else {
            // The generation closed under this open (invalidated, or its last
            // interest went): the result is not published into a generation that
            // never joined it — it goes with the orphan, dropped below, outside
            // every guard.
            orphan = Some(opened);
        }
    }
    for (sender, message) in deliver {
        let _ = sender.send(message);
    }
    if let Some(payload) = lost {
        eprintln!(
            "apprafter-desktop: the shared open panicked: {}",
            panic_text(&*payload)
        );
    }
    drop(orphan);
}

/// A panic payload's own text, as [`crate::read_runtime`] reports one: the `&str`
/// or `String` a panic carries, or a plain word when it carries neither.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "the shared open panicked".into()
    }
}
