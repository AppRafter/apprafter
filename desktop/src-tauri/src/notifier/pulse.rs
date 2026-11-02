// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's frozen wire pulse from one actual sample (WI-706): a pure
//! constructor over the sampling seam's [`SampledReport`] plus the engine's own
//! explicit runtime facts, mapping every one of [`TargetPulse`]'s ten frozen
//! fields directly.
//!
//! Nothing is decided here: no health recomputed, no counting, no freshness and
//! no scheduling, no [`UiError`][apprafter_core::UiError] rebuilt from a reach
//! kind, no reason worded — the reach that the core classified rides whole, and
//! the four engine fields are exactly what the caller supplied. The constructor
//! maps one successful sample: a pulse before the first sample is not this
//! function's answer, and this type serializes, wires or persists nothing
//! itself.

use apprafter_core::status::StatusReport;
use apprafter_desktop_ipc::TargetPulse;

use super::reader::SampledReport;

/// The engine's runtime facts about one target, supplied whole: exactly the four
/// fields the frozen [`TargetPulse`] carries beside Core's report-derived answers.
/// No [`Default`] implementation exists — no fact is invented here; the
/// engine states each one, every time.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineFacts {
    /// Why the approval count is unknown, as the engine words it from the read's
    /// own diagnostics; `None` means the engine offers no reason.
    pub approvals_unknown_reason: Option<String>,
    /// When the target was last heard from, epoch milliseconds; `None` is never
    /// silently a zero.
    pub last_contact: Option<u64>,
    /// When the notifier plans to read again, epoch milliseconds.
    pub next_check: Option<u64>,
    /// Whether the notifier checks this target at all.
    pub enabled: bool,
}

/// One successful sample and the engine's facts, mapped on the frozen [`TargetPulse`]:
/// all ten fields directly — the report's target, health, approvals and platform
/// version verbatim, the whole classified reach (its original payloads carried
/// intact), the sampled instant as a `Some` (`0` and `u64::MAX` included), and the
/// four engine facts unchanged. The constructor neither mutates its inputs nor
/// checks how consistent the caller's facts are with the sample: that is the
/// actual engine's runtime concern, and this map does not derive, normalize or
/// second-guess them.
pub fn project_pulse(sample: &SampledReport, facts: &EngineFacts) -> TargetPulse {
    let StatusReport {
        target,
        reach,
        summary,
        ..
    } = &sample.report;
    TargetPulse {
        target: target.name.clone(),
        health: summary.health,
        approvals: summary.approvals,
        approvals_unknown_reason: facts.approvals_unknown_reason.clone(),
        reach: Some(reach.clone()),
        platform_version: summary.platform_version.clone(),
        checked_at: Some(sample.checked_at),
        last_contact: facts.last_contact,
        next_check: facts.next_check,
        enabled: facts.enabled,
    }
}
