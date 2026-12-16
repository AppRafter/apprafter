// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The consumer's interest in one native live read (WI-796): the handle
//! [`crate::read_registry::Registry::join`] hands out, extracted from the registry's
//! own leaf so each stays within its bounds. Nothing here changed in the move: the
//! interest still keeps its run alive, gives up through its own token's trip (the
//! shape a future `read_cancel` command calls) as much as through `cancel` or drop,
//! and its wait re-validates admission and its own cancellation before accepting any
//! queued report. Since WI-806 every interest also carries its class — the
//! foreground's or the notifier's (O-d1) — and its wait accepts an answer only while
//! its own class's admission is still open on the generation it joined in.

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
#[cfg(test)]
use std::sync::{Condvar, Mutex, PoisonError};

use apprafter_core::cancel::CancellationToken;
use apprafter_core::cancel::Registration;

use crate::read_registry::{ReadKey, Registry};
use crate::read_runtime::{Answer, Joined, Outcome, Run, HANG_GUARD};

/// Which admission policy an interest follows (O-d1). Class stamps fence consumers,
/// not shared results; the class never appears in the coalescing key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterestClass {
    /// UI read: closed by every lock and quit.
    Foreground,
    /// Background read: closed by protected locks and quit, not files-store locks.
    Notifier,
}

/// One consumer's interest in one underlying read. Holding it keeps the read alive;
/// dropping it (or [`Interest::cancel`], or a plain trip of [`Interest::token`] —
/// the shape a future `read_cancel` command calls) is one consumer going — the read
/// ends only with the last one (B79).
pub struct Interest {
    pub(crate) id: u64,
    pub(crate) key: ReadKey,
    /// Admission policy and the closer's selection key.
    pub(crate) class: InterestClass,
    /// Class stamp at join, distinct from the run's shared epoch. Closing that
    /// class permanently invalidates this interest, including after unlock.
    pub(crate) stamp: u64,
    /// This consumer's own token (B79): the lock trips it with the rest; its own
    /// trip releases the interest (the registration below), so a direct
    /// `token().cancel()` is a real give-up, not a bookkeeping-less flag.
    pub(crate) token: CancellationToken,
    /// The token's release-on-trip registration, kept so the release happens when
    /// whoever trips it trips it; dropped with the interest if the trip never came.
    pub(crate) _trip_link: Registration,
    pub(crate) receiver: Receiver<Outcome>,
    pub(crate) run: Arc<Run>,
    pub(crate) registry: Arc<Registry>,
    /// Test-only receive-entry latch (per interest, never shared across tests):
    /// `wait_entered` is set when this interest's wait has passed its pre-checks;
    /// arming `wait_gate` then holds the wait THERE — before its receive — until
    /// released, so a regression can order a close against a wait parked between
    /// its checks and its receive (the seam after `apprafter_core::cancel`'s own
    /// `run_after_check` precedent). Release sets the gate open and wakes the wait.
    /// The gate starts open: no wait parks unless a test armed it.
    #[cfg(test)]
    wait_entered: Arc<AtomicBool>,
    #[cfg(test)]
    wait_gate: Arc<(Mutex<bool>, Condvar)>,
}

impl Interest {
    /// The interest the registry's join hands its consumer, already registered with
    /// the run and carrying its release-on-trip link.
    pub(crate) fn new(
        key: ReadKey,
        admission: (InterestClass, u64),
        token: CancellationToken,
        trip_link: Registration,
        joined: Joined,
        run: Arc<Run>,
        registry: Arc<Registry>,
    ) -> Self {
        Interest {
            id: joined.id,
            key,
            class: admission.0,
            stamp: admission.1,
            token,
            _trip_link: trip_link,
            receiver: joined.receiver,
            run,
            registry,
            #[cfg(test)]
            wait_entered: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            wait_gate: Arc::new((Mutex::new(true), Condvar::new())),
        }
    }

