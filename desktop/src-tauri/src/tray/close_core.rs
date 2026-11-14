// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The dormant close identity core (WI-938, S1a1; WI-939, S1a2). One
//! [`CloseCore`] owns a single private leaf (`Mutex<LeafState>`): checked
//! epoch/token/op counters, a terminal latch, the current pipeline's epoch
//! with its retained optional notice token, and the one expected
//! operation's full identity (epoch, op, phase, token) plus its
//! once-stamped optional deadline, and one authoritative owner stamp per
//! physical job kind. Every API runs under that one guard —
//! no `MutexGuard` escapes and no foreign payload, callback, clock, I/O or
//! native effect lives here; outcomes are owned in-memory data for the
//! later S1b policy. Settlement is one-shot and identity-first: the
//! terminal latch and the FULL stored identity are validated before any
//! deadline comparison — a mismatch settles `Dead` untouched, a full match
//! settles exactly once, and any checked counter or deadline-arithmetic
//! exhaustion closes admission terminally and invalidates pipeline and
//! expectation atomically. A reserved operation additionally requires
//! its physical slot: only the checked admission boundary settles it,
//! and only its owning guard's actual drop releases the stamp.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The phase tag one issued operation carries — data only, no authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClosePhase {
    Proof1,
    Persisting,
    Proof2,
    MainQueued,
}

/// The physical job kind one authoritative slot holds: at most one
/// persistence job and one main job exist for the whole core lifetime,
/// across every logical cancellation, invalidation and new pipeline,
/// until the job's actual owning guard is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotKind {
    Persist,
    Main,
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

impl NoticeToken {
    /// The crate-narrow view of the minted token as the wire's request id
    /// (WI-951): reading the value out for the `tray_info` read — never a
    /// way back in. A raw id converts to a token only through
    /// [`CloseCore::retained_notice`]'s current-retention match; no
    /// constructor from a raw id exists anywhere else.
    pub(crate) fn request_id(&self) -> u32 {
        self.token
    }
}

/// Move-only handle to one issued operation; carries no authority — the
/// leaf rechecks its full identity, and dropping it fabricates no reply.
/// Equality is plain identity data comparison; it grants nothing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OpHandle {
    identity: OpIdentity,
}

impl OpHandle {
    /// The crate-narrow view of the carried operation's number (WI-951),
    /// for the coordinator's completion-slot matching. Plain identity
    /// data: it grants no authority and consumes nothing.
    pub(crate) fn operation(&self) -> u64 {
        self.identity.op
    }

    /// The crate-narrow view of the notice request id the carried
    /// operation belongs to, when its pipeline had minted one.
    pub(crate) fn notice_request(&self) -> Option<u32> {
        self.identity.token
    }
}

/// Full operation identity stored in the leaf and carried by handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpIdentity {
    epoch: u64,
    op: u64,
    phase: ClosePhase,
    token: Option<u32>,
}

/// The one expected operation: identity, its once-stamped deadline and
/// the physical kind its reservation requires (`None` for the primitive
/// unreserved plumbing).
#[derive(Clone, Copy, Debug)]
struct Expected {
    identity: OpIdentity,
    deadline: Option<Instant>,
    required: Option<SlotKind>,
}

/// Move-only owning guard for the one reserved persistence job: it
/// holds the same core Arc and the exact owner stamp installed at
/// reserve time, and is moved INTO the queued job before dispatch —
/// the caller and every observer retain no owning copy. Dropping it
/// releases the slot only while that exact stamp still owns it, so a
/// stale or duplicate release can never erase a newer occupant.
/// Construction starts nothing.
pub(crate) struct PersistReservation {
    core: Arc<CloseCore>,
    stamp: u64,
}

impl Drop for PersistReservation {
    fn drop(&mut self) {
        self.core.release_slot(SlotKind::Persist, self.stamp);
    }
}

/// Move-only owning guard for the one reserved main job, symmetric with
/// [`PersistReservation`]: normal completion, unwind, a synchronous
/// dispatch refusal and a returned unaccepted closure each drop it
/// exactly once, outside every surrounding guard.
pub(crate) struct MainReservation {
    core: Arc<CloseCore>,
    stamp: u64,
}

