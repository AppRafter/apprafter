// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The same-leaf close policy state and quit admission (WI-943, R3):
//! the close lifecycle [`Stage`], the write mark and the quit latch are
//! ordinary data fields of the close core's single leaf, and this child
//! module keeps that data, the one grant/reset helpers and the two crate
//! entry points beside the leaf without widening its privacy. A
//! [`QuitGrant`] is a move-only value minted only by the leaf grant
//! helper; an eventual wrapper consumes it to call the existing app quit
//! after the guard is released, and dropping it has no effect and resets
//! no latch.

use std::time::{Duration, Instant};

use super::{
    CloseCore, ClosePhase, CloseRefusal, Expected, LeafState, OpHandle, OpIdentity, Pipeline,
};

/// The same-leaf close-policy stage: data only — no payload, callback,
/// guard or duplicate expected operation lives in a variant. `Sampling`
/// owns the full consumed expected value including its original
/// deadline, and `Ready` retains the full accepted identity. R3
/// constructs the `Idle` and `Proof1` entries, R4 additionally constructs
/// `Sampling`, `Notice` and `Ready`, and R5 additionally constructs
/// `Persisting` and `Proof2` (re-entering `Notice`); R6 now establishes
/// `MainQueued`.
#[derive(Clone, Debug)]
pub(super) enum Stage {
    Idle,
    Proof1,
    Notice,
    Persisting,
    Proof2,
    Sampling(Expected),
    Ready(OpIdentity),
    MainQueued,
}

/// The one quit authority: minted only by the leaf grant helper, once
/// per terminal admission. Move-only — no `Clone`, `Copy` or `Default`,
/// no public constructor, no grant query and no native effect in this
/// slice. Dropping a grant has no effect and resets no latch.
#[derive(Debug)]
pub(crate) struct QuitGrant {
    _private: (),
}

/// One fresh close ask's outcome: a new Proof1 operation, the one-shot
/// quit grant, or `Dead` — no authority, including an already-requested
/// terminal ask.
#[derive(Debug)]
pub(crate) enum AskOutcome {
    Asked {
        #[allow(dead_code)]
        pipeline: Pipeline,
        handle: OpHandle,
        deadline: Instant,
    },
    Quit(QuitGrant),
    Dead,
}

impl LeafState {
    /// Clears the policy continuation only: stage to `Idle`, write mark
    /// dropped. Never touches `quit_requested` or physical occupancy.
    pub(super) fn reset_continuation(&mut self) {
        self.stage = Stage::Idle;
        self.write_admitted = None;
    }

    /// The single quit latch. `None` without any mutation once
    /// `quit_requested` already holds; otherwise latches terminal,
    /// clears every logical identity, the expected operation, the stage
    /// (including a consumed `Sampling`) and the write mark — never the
    /// physical slots — then mints the unique grant.
    pub(super) fn grant_quit(&mut self) -> Option<QuitGrant> {
        if self.quit_requested {
            return None;
        }
        self.terminal = true;
        self.invalidate_current();
        self.current_registration = None;
        self.quit_requested = true;
        Some(QuitGrant { _private: () })
    }
}