    /// This consumer's own token: the test's and the lock's handle on this one
    /// consumer's interest.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// The receive-entry latch, tests only: `wait_entered_latch` is set once this
    /// interest's wait has passed its pre-checks (it is parked at the gate, if the
    /// test armed it); [`Self::release_wait_gate`] — on the interest, or on the
    /// handle this returns before the interest moves — lets it proceed to its
    /// receive.
    #[cfg(test)]
    pub fn wait_entered_latch(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.wait_entered)
    }

    /// The parked wait's gate handle, for a test that moves the interest into its
    /// waiting thread and arms or releases it from another.
    #[cfg(test)]
    pub fn wait_gate_handle(&self) -> Arc<(Mutex<bool>, Condvar)> {
        Arc::clone(&self.wait_gate)
    }

    /// Arm the gate: the interest's next wait parks after its pre-checks, before
    /// its receive, until released.
    #[cfg(test)]
    pub fn arm_wait_gate(gate: &Arc<(Mutex<bool>, Condvar)>) {
        *gate.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    /// Release the parked wait: it goes on to its receive.
    #[cfg(test)]
    pub fn release_wait_gate(gate: &Arc<(Mutex<bool>, Condvar)>) {
        let (open, wake) = &**gate;
        *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }

    /// Give this consumer's interest up. The underlying read ends only if this was
    /// the last interest in it; a lock's cancellation of this token needs nobody to
    /// call this.
    pub fn cancel(self) {
        // The trip runs this interest's own release (the registration), on this
        // thread when the token has not tripped yet.
        self.token.cancel();
    }

    /// Wait for the run's answer. The checks before the receive are the prompt exit:
    /// a world already closed, or an interest already given up, ends the wait at
    /// once. What decides ACCEPTANCE is the receive itself: under the registry's
    /// hold, the answer is accepted only if admission is still open on this
    /// interest's generation and this interest is not given up — so an answer whose
    /// send crossed the lock, or whose consumer gave up, is never shown. An
    /// accepted status answer also feeds the registry's shared per-target snapshot
    /// (WI-809), at that same acceptance and under those same checks. The only
    /// waiting is bounded by [`HANG_GUARD`], a generous hang guard; what the wait
    /// returns is decided by the answer, a trip, a give-up or the close — never by
    /// the clock (GOTCHA-332).
    pub fn wait(&self) -> Answer {
        loop {
            if !self.registry.admission_for(self.class, self.stamp) {
                return Answer::Discarded;
            }
            if self.token.is_cancelled() {
                return Answer::Cancelled;
            }
            #[cfg(test)]
            self.wait_entered.store(true, SeqCst);
            // The test's latch parks the wait here — after its checks, before its
            // receive — so a regression can land a close on a wait that cannot yet
            // have consumed anything, then release it. Never compiled outside tests.
            #[cfg(test)]
            {
                let (gate_open, gate_wake) = &*self.wait_gate;
                let mut open = gate_open.lock().unwrap_or_else(PoisonError::into_inner);
                let mut strikes = 0;
                while !*open {
                    let (guard, timeout) = gate_wake
                        .wait_timeout(open, HANG_GUARD)
                        .unwrap_or_else(PoisonError::into_inner);
                    open = guard;
                    if timeout.timed_out() {
                        strikes += 1;
                        assert!(
                            strikes < 2,
                            "the test's receive-entry gate never opened — deadlock?"
                        );
                    } else {
                        strikes = 0;
                    }
                }
            }
            match self.receiver.recv_timeout(HANG_GUARD) {
                // A buffered answer arrives here at once — after the checks above —
                // and an interest given up while this slept wakes it with its `Gone`.
                Ok(Outcome::Gone) => return Answer::Cancelled,
                Ok(outcome) => {
                    return self.registry.accept_for(
                        &self.key,
                        self.class,
                        self.stamp,
                        &self.token,
                        outcome,
                    )
                }
                // The guard, not a timing assertion: look once more.
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Answer::Discarded,
            }
        }
    }

    /// One consumer going: the run's interest count drops, and the last one removes
    /// the run and ends the underlying read — outside the registry's lock.
    fn release(&self) {
        self.registry
            .release_interest(&self.key, &self.run, self.id);
    }
}

impl Drop for Interest {
    fn drop(&mut self) {
        self.release();
    }
}
