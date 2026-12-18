// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's reach hysteresis (WI-717, two of WI-710's three
//! reach kinds): one caller-owned [`ReachTracker`] per store and target
//! observes [`Reading`]s and emits only the two confirmed facts —
//! [`InboxKind::Offline`] after TWO distinct bad observations
//! ([`ReachKind::Unreachable`] or [`ReachKind::Unauthorized`], mixed
//! subtypes both counting bad), and [`InboxKind::BackOnline`] on a
//! [`ReachKind::Reached`] reading, but only when an offline fact was
//! actually emitted before. The other five classes —
//! [`ReachKind::NoCluster`], [`ReachKind::StoreRefused`],
//! [`ReachKind::ToolMissing`], [`ReachKind::NotBootstrapped`],
//! [`ReachKind::Failed`] — never emit either fact and are never turned into
//! an offline source (a store refusal stays a store refusal); each only
//! interrupts a pending confirmation, while a latched offline state waits
//! for a real reached read to confirm the return.
//!
//! Replay safety (B91 bookkeeping, never event identity): a reading whose
//! exact (`checked_at`, reach kind) pair equals the immediately preceding
//! accepted observation is a private replay — it can neither become the
//! second bad confirmation nor advance the occurrence counter, and it
//! returns the explicit empty batch. The pair is used only for this
//! hysteresis bookkeeping, never as an event identity, a diff age key or a
//! staleness gate (B87): a changed kind at the same stamp is distinct, and
//! a changed stamp is accepted even when the epoch goes backwards, because
//! the sampling clock is opaque. The replay is handled entirely inside this
//! module — no freshness skip, no public DTO and no gap reason (the
//! historical gap is WI-718's).
//!
//! The occurrence counter is a real occurrence mark (B91), not a stamp: it
//! advances by [`u64::checked_add`] exactly when a fact is emitted, and a
//! would-be overflow is a structured [`ReachError::CounterExhausted`] with
//! no event and the entire tracker state — replay record, streak, initial
//! marker, offline latch, counter — exactly as it was, because every
//! change lands in one commit at the end of [`ReachTracker::observe`]. A
//! `cfg(test)` seed constructor reaches the boundary without trillions of
//! real emissions; no runtime flag, environment read, persistence, clock,
//! logging or I/O exists here, and no diagnostic payload, address or word
//! is kept: state is the target, the safe observation pair, the pending
//! streak's initial marker, the offline latch and the counter. The source
//! UI pulse keeps following the core on every read; nothing here overrides
//! it.
//!
//! WI-727 adds one private seam beside this tracker: a checkpoint codec
//! (`reach_checkpoint`) that exports and restores exactly the five state
//! fields as versioned, key-only bytes — the facts and the tracker
//! themselves stay unserializable, and the bytes' file I/O stays with the
//! caller.

use apprafter_desktop_ipc::InboxKind;

use super::inputs::{ReachKind, Reading};

/// WI-727's checkpoint seam: a private child codec beside this tracker that
/// exports and restores exactly the five state fields as versioned, key-only
/// bytes; the public error rides out through [`ReachCheckpointError`].
#[path = "reach_checkpoint.rs"]
mod reach_checkpoint;

pub use reach_checkpoint::ReachCheckpointError;

/// One confirmed offline fact, fully owned: the actual target, the current
/// bad class of the confirming observation (`Unreachable` or `Unauthorized`
/// — never a store refusal), the occurrence counter as of this event, the
/// initial marker (true only when the streak's first bad was this tracker's
/// very first accepted observation), and the caller's exact `found_at`
/// (`0`/`u64::MAX` included) — never the sample stamp, never a guessed
/// failure time. Carries the frozen [`InboxKind::Offline`], not a shadow
/// kind; deliberately not serializable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineFact {
    pub target: String,
    pub source: ReachKind,
    pub occurrences: u64,
    pub initial: bool,
    pub found_at: u64,
    pub kind: InboxKind,
}

/// One confirmed return fact, fully owned: the reached reading that
/// confirmed it, the occurrence counter as of this event, `initial` always
/// false (the tracker had already accepted observations to have gone
/// offline), and the caller's exact `found_at`. Carries the frozen
/// [`InboxKind::BackOnline`], not a shadow kind; deliberately not
/// serializable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackOnlineFact {
    pub target: String,
    pub source: ReachKind,
    pub occurrences: u64,
    pub initial: bool,
    pub found_at: u64,
    pub kind: InboxKind,
}

/// One reading's confirmed reach facts: at most one offline and at most one
/// back-online fact, both empty when the reading confirms nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachBatch {
    pub target: String,
    pub offline: Option<OfflineFact>,
    pub back_online: Option<BackOnlineFact>,
}

/// A refused observation, leaving the tracker state untouched: the reading
/// answered for another target, or an emission would overflow the
/// occurrence counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReachError {
    /// The reading answered for another target; no event accompanies it.
    TargetMismatch { expected: String, actual: String },
    /// The occurrence counter could not advance: no fact emitted and no
    /// state change committed.
    CounterExhausted,
}

