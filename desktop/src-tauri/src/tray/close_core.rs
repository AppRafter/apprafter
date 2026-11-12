// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The dormant close identity/deadline core (WI-938, S1a1). One
//! [`CloseCore`] owns a single private leaf (`Mutex<LeafState>`): checked
//! epoch/token/op counters, a terminal latch, the current pipeline's epoch
//! with its retained optional notice token, and the one expected
//! operation's full identity (epoch, op, phase, token) plus its
//! once-stamped optional deadline. Every API runs under that one guard —
//! no `MutexGuard` escapes and no foreign payload, callback, clock, I/O or
//! native effect lives here; outcomes are owned in-memory data for the
//! later S1b policy. Settlement is one-shot and identity-first: the
//! terminal latch and the FULL stored identity are validated before any
//! deadline comparison — a mismatch settles `Dead` untouched, a full match
//! settles exactly once, and any checked counter or deadline-arithmetic
//! exhaustion closes admission terminally and invalidates pipeline and
//! expectation atomically.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The phase tag one issued operation carries — data only, no authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClosePhase {
    Proof1,
    Persisting,
    Proof2,
    MainQueued,
}

/// Opaque identity of one begun pipeline (its checked epoch); a stale
/// pipeline handle validates against nothing once superseded or closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pipeline {
    epoch: u64,
}

/// Opaque notice token minted for the current pipeline; zero is never
/// minted or issued (only the test helper constructs malformed tokens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoticeToken {
    token: u32,
}

/// Move-only handle to one issued operation; carries no authority — the
/// leaf rechecks its full identity, and dropping it fabricates no reply.
/// Equality is plain identity data comparison; it grants nothing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OpHandle {
    identity: OpIdentity,
}

/// Full operation identity stored in the leaf and carried by handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpIdentity {
    epoch: u64,
    op: u64,
    phase: ClosePhase,
    token: Option<u32>,
}

/// The one expected operation: identity plus its once-stamped deadline.
#[derive(Clone, Copy, Debug)]
struct Expected {
    identity: OpIdentity,
    deadline: Option<Instant>,
}

/// The whole core state behind the single mutex. Data only.
struct LeafState {
    epoch_counter: u64,
    token_counter: u32,
    op_counter: u64,
    terminal: bool,
    current_epoch: Option<u64>,
    current_token: Option<u32>,
    expected: Option<Expected>,
}

impl LeafState {
    /// Latches terminal closure and clears every live identity at once.
    fn close_terminally(&mut self) {
        self.terminal = true;
        self.current_epoch = None;
        self.current_token = None;
        self.expected = None;
    }
}

/// Data-only verdict for settling one [`OpHandle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettleOutcome {
    /// Full match inside the deadline; consumed exactly once.
    Current,
    /// Full match past the once-stamped deadline; consumed once — the
    /// S1b policy maps this to its quit path, nothing fires here.
    Expired { deadline: Instant },
    /// Matches nothing: closed, settled, invalidated or mismatched; expectation stays untouched.
    Dead,
}

/// Why an admission was refused: `Closed` implies a terminally closed core, `NoPipeline` open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseRefusal {
    NoPipeline,
    Closed,
}

/// The dormant close core: one mutex-guarded leaf; the constructor starts
/// nothing and every outcome is owned in-memory data.
pub(crate) struct CloseCore {
    leaf: Mutex<LeafState>,
}

impl CloseCore {
    /// A new empty core: counters at zero, nothing current or expected.
    pub(crate) fn new() -> Self {
        Self {
            leaf: Mutex::new(LeafState {
                epoch_counter: 0,
                token_counter: 0,
                op_counter: 0,
                terminal: false,
                current_epoch: None,
                current_token: None,
                expected: None,
            }),
        }
    }

