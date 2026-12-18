// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's pure sampling seam (WI-704): one injected clock instant per
//! attempt, one reader call at that instant, and the actual Core [`StatusReport`] moved
//! back whole.
//!
//! [`read_sampled`] is the smallest faithful sampler: it samples the clock exactly once
//! before the reader call, hands that same instant to the reader and to the result, and
//! moves a successful report through unmodified — no recompute, no relabel, no freshness,
//! cadence, retry or backoff decisions. A failed attempt yields nothing: the reader's own
//! error (`E`, the caller's type, opaque and preserved) propagates as [`SampleError::Reader`],
//! and a report that answers for a different target than the one the caller asked for is
//! refused as [`SampleError::TargetMismatch`] with both names side by side — never
//! accepted, never retargeted, never turned into a fabricated [`StatusReport`].
//!
//! The report in a [`SampledReport`] is short-lived input that may carry raw cluster text:
//! it is not serialized, persisted or logged here, and no credential-free guarantee is
//! claimed for it (that guard is WI-698's). [`Clock`] and [`ClusterReader`] are the only
//! abstraction; both are usable behind `&mut dyn …` (`?Sized`), and no production adapter
//! over a real cluster exists in this leaf.

use apprafter_core::status::StatusReport;

/// The sampler's clock: exactly one [`now_millis`] sample per attempt, before the read.
pub trait Clock {
    /// One epoch-milliseconds instant; `0` and `u64::MAX` are legitimate, exact values.
    fn now_millis(&mut self) -> u64;
}

/// The pure cluster reading seam: one target's [`StatusReport`] at one given instant.
///
/// No production adapter exists yet; the first native `ClusterAccess::open`-backed
/// implementation is a separately scoped future leaf. The instant arrives as a parameter,
/// never sampled inside the adapter, so the sampler owns the single clock sample.
pub trait ClusterReader {
    /// The adapter's own failure type, propagated untouched.
    type Error;

    /// The report for this target at this exact instant, or the adapter's own error.
    fn read(&mut self, target: &str, at: u64) -> Result<StatusReport, Self::Error>;
}

/// One successful attempt: the report moved back intact, stamped with the very instant the
/// reader was given.
#[derive(Debug, Clone, PartialEq)]
pub struct SampledReport {
    /// The core's own answer, unmodified from the reader.
    pub report: StatusReport,
    /// The single injected epoch-milliseconds instant of this attempt.
    pub checked_at: u64,
}

/// A rejected attempt — never a fake successful sample.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleError<E> {
    /// The reader's own failure, opaque and unchanged.
    Reader(E),
    /// The report answered for a different target than the caller asked for.
    TargetMismatch {
        /// The target the caller asked for, verbatim.
        expected: String,
        /// The target the report actually carries.
        actual: String,
    },
}

/// One sample: the clock's single instant, the reader's answer at it, nothing else.
///
/// `Reader` and `Clock` may be injected behind `&mut dyn …`: neither trait is object-safe
/// restricted beyond `&mut self`. The requested target string and the report's own header
/// name stay distinct facts until they have been verified equal.
pub fn read_sampled<R, C>(
    reader: &mut R,
    clock: &mut C,
    target: &str,
) -> Result<SampledReport, SampleError<R::Error>>
where
    R: ClusterReader + ?Sized,
    C: Clock + ?Sized,
{
    let checked_at = clock.now_millis();
    let report = reader
        .read(target, checked_at)
        .map_err(SampleError::Reader)?;
    if report.target.name != target {
        return Err(SampleError::TargetMismatch {
            expected: target.to_string(),
            actual: report.target.name.clone(),
        });
    }
    Ok(SampledReport { report, checked_at })
}