/// The caller-owned reach hysteresis for one store and target: build one
/// instance per pair and hand it every latest enabled-target reading; two
/// trackers share nothing.
#[derive(Debug, Clone)]
pub struct ReachTracker {
    /// This tracker's one target, exactly as the caller stated it.
    target: String,
    /// The last accepted observation's (`checked_at`, reach kind) pair:
    /// replay bookkeeping only, never an event identity or an age key.
    last_observation: Option<(u64, ReachKind)>,
    /// The pending first bad of a candidate streak, with its initial marker:
    /// whether that first bad was the tracker's very first accepted
    /// observation, preserved until the second confirmation.
    pending_initial: Option<bool>,
    /// Whether an offline fact was emitted and not yet confirmed back.
    offline_emitted: bool,
    /// Confirmed occurrence count across both facts (B91).
    occurrences: u64,
}

impl ReachTracker {
    /// A tracker for exactly this target; no inferred active target and no
    /// default store exist.
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_string(),
            last_observation: None,
            pending_initial: None,
            offline_emitted: false,
            occurrences: 0,
        }
    }

    /// Test-only seed that hands the occurrence counter a starting value so
    /// the overflow boundary is reachable without trillions of real
    /// emissions. It seeds only the counter on a fresh tracker — it is not
    /// a full state restore, and no runtime flag, environment read or
    /// persistence exists for it.
    #[cfg(test)]
    pub fn seed_occurrences(target: &str, occurrences: u64) -> Self {
        let mut tracker = Self::new(target);
        tracker.occurrences = occurrences;
        tracker
    }

    /// The one hysteresis step: verify the reading answers for this target,
    /// treat a replayed identity pair as the explicit no-op it is, then
    /// classify the fresh observation against the pending streak and the
    /// offline latch. Every change lands in one commit at the end, so a
    /// mismatch or a counter overflow leaves nothing half-done.
    pub fn observe(
        &mut self,
        reading: &Reading<'_>,
        found_at: u64,
    ) -> Result<ReachBatch, ReachError> {
        if reading.target != self.target {
            return Err(ReachError::TargetMismatch {
                expected: self.target.clone(),
                actual: reading.target.to_string(),
            });
        }
        let observation = (reading.checked_at, reading.reach);
        if self.last_observation == Some(observation) {
            // The exact same sample again: a private replay that can neither
            // become the second confirmation nor advance the counter. It is
            // handled here and stays here — no freshness skip, no public
            // flag, no gap reason.
            return Ok(self.batch(None, None));
        }
        let mut next = self.clone();
        let mut offline = None;
        let mut back_online = None;
        match reading.reach {
            ReachKind::Unreachable | ReachKind::Unauthorized => {
                if let Some(initial) = next.pending_initial.take() {
                    // The second distinct bad confirmation; mixed subtypes
                    // both count, and the fact names the current bad class.
                    if !next.offline_emitted {
                        let Some(occurrences) = next.occurrences.checked_add(1) else {
                            return Err(ReachError::CounterExhausted);
                        };
                        next.occurrences = occurrences;
                        next.offline_emitted = true;
                        offline = Some(OfflineFact {
                            target: self.target.clone(),
                            source: reading.reach,
                            occurrences,
                            initial,
                            found_at,
                            kind: InboxKind::Offline,
                        });
                    }
                } else {
                    next.pending_initial = Some(self.last_observation.is_none());
                }
            }
            ReachKind::Reached => {
                next.pending_initial = None;
                if next.offline_emitted {
                    let Some(occurrences) = next.occurrences.checked_add(1) else {
                        return Err(ReachError::CounterExhausted);
                    };
                    next.occurrences = occurrences;
                    next.offline_emitted = false;
                    back_online = Some(BackOnlineFact {
                        target: self.target.clone(),
                        source: ReachKind::Reached,
                        occurrences,
                        initial: false,
                        found_at,
                        kind: InboxKind::BackOnline,
                    });
                }
            }
            // The five classes that never confirm anything: they only
            // interrupt a pending confirmation and leave a latched offline
            // state for a later reached read to confirm.
            ReachKind::NoCluster { .. }
            | ReachKind::StoreRefused
            | ReachKind::ToolMissing
            | ReachKind::NotBootstrapped
            | ReachKind::Failed => {
                next.pending_initial = None;
            }
        }
        next.last_observation = Some(observation);
        *self = next;
        Ok(self.batch(offline, back_online))
    }

    /// The batch this tracker answers with, naming only its own target.
    fn batch(
        &self,
        offline: Option<OfflineFact>,
        back_online: Option<BackOnlineFact>,
    ) -> ReachBatch {
        ReachBatch {
            target: self.target.clone(),
            offline,
            back_online,
        }
    }
}