    /// Locks the leaf, recovering a poisoned guard by its inner data.
    fn lock(&self) -> MutexGuard<'_, LeafState> {
        self.leaf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Begins a new pipeline: mints the next checked epoch, publishes it
    /// as current and immediately invalidates the previous pipeline's
    /// token and expected operation; epoch exhaustion closes terminally.
    pub(crate) fn begin_pipeline(&self) -> Result<Pipeline, CloseRefusal> {
        let mut leaf = self.lock();
        if leaf.terminal {
            return Err(CloseRefusal::Closed);
        }
        let Some(epoch) = leaf.epoch_counter.checked_add(1) else {
            leaf.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        leaf.epoch_counter = epoch;
        leaf.current_epoch = Some(epoch);
        leaf.current_token = None;
        leaf.expected = None;
        Ok(Pipeline { epoch })
    }

    /// Mints — or idempotently re-returns — the current pipeline's nonzero
    /// notice token, retained at the leaf and copied FROM it into every
    /// later issue; exhaustion closes terminally instead of aliasing zero.
    pub(crate) fn mint_notice(&self, pipeline: &Pipeline) -> Result<NoticeToken, CloseRefusal> {
        let mut leaf = self.lock();
        if leaf.terminal {
            return Err(CloseRefusal::Closed);
        }
        if leaf.current_epoch != Some(pipeline.epoch) {
            return Err(CloseRefusal::NoPipeline);
        }
        if let Some(token) = leaf.current_token {
            return Ok(NoticeToken { token });
        }
        let Some(token) = leaf.token_counter.checked_add(1) else {
            leaf.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        leaf.token_counter = token;
        leaf.current_token = Some(token);
        Ok(NoticeToken { token })
    }

    /// Issues one phase-tagged operation against the named current
    /// pipeline: the token is copied FROM the leaf (if any), a distinct op
    /// number is minted, and an optional deadline is stamped once from the
    /// sample and budget with checked arithmetic; any previously expected
    /// operation — even an equal retry — becomes stale, and exhaustion
    /// closes terminally instead of stamping an unusable deadline.
    pub(crate) fn issue(
        &self,
        pipeline: &Pipeline,
        phase: ClosePhase,
        budget: Option<Duration>,
        now: Instant,
    ) -> Result<OpHandle, CloseRefusal> {
        let mut leaf = self.lock();
        if leaf.terminal {
            return Err(CloseRefusal::Closed);
        }
        let epoch = match leaf.current_epoch {
            Some(epoch) if epoch == pipeline.epoch => epoch,
            _ => return Err(CloseRefusal::NoPipeline),
        };
        let deadline = match budget.map(|budget| now.checked_add(budget)) {
            Some(None) => {
                leaf.close_terminally();
                return Err(CloseRefusal::Closed);
            }
            stamped => stamped.flatten(),
        };
        let Some(op) = leaf.op_counter.checked_add(1) else {
            leaf.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        leaf.op_counter = op;
        let identity = OpIdentity {
            epoch,
            op,
            phase,
            token: leaf.current_token,
        };
        leaf.expected = Some(Expected { identity, deadline });
        Ok(OpHandle { identity })
    }

    /// Settles one sample under one guard, validating the terminal latch
    /// and FULL stored identity before any deadline comparison: a full
    /// match consumes the expectation exactly once, every mismatch or
    /// closed core is `Dead` that leaves the real expectation untouched.
    pub(crate) fn settle(&self, handle: &OpHandle, now: Instant) -> SettleOutcome {
        let mut leaf = self.lock();
        if leaf.terminal {
            return SettleOutcome::Dead;
        }
        let Some(expected) = leaf
            .expected
            .filter(|expected| expected.identity == handle.identity)
        else {
            return SettleOutcome::Dead;
        };
        leaf.expected = None;
        match expected.deadline {
            Some(deadline) if now >= deadline => SettleOutcome::Expired { deadline },
            _ => SettleOutcome::Current,
        }
    }

    /// Observes the once-stamped deadline without consuming it; `None` when
    /// nothing admissible matches, inner `None` when no deadline was issued.
    pub(crate) fn observe_deadline(&self, handle: &OpHandle) -> Option<Option<Instant>> {
        let leaf = self.lock();
        let expected = leaf
            .expected
            .filter(|expected| expected.identity == handle.identity)?;
        if leaf.terminal {
            return None;
        }
        Some(expected.deadline)
    }

    /// Cancels by notice token: a match with the retained token kills the
    /// logical current pipeline and expectation, leaving the core open; an
    /// unknown, zero or stale token affects nothing and answers false.
    pub(crate) fn cancel_notice(&self, token: NoticeToken) -> bool {
        let mut leaf = self.lock();
        let matches = !leaf.terminal
            && (leaf.current_token == Some(token.token)
                || leaf
                    .expected
                    .is_some_and(|expected| expected.identity.token == Some(token.token)));
        if matches {
            leaf.current_epoch = None;
            leaf.current_token = None;
            leaf.expected = None;
        }
        matches
    }

    /// Ordinarily invalidates the matching current pipeline (its identity,
    /// token and expectation), leaving the core open; a mismatch changes
    /// nothing and answers false.
    pub(crate) fn invalidate(&self, pipeline: &Pipeline) -> bool {
        let mut leaf = self.lock();
        if leaf.terminal || leaf.current_epoch != Some(pipeline.epoch) {
            return false;
        }
        leaf.current_epoch = None;
        leaf.current_token = None;
        leaf.expected = None;
        true
    }

    /// Terminally invalidates the whole core in one guard — every handle
    /// dead, all later work refused; idempotent.
    pub(crate) fn invalidate_terminal(&self) {
        self.lock().close_terminally();
    }
}

#[cfg(test)]
impl CloseCore {
    /// Test-only counter seeding for the checked-exhaustion fixtures;
    /// production construction always starts from zero.
    pub(crate) fn seed_counters(&self, epoch: u64, token: u32, op: u64) {
        let mut leaf = self.lock();
        leaf.epoch_counter = epoch;
        leaf.token_counter = token;
        leaf.op_counter = op;
    }
}

#[cfg(test)]
impl NoticeToken {
    /// Test-only malformed token (e.g. zero) for negative validation.
    pub(crate) fn malformed(raw: u32) -> Self {
        Self { token: raw }
    }
}

#[cfg(test)]
impl OpHandle {
    /// Test-only malformed handle from raw identity parts, so each
    /// identity field can be perturbed independently.
    pub(crate) fn malformed(epoch: u64, op: u64, phase: ClosePhase, token: Option<u32>) -> Self {
        Self {
            identity: OpIdentity {
                epoch,
                op,
                phase,
                token,
            },
        }
    }

    /// Test-only readback of the carried identity parts.
    pub(crate) fn parts(&self) -> (u64, u64, ClosePhase, Option<u32>) {
        (
            self.identity.epoch,
            self.identity.op,
            self.identity.phase,
            self.identity.token,
        )
    }
}

#[cfg(test)]
#[path = "close_core_tests.rs"]
mod tests;