impl Drop for MainReservation {
    fn drop(&mut self) {
        self.core.release_slot(SlotKind::Main, self.stamp);
    }
}

/// The whole core state behind the single mutex. Data only: the R1/R2
/// counters, identities and slots plus the R3 policy continuation
/// (stage, write mark) and the quit latch, owned by the policy child.
struct LeafState {
    epoch_counter: u64,
    token_counter: u32,
    op_counter: u64,
    terminal: bool,
    current_epoch: Option<u64>,
    current_token: Option<u32>,
    expected: Option<Expected>,
    persist_slot: Option<u64>,
    main_slot: Option<u64>,
    stage: policy::Stage,
    write_admitted: Option<u64>,
    quit_requested: bool,
}

impl LeafState {
    /// Latches terminal closure and clears every live identity at once.
    /// The physical slots are deliberately untouched: logical authority
    /// retires, occupancy stays until the actual guards drop. A call on
    /// an already-terminal leaf is a no-op that leaves the policy
    /// continuation untouched.
    fn close_terminally(&mut self) {
        if self.terminal {
            return;
        }
        self.terminal = true;
        self.current_epoch = None;
        self.current_token = None;
        self.expected = None;
        self.reset_continuation();
    }

    /// Reads the exact stamp currently owning the named slot.
    fn slot(&self, kind: SlotKind) -> Option<u64> {
        match kind {
            SlotKind::Persist => self.persist_slot,
            SlotKind::Main => self.main_slot,
        }
    }

    /// Installs or clears the named slot's owner stamp in place.
    fn set_slot(&mut self, kind: SlotKind, stamp: Option<u64>) {
        match kind {
            SlotKind::Persist => self.persist_slot = stamp,
            SlotKind::Main => self.main_slot = stamp,
        }
    }