impl CloseCore {
    /// One fresh close ask under a single leaf guard. A terminal leaf at
    /// entry means this call is itself a fresh close event and is
    /// admitted through the same one-shot grant helper: `Quit`, or
    /// `Dead` once the terminal request already latched. Otherwise the
    /// leaf's own readiness fact (WI-953) is tested under THIS SAME
    /// guard: a fresh user-event ask with no ready Notice consumer uses
    /// the existing one-shot causal quit grant — never an ambiguous
    /// `Dead` — and the latch answers every later ask `Dead`. WI-954
    /// prevents the close on MAIN and drives the grant through the
    /// existing quit flow; WI-953 adds no CloseRequested arm and no
    /// default window destruction. Stale asynchronous completions stay
    /// `Dead`/no effect. Otherwise the leaf begins a pipeline and issues
    /// Proof1 with `Some(budget)` at the supplied `now`; the stage
    /// becomes [`Stage::Proof1`] and the actual once-stamped deadline is
    /// returned unchanged. A checked epoch/op/deadline exhaustion caused
    /// by those two calls inside this one transition grants quit exactly
    /// once, while generic refusals never grant. No wrapper call,
    /// callback, unlocked gap, clock read or external effect happens
    /// under the guard.
    pub(crate) fn begin_close_ask(&self, budget: Duration, now: Instant) -> AskOutcome {
        let mut leaf = self.lock();
        if leaf.terminal {
            return quit_or_dead(&mut leaf);
        }
        if !leaf.consumer_ready() {
            return quit_or_dead(&mut leaf);
        }
        let pipeline = match leaf.begin_pipeline() {
            Ok(pipeline) => pipeline,
            Err(CloseRefusal::Closed) => return quit_or_dead(&mut leaf),
            Err(CloseRefusal::NoPipeline | CloseRefusal::Busy) => return AskOutcome::Dead,
        };
        let handle = match leaf.issue(&pipeline, ClosePhase::Proof1, Some(budget), now) {
            Ok(handle) => handle,
            Err(CloseRefusal::Closed) => return quit_or_dead(&mut leaf),
            Err(CloseRefusal::NoPipeline | CloseRefusal::Busy) => return AskOutcome::Dead,
        };
        // The successful issue just stamped this Proof1 deadline; the
        // stored instant is returned, never recomputed from a clock.
        let stamped = match leaf.expected {
            Some(expected) => expected.deadline,
            None => None,
        };
        let Some(deadline) = stamped else {
            return AskOutcome::Dead;
        };
        leaf.stage = Stage::Proof1;
        AskOutcome::Asked {
            pipeline,
            handle,
            deadline,
        }
    }

    /// Admits an explicit fresh Quit or OwnerLoss EVENT only — never a
    /// completion path and never taking a pipeline — through the same
    /// single leaf latch as [`CloseCore::begin_close_ask`]. Provenance:
    /// the caller observed the explicit quit request or the tray owner
    /// loss outside the leaf; the leaf only latches the terminal
    /// admission once and answers `None` for every later event.
    #[allow(dead_code)]
    pub(crate) fn invalidate_quit(&self) -> Option<QuitGrant> {
        let mut leaf = self.lock();
        leaf.grant_quit()
    }
}

/// Grants under a guard that already saw a caused exhaustion or an
/// entry-terminal leaf: the first admission receives
/// [`AskOutcome::Quit`], every later one [`AskOutcome::Dead`].
fn quit_or_dead(leaf: &mut LeafState) -> AskOutcome {
    match leaf.grant_quit() {
        Some(grant) => AskOutcome::Quit(grant),
        None => AskOutcome::Dead,
    }
}

/// The R4 stamped proof sampling, commit, expiry and Notice/seen-path
/// policy (WI-944), a `pub(crate)` child beside the same leaf.
#[path = "close_policy_sampling.rs"]
pub(crate) mod sampling;

/// The R5 persistence policy (WI-945): Continue reservation before
/// submission, admitted-once write entry and full-authority completion
/// beside the same leaf.
#[path = "close_policy_persist.rs"]
pub(crate) mod persist;

/// The R6 main admission and final hide policy (WI-946): ReadyProof-gated
/// genuine MainQueued reservation and the strict final decision order
/// beside the same leaf.
#[path = "close_policy_main.rs"]
pub(crate) mod main;

/// The R7 dormant main-job parking handoff (WI-947): the sealed queue_job
/// producer, identity-scoped disposal and the actor-owned capacity-one
/// parking beside the same leaf.
#[path = "close_policy_park.rs"]
pub(crate) mod park;

/// The dormant close coordinator runtime (WI-950): the cold handle, the
/// one-shot serialized executor and the [`CloseEffects`] adapter seam,
/// a `pub(crate)` child of the policy subtree so the R7 sealed
/// `queue_job`/`MainJob`/`MainParking` APIs remain its legitimate
/// access — no duplicate job, reservation or identity authority.
#[path = "close_runtime.rs"]
pub(crate) mod runtime;

#[cfg(test)]
#[path = "close_policy_state_tests.rs"]
mod tests;
