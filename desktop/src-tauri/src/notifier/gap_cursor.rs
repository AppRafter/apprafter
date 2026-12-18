// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's per-target gap cursor (WI-730): a pure, private
//! owner of one target's actual-check bookkeeping. It remembers the last
//! actually recorded check stamp, the target's current effective own cadence
//! (the caller's number, backoff included, never recomputed) and at most one
//! immutably captured [`CapturedCause`], and hands check data to the frozen
//! [`close_gap`]. Gap classification and threshold math stay in that helper;
//! the cursor adds target and transactional-bookkeeping guards.
//!
//! The first cause captured wins: it fills an empty slot only, any further
//! capture attempt is an exact no-op, and only an actual successful check —
//! a gap or an honest no gap — consumes it. No present-day store mode, file
//! lock or new capture can rewrite that historical cause. A recorded check
//! advances the last stamp, stores the incoming effective cadence and clears
//! the cause; a structured error leaves all four fields untouched.
//!
//! The cursor keeps no clock, counter, file, wire type or diagnostic word:
//! persistence, the restart proof (WI-731, WI-725) and the full capture hook
//! (WI-534) live elsewhere.
//!
//! WI-732 adds one private seam beside this cursor: a checkpoint codec
//! (`gap_cursor_checkpoint`) that exports and restores exactly the four
//! state fields as versioned, key-only bytes — the cursor itself stays
//! unserializable, and the bytes' file I/O stays with the caller.

/// WI-732's checkpoint seam: a private child codec beside this cursor that
/// exports and restores exactly the four state fields as versioned, key-only
/// bytes; the public error rides out through [`GapCheckpointError`].
#[path = "gap_cursor_checkpoint.rs"]
mod gap_cursor_checkpoint;

pub use gap_cursor_checkpoint::GapCheckpointError;

use super::{close_gap, CapturedCause, GapError, GapFact};

/// Why a cursor call failed: the exact target was not served, or the frozen
/// helper rejected the check. Deliberately uncomparable and never serialized;
/// callers match on the variant, nothing carries diagnostic words.
#[derive(Debug, Clone)]
pub enum GapCursorError {
    /// The call named a different target than the cursor owns: nothing was
    /// judged and nothing changed. The guard precedes every other error.
    TargetMismatch,
    /// The frozen helper's own structured error, wrapped verbatim.
    Gap(GapError),
}

/// One target's pure gap cursor: the caller-owned in-memory bookkeeping
/// between actual checks. Fields are private, but supplied cadences, check
/// stamps and capture history are trusted, not verified physical evidence.
/// Last stamps come from accepted calls and causes from explicit
/// [`CapturedCause`] tokens. Debug and Clone only: never serialized itself;
/// its private checkpoint sidecar handles key bytes, not a public wire shape.
#[derive(Debug, Clone)]
pub struct GapCursor {
    target: String,
    last_checked_at: Option<u64>,
    effective_cadence_ms: u64,
    cause: Option<CapturedCause>,
}

impl GapCursor {
    /// Opens a cursor for `target` at `effective_cadence_ms`: no last check
    /// has ever been observed (`None`, never an invented epoch-zero stamp)
    /// and no cause is captured. A zero cadence is rejected with the frozen
    /// helper's own structured [`GapError::InvalidCadence`], wrapped — there
    /// is no cursor without a threshold to judge against. The target is the
    /// caller's exact name; no naming policy is imposed here.
    pub fn new(target: &str, effective_cadence_ms: u64) -> Result<Self, GapCursorError> {
        if effective_cadence_ms == 0 {
            return Err(GapCursorError::Gap(GapError::InvalidCadence {
                cadence_ms: effective_cadence_ms,
            }));
        }
        Ok(Self {
            target: target.to_string(),
            last_checked_at: None,
            effective_cadence_ms,
            cause: None,
        })
    }

    /// The target this cursor serves, exactly as the caller named it.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The last actually recorded check stamp, or `None` while no check has
    /// ever been recorded for this cursor.
    pub fn last_checked_at(&self) -> Option<u64> {
        self.last_checked_at
    }

    /// The stored effective own cadence: the latest incoming value from a
    /// real check, or the constructor's while none was recorded.
    pub fn effective_cadence_ms(&self) -> u64 {
        self.effective_cadence_ms
    }

    /// Captures a historical cause into the empty slot, first cause wins:
    /// returns `true` only when a `Some` cause fills an empty slot. A `None`
    /// capture and any attempt while a cause is held are exact no-ops that
    /// return `false` — the held historical cause is never overwritten, not
    /// even by a new different cause, until an actual successful check
    /// consumes it. This trusts the supplied history; no present-day mode is
    /// queried and none could rewrite the token.
    pub fn capture_cause(&mut self, cause: Option<CapturedCause>) -> bool {
        if self.cause.is_some() {
            return false;
        }
        match cause {
            Some(cause) => {
                self.cause = Some(cause);
                true
            }
            None => false,
        }
    }

    /// Records the completion of one actual check of this cursor's target:
    /// `checked_at` is that check's stamp, `effective_cadence_ms` the
    /// target's current effective own cadence at this very check (judged and
    /// stored, never the previously stored one) and `found_at` the exact
    /// moment the closing check was noticed. The call is the caller's
    /// contract that this check really happened; the cursor verifies no
    /// physical read and claims no hook — a cached view or a UI read is not
    /// an actual check and must never be passed here.
    ///
    /// The exact target guard runs before anything else is judged: a
    /// mismatched call answers [`GapCursorError::TargetMismatch`] and changes
    /// nothing, whatever else is wrong with the inputs. Otherwise the frozen
    /// [`close_gap`] judges the span from the stored last check, with the
    /// incoming cadence and the captured cause: its error is wrapped
    /// verbatim and all four fields stay untouched, while a successful check
    /// — a gap fact or an honest no gap — advances the last stamp to
    /// `checked_at`, stores the incoming cadence and clears the cause, so
    /// the same actual check handed again answers no gap and no stale cause
    /// can classify a later span.
    pub fn record_check(
        &mut self,
        target: &str,
        checked_at: u64,
        effective_cadence_ms: u64,
        found_at: u64,
    ) -> Result<Option<GapFact>, GapCursorError> {
        if target != self.target {
            return Err(GapCursorError::TargetMismatch);
        }
        let outcome = close_gap(
            &self.target,
            self.last_checked_at,
            checked_at,
            effective_cadence_ms,
            self.cause,
            found_at,
        );
        match outcome {
            Err(error) => Err(GapCursorError::Gap(error)),
            Ok(fact) => {
                self.last_checked_at = Some(checked_at);
                self.effective_cadence_ms = effective_cadence_ms;
                self.cause = None;
                Ok(fact)
            }
        }
    }
}