    /// Leaf half of [`CloseCore::begin_pipeline`] for a caller that
    /// already holds the leaf guard: identical checks and transitions,
    /// no locking.
    fn begin_pipeline(&mut self) -> Result<Pipeline, CloseRefusal> {
        if self.terminal {
            return Err(CloseRefusal::Closed);
        }
        let Some(epoch) = self.epoch_counter.checked_add(1) else {
            self.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        self.epoch_counter = epoch;
        self.current_epoch = Some(epoch);
        self.current_token = None;
        self.expected = None;
        self.reset_continuation();
        Ok(Pipeline { epoch })
    }

    /// Leaf half of [`CloseCore::issue`] for a caller that already holds
    /// the leaf guard: identical validation order, checked arithmetic and
    /// terminal transitions, no locking.
    fn issue(
        &mut self,
        pipeline: &Pipeline,
        phase: ClosePhase,
        budget: Option<Duration>,
        now: Instant,
    ) -> Result<OpHandle, CloseRefusal> {
        if self.terminal {
            return Err(CloseRefusal::Closed);
        }
        let epoch = match self.current_epoch {
            Some(epoch) if epoch == pipeline.epoch => epoch,
            _ => return Err(CloseRefusal::NoPipeline),
        };
        let deadline = match budget.map(|budget| now.checked_add(budget)) {
            Some(None) => {
                self.close_terminally();
                return Err(CloseRefusal::Closed);
            }
            stamped => stamped.flatten(),
        };
        let Some(op) = self.op_counter.checked_add(1) else {
            self.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        self.op_counter = op;
        let identity = OpIdentity {
            epoch,
            op,
            phase,
            token: self.current_token,
        };
        self.expected = Some(Expected {
            identity,
            deadline,
            required: None,
        });
        self.reset_continuation();
        Ok(OpHandle { identity })
    }

    /// Leaf half of [`CloseCore::mint_notice`] for a caller that already
    /// holds the leaf guard: identical idempotent validation order and
    /// checked arithmetic, no locking.
    fn mint_notice(&mut self, pipeline: &Pipeline) -> Result<NoticeToken, CloseRefusal> {
        if self.terminal {
            return Err(CloseRefusal::Closed);
        }
        if self.current_epoch != Some(pipeline.epoch) {
            return Err(CloseRefusal::NoPipeline);
        }
        if let Some(token) = self.current_token {
            return Ok(NoticeToken { token });
        }
        let Some(token) = self.token_counter.checked_add(1) else {
            self.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        self.token_counter = token;
        self.current_token = Some(token);
        Ok(NoticeToken { token })
    }

    /// Leaf half of [`CloseCore::reserve_persist`] for a caller that
    /// already holds the leaf guard: identical validation order and
    /// transitions, no locking, and no Arc-owning reservation — the
    /// returned stamp is the exact successful physical-slot stamp from
    /// which the wrapper builds its owning guard outside the lock.
    fn reserve_persist(&mut self, pipeline: &Pipeline) -> Result<(u64, OpHandle), CloseRefusal> {
        if self.terminal {
            return Err(CloseRefusal::Closed);
        }
        let epoch = match self.current_epoch {
            Some(epoch) if epoch == pipeline.epoch => epoch,
            _ => return Err(CloseRefusal::NoPipeline),
        };
        if self.persist_slot.is_some() {
            return Err(CloseRefusal::Busy);
        }
        let Some(op) = self.op_counter.checked_add(1) else {
            self.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        self.op_counter = op;
        let identity = OpIdentity {
            epoch,
            op,
            phase: ClosePhase::Persisting,
            token: self.current_token,
        };
        self.expected = Some(Expected {
            identity,
            deadline: None,
            required: Some(SlotKind::Persist),
        });
        self.persist_slot = Some(op);
        self.reset_continuation();
        Ok((op, OpHandle { identity }))
    }

    /// Leaf half of [`CloseCore::reserve_main`] for a caller that already
    /// holds the leaf guard: identical validation order and transitions,
    /// no locking, and no Arc-owning reservation — the returned stamp is
    /// the exact successful physical-slot stamp from which the wrapper
    /// builds its owning guard outside the lock.
    fn reserve_main(
        &mut self,
        pipeline: &Pipeline,
        budget: Duration,
        now: Instant,
    ) -> Result<(u64, OpHandle, Instant), CloseRefusal> {
        if self.terminal {
            return Err(CloseRefusal::Closed);
        }
        let epoch = match self.current_epoch {
            Some(epoch) if epoch == pipeline.epoch => epoch,
            _ => return Err(CloseRefusal::NoPipeline),
        };
        if self.main_slot.is_some() {
            return Err(CloseRefusal::Busy);
        }
        let deadline = match now.checked_add(budget) {
            Some(deadline) => deadline,
            None => {
                self.close_terminally();
                return Err(CloseRefusal::Closed);
            }
        };
        let Some(op) = self.op_counter.checked_add(1) else {
            self.close_terminally();
            return Err(CloseRefusal::Closed);
        };
        self.op_counter = op;
        let identity = OpIdentity {
            epoch,
            op,
            phase: ClosePhase::MainQueued,
            token: self.current_token,
        };
        self.expected = Some(Expected {
            identity,
            deadline: Some(deadline),
            required: Some(SlotKind::Main),
        });
        self.main_slot = Some(op);
        self.reset_continuation();
        Ok((op, OpHandle { identity }, deadline))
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

/// Why an admission was refused: a terminally closed core (`Closed`), no
/// current pipeline (`NoPipeline`) or an occupied physical kind (`Busy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseRefusal {
    NoPipeline,
    Busy,
    Closed,
}

/// The dormant close core: one mutex-guarded leaf; the constructor starts
/// nothing and every outcome is owned in-memory data.
pub(crate) struct CloseCore {
    leaf: Mutex<LeafState>,
}

impl CloseCore {
    /// A new empty core: counters at zero, nothing current or expected,
    /// every physical slot free; the constructor starts nothing.
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            leaf: Mutex::new(LeafState {
                epoch_counter: 0,
                token_counter: 0,
                op_counter: 0,
                terminal: false,
                current_epoch: None,
                current_token: None,
                expected: None,
                persist_slot: None,
                main_slot: None,
                stage: policy::Stage::Idle,
                write_admitted: None,
                quit_requested: false,
            }),
        })
    }

    /// Locks the leaf, recovering a poisoned guard by its inner data.
    fn lock(&self) -> MutexGuard<'_, LeafState> {
        self.leaf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The exact compare-and-clear a dropped owning guard performs:
    /// releases the named slot only while `stamp` still owns it, so a
    /// stale or duplicate release can never erase a newer occupant.
    /// Callers acquire the leaf only after every surrounding guard is
    /// gone.
    fn release_slot(&self, kind: SlotKind, stamp: u64) -> bool {
        let mut leaf = self.lock();
        if leaf.slot(kind) == Some(stamp) {
            leaf.set_slot(kind, None);
            true
        } else {
            false
        }
    }

    /// Begins a new pipeline: mints the next checked epoch, publishes it
    /// as current and immediately invalidates the previous pipeline's
    /// token and expected operation; epoch exhaustion closes terminally.
    fn begin_pipeline(&self) -> Result<Pipeline, CloseRefusal> {
        let mut leaf = self.lock();
        leaf.begin_pipeline()
    }

    /// Mints — or idempotently re-returns — the current pipeline's nonzero
    /// notice token, retained at the leaf and copied FROM it into every
    /// later issue; exhaustion closes terminally instead of aliasing zero.
    fn mint_notice(&self, pipeline: &Pipeline) -> Result<NoticeToken, CloseRefusal> {
        let mut leaf = self.lock();
        leaf.mint_notice(pipeline)
    }

    /// Issues one phase-tagged operation against the named current
    /// pipeline: the token is copied FROM the leaf (if any), a distinct op
    /// number is minted, and an optional deadline is stamped once from the
    /// sample and budget with checked arithmetic; any previously expected
    /// operation — even an equal retry — becomes stale, and exhaustion
    /// closes terminally instead of stamping an unusable deadline.
    fn issue(
        &self,
        pipeline: &Pipeline,
        phase: ClosePhase,
        budget: Option<Duration>,
        now: Instant,
    ) -> Result<OpHandle, CloseRefusal> {
        let mut leaf = self.lock();
        leaf.issue(pipeline, phase, budget, now)
    }

    /// Reserves the one persistence slot and issues its `Persisting`
    /// operation atomically under one guard: the terminal latch, the
    /// current pipeline and the physical slot are validated before
    /// anything is minted, so a busy or refused request replaces no
    /// legitimate expectation; the retained notice token is copied FROM
    /// the leaf and no deadline is stamped — blocking persistence
    /// carries no invented wall-time promise. Checked op exhaustion
    /// closes admission terminally. The wrapper locks once in a lexical
    /// block, keeps only the leaf's returned (stamp, handle) data, and
    /// builds the Arc-owning reservation from the exact stamp outside
    /// that block, with no fallible step in between; the returned guard
    /// is moved into the queued job before dispatch.
    fn reserve_persist(
        core: &Arc<Self>,
        pipeline: &Pipeline,
    ) -> Result<(PersistReservation, OpHandle), CloseRefusal> {
        let (stamp, handle) = {
            let mut leaf = core.lock();
            leaf.reserve_persist(pipeline)?
        };
        Ok((
            PersistReservation {
                core: Arc::clone(core),
                stamp,
            },
            handle,
        ))
    }

    /// Reserves the one main slot and issues its `MainQueued` operation
    /// atomically under one guard, returning the owning guard, the
    /// operation handle and the once-stamped checked deadline. The
    /// terminal latch, current pipeline and physical slot are validated
    /// before anything is minted, so a busy or refused request replaces
    /// no legitimate expectation; deadline or op exhaustion closes
    /// admission terminally instead of stamping an unusable budget.
    /// The wrapper locks once in a lexical block, keeps only the leaf's
    /// returned (stamp, handle, deadline) data, and builds the
    /// Arc-owning reservation from the exact stamp outside that block,
    /// with no fallible step in between; the guard moves INTO the
    /// dispatched closure before submission.
    fn reserve_main(
        core: &Arc<Self>,
        pipeline: &Pipeline,
        budget: Duration,
        now: Instant,
    ) -> Result<(MainReservation, OpHandle, Instant), CloseRefusal> {
        let (stamp, handle, deadline) = {
            let mut leaf = core.lock();
            leaf.reserve_main(pipeline, budget, now)?
        };
        Ok((
            MainReservation {
                core: Arc::clone(core),
                stamp,
            },
            handle,
            deadline,
        ))
    }

    /// Settles one sample under one guard, validating the terminal latch
    /// and FULL stored identity before any deadline comparison: a full
    /// match consumes the expectation exactly once, every mismatch or
    /// closed core is `Dead` that leaves the real expectation untouched.
    fn settle(&self, handle: &OpHandle, now: Instant) -> SettleOutcome {
        let mut leaf = self.lock();
        if leaf.terminal {
            return SettleOutcome::Dead;
        }
        let Some(expected) = leaf
            .expected
            .filter(|expected| expected.identity == handle.identity && expected.required.is_none())
        else {
            return SettleOutcome::Dead;
        };
        leaf.expected = None;
        leaf.reset_continuation();
        match expected.deadline {
            Some(deadline) if now >= deadline => SettleOutcome::Expired { deadline },
            _ => SettleOutcome::Current,
        }
    }

    /// The checked admission boundary for a reserved operation's
    /// completion, returning data only: under one guard it validates
    /// the terminal latch, the FULL expected identity (epoch, op,
    /// phase, token), the required physical kind and the exact owner
    /// stamp BEFORE any deadline classification. A wrong phase, kind
    /// or stamp, or a missing slot, is `Dead` even if expired and
    /// leaves the real operation untouched; a full match consumes the
    /// expectation exactly once (`Current` or `Expired`) and frees no
    /// physical slot — only the owning guard's actual drop releases
    /// it. A cancellation committed after deadline observation wins by
    /// clearing the expectation this boundary then finds gone.
    fn admit_reserved(&self, handle: &OpHandle, kind: SlotKind, now: Instant) -> SettleOutcome {
        let mut leaf = self.lock();
        if leaf.terminal {
            return SettleOutcome::Dead;
        }
        let Some(expected) = leaf.expected.as_ref() else {
            return SettleOutcome::Dead;
        };
        if expected.identity != handle.identity
            || expected.required != Some(kind)
            || leaf.slot(kind) != Some(expected.identity.op)
        {
            return SettleOutcome::Dead;
        }
        let expected = leaf
            .expected
            .take()
            .expect("the matched expectation is present");
        leaf.reset_continuation();
        match expected.deadline {
            Some(deadline) if now >= deadline => SettleOutcome::Expired { deadline },
            _ => SettleOutcome::Current,
        }
    }

    /// Observes the once-stamped deadline without consuming it; `None` when
    /// nothing admissible matches, inner `None` when no deadline was issued.
    fn observe_deadline(&self, handle: &OpHandle) -> Option<Option<Instant>> {
        let leaf = self.lock();
        let expected = leaf
            .expected
            .filter(|expected| expected.identity == handle.identity)?;
        if leaf.terminal {
            return None;
        }
        Some(expected.deadline)
    }

    /// The crate-narrow, nonforgeable conversion of a raw wire request id
    /// into the retained notice token (WI-951): `Some` only while the open
    /// leaf currently retains that exact token — as the Notice-stage
    /// current token or as the expected operation's token (the Persisting
    /// window, where the stage hides [`Self`]'s current-token read but
    /// Cancel stays reachable). The match is exactly what
    /// [`Self::cancel_notice`] and the Continue admission act on, so a
    /// converted token can never be foreign; an unknown, stale, cancelled,
    /// zero or terminal id converts to nothing. One guard, no foreign
    /// call, no construction outside this match.
    pub(crate) fn retained_notice(&self, request_id: u32) -> Option<NoticeToken> {
        let leaf = self.lock();
        if leaf.terminal {
            return None;
        }
        let retained = leaf.current_token == Some(request_id)
            || leaf
                .expected
                .as_ref()
                .is_some_and(|expected| expected.identity.token == Some(request_id));
        retained.then_some(NoticeToken { token: request_id })
    }

    /// Cancels by notice token: a match with the retained token kills the
    /// logical current pipeline and expectation, leaving the core open; an
    /// unknown, zero or stale token affects nothing and answers false.
    fn cancel_notice(&self, token: NoticeToken) -> bool {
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
            leaf.reset_continuation();
        }
        matches
    }

    /// Ordinarily invalidates the matching current pipeline (its identity,
    /// token and expectation), leaving the core open; a mismatch changes
    /// nothing and answers false.
    fn invalidate(&self, pipeline: &Pipeline) -> bool {
        let mut leaf = self.lock();
        if leaf.terminal || leaf.current_epoch != Some(pipeline.epoch) {
            return false;
        }
        leaf.current_epoch = None;
        leaf.current_token = None;
        leaf.expected = None;
        leaf.reset_continuation();
        true
    }

    /// Terminally invalidates the whole core in one guard — every handle
    /// dead, all later work refused; idempotent.
    fn invalidate_terminal(&self) {
        self.lock().close_terminally();
    }

    /// The ordinary external-loss admission boundary (WI-948 B1): the
    /// native watcher/host/background producers' route into this same
    /// leaf. A terminal leaf or no current pipeline: `false`, nothing
    /// changes. Otherwise the current pipeline's identity, its retained
    /// notice token and the expected operation are cleared and the
    /// policy continuation resets, while the core stays OPEN and every
    /// occupied physical slot stays retained until its actual owning
    /// guard drops. No terminal latch, no quit latch, no `QuitGrant`,
    /// no second epoch authority: a later [`CloseCore::begin_close_ask`]
    /// reopens admission on a fresh epoch, exactly like any new
    /// pipeline.
    pub(crate) fn invalidate_external(&self) -> bool {
        let mut leaf = self.lock();
        if leaf.terminal || leaf.current_epoch.is_none() {
            return false;
        }
        leaf.current_epoch = None;
        leaf.current_token = None;
        leaf.expected = None;
        leaf.reset_continuation();
        true
    }

    /// The narrow crate-visible entry to the EXISTING terminal latch,
    /// with unchanged semantics: every handle dead, all later work
    /// refused, occupancy retained until the actual guards drop. For
    /// the owner/quit terminal producers only — never the ordinary
    /// watcher/host/background loss, which must keep the core open via
    /// [`CloseCore::invalidate_external`].
    pub(crate) fn invalidate_terminal_entry(&self) {
        self.invalidate_terminal()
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

    /// Test-only exact-stamp release hook for the stale/duplicate
    /// release fixtures; production release happens only in the owning
    /// guards' Drop.
    pub(crate) fn test_release_stamp(&self, kind: SlotKind, stamp: u64) -> bool {
        self.release_slot(kind, stamp)
    }

    /// Test-only readback of the named slot's actual owner stamp.
    pub(crate) fn test_slot_stamp(&self, kind: SlotKind) -> Option<u64> {
        self.lock().slot(kind)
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

/// The same-leaf close policy state and quit admission (WI-943, R3):
/// the ordinary child keeping the stage/write-mark/quit data, its
/// grant/reset helpers and the crate entry points beside this leaf.
#[path = "close_policy.rs"]
pub(crate) mod policy;

#[cfg(test)]
#[path = "close_core_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "close_reservation_tests.rs"]
mod reservation_tests;

#[cfg(test)]
#[path = "close_leaf_tests.rs"]
mod leaf_tests;

#[cfg(test)]
#[path = "close_leaf_reservation_tests.rs"]
mod leaf_reservation_tests;

#[cfg(test)]
#[path = "close_external_tests.rs"]
mod external_tests;
