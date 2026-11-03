// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's historical check-gap closer (WI-724, WI-718's gap
//! facts): one pure stateless [`close_gap`] call turns the caller's own
//! persisted bookkeeping — the previous persisted `checked_at`, the current
//! one, the target's current effective own cadence (backoff included, the
//! caller's number, never recomputed here) and an optionally captured cause —
//! into at most one owned [`GapFact`] carrying the frozen [`InboxKind::Gap`],
//! the frozen [`CheckGap`] and a frozen [`GapReason`].
//!
//! A gap is a span without a check strictly longer than three times that
//! effective cadence (§4.6, B92), measured between actual check boundaries:
//! no lock time, no wall clock and no epoch-zero invention ever become a
//! bound. A missing previous check is an initial unobserved baseline, not a
//! gap; a clock that went backwards is a structured error; a span at or below
//! the strict threshold is no gap whatever the cause; a mathematically
//! qualified span without a captured cause is a structured
//! [`GapError::UnclassifiedGap`] — never a guessed [`GapReason::Locked`] or
//! [`GapReason::NotRunning`]. The threshold's 3× product is evaluated in
//! `u128`, so a `u64` overflow only proves the threshold mathematically too
//! big: no gap, no saturating and no wrap.
//!
//! The cause is an opaque [`CapturedCause`] token minted by explicit capture
//! constructors from caller-supplied history. This pure API trusts that input;
//! it cannot verify when a capture occurred or that a real hook ran.
//! [`CapturedCause::capture_lock_pause`] mints the [`GapReason::Locked`]
//! token only for a protected store actually paused at that moment
//! (`Some(true)`); a files app-lock is not a notifier pause, so `Some(false)`
//! and an unknown `None` mint nothing — an unknown never guesses and never
//! defaults. A historical fact always keeps the cause captured when the span
//! happened: nothing here re-reads a current store mode, an app-lock state or
//! any other present-day input to reinterpret an old span, and
//! [`close_gap`]'s signature takes no such parameter at all.
//!
//! The helper owns no state: it keeps no counter, dedupe record, last clock
//! or per-target memory, so repeated identical inputs reproduce an identical
//! fact and dedupe over (span, target, reason) is the coordinator's own job
//! (WI-711 with WI-699). Errors change nothing and carry no diagnostic words;
//! [`GapFact`] is owned, never serializable, never an inbox item and always
//! `read` (B39 — a gap row is never unread). No cadence calculation, enabled
//! check, persistence, clock, callback, thread, native hook, OS send, store,
//! credential, filesystem or network access exists here; the full capture
//! hook is WI-534's.
//!
//! WI-730 adds the caller-owned per-target cursor as a private child module:
//! [`GapCursor`] remembers the last actually recorded check stamp, the
//! current effective own cadence and the first immutably captured cause
//! between real checks, and feeds exactly those to [`close_gap`] — see
//! [`gap_cursor`]'s own documentation.

use apprafter_desktop_ipc::{CheckGap, GapReason, InboxKind};

#[path = "gap_cursor.rs"]
mod gap_cursor;

pub use gap_cursor::{GapCursor, GapCursorError};

/// WI-732's checkpoint error, forwarded from the cursor's own child codec.
pub use gap_cursor::GapCheckpointError;

/// Why a historical span had no check, captured when it was real: an opaque,
/// immutable token around the frozen [`GapReason`], deliberately holding no
/// timestamp, no store answer and no words. The field is private and there is
/// deliberately no public conversion from a bare [`GapReason`]: a
/// [`GapReason::Locked`] token can only come from
/// [`CapturedCause::capture_lock_pause`] answering `Some(true)` for a
/// protected store. This enforces the supplied predicate, not its provenance:
/// the caller must supply the historical pause state rather than today's mode.
#[derive(Debug, Clone, Copy)]
pub struct CapturedCause {
    reason: GapReason,
}

impl CapturedCause {
    /// Captures that the app was not running while this span lay open.
    pub fn capture_not_running() -> Self {
        Self {
            reason: GapReason::NotRunning,
        }
    }

    /// Captures that the target's store refused use while this span lay open.
    pub fn capture_store_refused() -> Self {
        Self {
            reason: GapReason::StoreRefused,
        }
    }

    /// Captures that notifications were off for the target while this span
    /// lay open.
    pub fn capture_target_off() -> Self {
        Self {
            reason: GapReason::TargetOff,
        }
    }

    /// Captures a protected-store pause — the only path to the
    /// [`GapReason::Locked`] token: `Some(true)` mints it, while `Some(false)`
    /// (the files app locked, but the notifier was not paused against a
    /// protected store) and `None` (unknown) mint nothing. The input is the
    /// already-known pause state of that moment, not a fresh store query, and
    /// an unknown never guesses.
    pub fn capture_lock_pause(protected_at_pause: Option<bool>) -> Option<Self> {
        match protected_at_pause {
            Some(true) => Some(Self {
                reason: GapReason::Locked,
            }),
            Some(false) | None => None,
        }
    }
}

