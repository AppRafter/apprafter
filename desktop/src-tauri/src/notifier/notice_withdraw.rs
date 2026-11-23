// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approval-notice withdrawal gate (WI-987): the lock transition's one
//! seam between the shell's lock hook and the app-owned native adapter's
//! withdrawal (`notifier::native_notice`). The gate owns the lock-fact
//! discipline and nothing else: the FIRST locked transition of an episode
//! forwards exactly once, every later fact of the same episode — a duplicate
//! transition, an idle-time update — forwards nothing, and the unlock
//! re-arms the gate, so the next episode withdraws again. That
//! once-per-episode rule is what preserves the generic notices shown while
//! the lock stands (a FILES store's cycle stays admitted, O-d1): a repeated
//! lock fact must never withdraw a notice the lock itself let through.
//!
//! Nothing here does plugin I/O or reads the adapter's state: the bound
//! withdrawal act is enqueue-only by contract — the lock hook runs under
//! the lock machine's lock, so the sink starts the act elsewhere and
//! returns — and with no act bound (no native route wired this start) the
//! gate is a no-op: the capability word already said so once. The gate
//! never names the notification plugin (`tests/plugin_guard.rs`) and reads
//! no settings, no clock and no store.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The bound withdrawal act: called at most once per lock episode. The
/// sink may invalidate pure state on the calling thread (the click
/// routes' synchronous death, WI-987) but must not run plugin I/O on it —
/// the close is handed off, wherever the runner puts it.
pub type NoticeWithdrawal = Arc<dyn Fn() + Send + Sync>;

/// The one refusal of a second [`WithdrawGate::bind`]: the gate is
/// start-scoped, bound once by the shell's wiring (`lib.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyBound;

/// The gate's whole state: the one bound act and the episode latch.
#[derive(Default)]
struct Gate {
    withdrawal: Option<NoticeWithdrawal>,
    /// This lock episode already forwarded: a repeated lock fact of the
    /// same episode repeats nothing, and the unlock clears the latch.
    latched: bool,
}

/// The shell-side gate the lock hook drives. Pure construction — no IO, no
/// thread — bound once before the notifier starts.
pub struct WithdrawGate {
    gate: Mutex<Gate>,
}

impl Default for WithdrawGate {
    fn default() -> Self {
        Self::new()
    }
}

impl WithdrawGate {
    /// The cold gate: nothing bound, nothing latched.
    pub fn new() -> Self {
        Self {
            gate: Mutex::new(Gate::default()),
        }
    }

    fn hold(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Binds the one withdrawal act. A second bind is the explicit
    /// [`AlreadyBound`] — the shell's wiring calls this exactly once per
    /// start; the refusal is never papered over.
    pub fn bind(&self, withdrawal: NoticeWithdrawal) -> Result<(), AlreadyBound> {
        let mut gate = self.hold();
        if gate.withdrawal.is_some() {
            return Err(AlreadyBound);
        }
        gate.withdrawal = Some(withdrawal);
        Ok(())
    }

    /// The lock fact, exactly as the shell's hook hears it: `locked` is the
    /// state of now, `transition` whether this fact was a locked↔unlocked
    /// change (an idle-time update is not). The first locked transition of
    /// an episode forwards once — outside the gate's own lock; the sink is
    /// enqueue-only — and the unlock re-arms.
    pub fn on_lock_state(&self, locked: bool, transition: bool) {
        let forward = {
            let mut gate = self.hold();
            if !locked {
                // The episode is over: the next lock withdraws whatever
                // stands then.
                gate.latched = false;
                None
            } else if !transition {
                // The same lock, reported anew (its idle time): nothing
                // repeats.
                None
            } else if gate.latched {
                tracing::debug!("a duplicate lock fact repeated nothing for the approval notices");
                None
            } else {
                gate.latched = true;
                gate.withdrawal.clone()
            }
        };
        if let Some(withdraw) = forward {
            withdraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{AlreadyBound, NoticeWithdrawal, WithdrawGate};
    use std::sync::Arc;

    /// A recording act: counts its forwards.
    fn recording() -> (Arc<AtomicUsize>, NoticeWithdrawal) {
        let hits = Arc::new(AtomicUsize::new(0));
        let sink = {
            let hits = Arc::clone(&hits);
            Arc::new(move || {
                hits.fetch_add(1, Ordering::SeqCst);
            }) as NoticeWithdrawal
        };
        (hits, sink)
    }

    /// The first locked transition forwards once; every duplicate of the
    /// same episode — a repeated transition, an update — repeats nothing,
    /// which is what stands between a repeated lock fact and the generic
    /// notices the lock let through.
    #[test]
    fn the_first_locked_transition_forwards_once_and_duplicates_repeat_nothing() {
        let (hits, sink) = recording();
        let gate = WithdrawGate::new();
        gate.bind(sink).expect("the first bind");
        gate.on_lock_state(true, true);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "one forward");
        // Notices tracked from here on stand under the lock; a repeated
        // lock fact must not withdraw them.
        gate.on_lock_state(true, true);
        gate.on_lock_state(true, false);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "the same episode repeats nothing"
        );
    }

    /// An update never forwards, and the unlock re-arms: the next episode's
    /// first locked transition forwards again.
    #[test]
    fn an_update_never_forwards_and_the_unlock_re_arms() {
        let (hits, sink) = recording();
        let gate = WithdrawGate::new();
        gate.bind(sink).expect("the bind");
        gate.on_lock_state(true, false);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "an update is not a transition"
        );
        gate.on_lock_state(true, true);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        gate.on_lock_state(false, true);
        gate.on_lock_state(false, false);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "the unlock forwards nothing"
        );
        gate.on_lock_state(true, false);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the new episode waits");
        gate.on_lock_state(true, true);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the next episode forwards");
    }

    /// A second bind is refused, and an unbound gate is a no-op — the
    /// episode's latch holds all the same, so a late bind never fires
    /// retroactively into an episode that already passed unbound.
    #[test]
    fn a_second_bind_is_refused_and_an_unbound_gate_stays_a_noop() {
        let gate = WithdrawGate::new();
        gate.on_lock_state(true, true);
        let (hits, sink) = recording();
        gate.bind(sink.clone()).expect("the cold gate binds");
        assert_eq!(
            gate.bind(sink),
            Err(AlreadyBound),
            "the second bind is refused"
        );
        gate.on_lock_state(true, true);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "the already-latched episode repeats nothing"
        );
        gate.on_lock_state(false, true);
        gate.on_lock_state(true, true);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the next episode forwards");
    }
}