/// One closed historical gap fact, fully owned: the actual target, the frozen
/// [`InboxKind::Gap`], the frozen [`CheckGap`] whose bounds are the exact
/// persisted check values and whose reason is the captured one verbatim, the
/// caller's exact `found_at` (`0`/`u64::MAX` included — never a bound of the
/// span), and `read` fixed `true`: a gap row is never created unread (B39).
/// No title, body, words, OS detail, data error or address rides on it, and
/// it is deliberately not serializable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapFact {
    target: String,
    kind: InboxKind,
    gap: CheckGap,
    found_at: u64,
    read: bool,
}

impl GapFact {
    /// The only constructor: the kind is the frozen [`InboxKind::Gap`] and
    /// `read` is fixed `true` — there is no way to build an unread fact.
    pub(crate) fn new(target: &str, gap: CheckGap, found_at: u64) -> Self {
        Self {
            target: target.to_string(),
            kind: InboxKind::Gap,
            gap,
            found_at,
            read: true,
        }
    }

    /// The target the fact is about, exactly as the caller named it.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The frozen kind: always [`InboxKind::Gap`].
    pub fn kind(&self) -> InboxKind {
        self.kind
    }

    /// The frozen span with its exact bounds and captured reason.
    pub fn gap(&self) -> &CheckGap {
        &self.gap
    }

    /// The caller's exact `found_at`, independent of the span's bounds.
    pub fn found_at(&self) -> u64 {
        self.found_at
    }

    /// Always `true`: a gap row is never unread (B39).
    pub fn read(&self) -> bool {
        self.read
    }
}

/// Why no gap fact could be produced, structured and honest; deliberately
/// uncomparable and not a wire enum — callers match on the variant, nothing
/// serializes it, and no diagnostic word is carried.
#[derive(Debug, Clone)]
pub enum GapError {
    /// The effective cadence was zero: no threshold exists and no span is
    /// judged against it.
    InvalidCadence { cadence_ms: u64 },
    /// The current check stamp is earlier than the previous persisted one: no
    /// span is fabricated across a clock that went back.
    ClockWentBack {
        previous_checked_at: u64,
        checked_at: u64,
    },
    /// A mathematically qualified long span arrived with no captured cause:
    /// the gap stays unclassified rather than guessing a reason.
    UnclassifiedGap { from: u64, to: u64 },
}

/// Closes at most one historical gap for one target from the caller's own
/// persisted bookkeeping: `previous_checked_at` is the last actually persisted
/// check stamp (`None` = never observed), `checked_at` the current check's
/// stamp, `cadence_ms` the target's current effective own cadence (backoff
/// included, exactly as the caller passes it — nothing is computed here and no
/// target is checked for enabledness), `cause` the token captured when the
/// span lay open, and `found_at` when the closing check was noticed. The span
/// is judged strictly between those two actual check boundaries; the answer is
/// at most one owned [`GapFact`], an honest no gap, or a structured
/// [`GapError`] — the helper owns no state, so a retry with the same inputs
/// answers identically and an error changes nothing.
pub fn close_gap(
    target: &str,
    previous_checked_at: Option<u64>,
    checked_at: u64,
    cadence_ms: u64,
    cause: Option<CapturedCause>,
    found_at: u64,
) -> Result<Option<GapFact>, GapError> {
    if cadence_ms == 0 {
        return Err(GapError::InvalidCadence { cadence_ms });
    }
    let Some(previous) = previous_checked_at else {
        // A first ever check: an initial unobserved baseline, never a gap
        // from epoch zero, whatever stamp or cause arrives with it.
        return Ok(None);
    };
    if checked_at < previous {
        return Err(GapError::ClockWentBack {
            previous_checked_at: previous,
            checked_at,
        });
    }
    let elapsed = checked_at - previous;
    // Strictly more than three effective cadences without a check (B92). The
    // product is exact in `u128`, so a `u64` overflow of `3 * cadence` only
    // proves the threshold mathematically too big to cross: no gap, and no
    // saturating or wrapping fake one.
    if u128::from(elapsed) <= 3 * u128::from(cadence_ms) {
        // At or below the threshold — including the exact boundary and the
        // same clock — this is no gap, whatever the captured cause says.
        return Ok(None);
    }
    let Some(cause) = cause else {
        // Only a qualified long span needs a cause; an unclassified one stays
        // unclassified rather than guessing a reason.
        return Err(GapError::UnclassifiedGap {
            from: previous,
            to: checked_at,
        });
    };
    Ok(Some(GapFact::new(
        target,
        CheckGap {
            from: previous,
            to: checked_at,
            reason: cause.reason,
        },
        found_at,
    )))
}
