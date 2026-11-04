// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native live-read dispatch adapter (WI-796): which Core read a consumer asked
//! for, the frozen typed answer it gets back, and the one real adapter over this
//! process's own [`Context`].
//!
//! No domain logic lives here: every kind dispatches to Core's own read API
//! (`status::read`, `top::read`, `platform::read`), whose report moves back whole —
//! the same frozen report types the IPC layer's `LiveRead` constructors project
//! (D.5-g). The target is always resolved with [`TargetRef::named`] against the store
//! as it is now, never the CLI's active pointer (ADR 0067 §2). Tests inject their own
//! [`Dispatcher`] (a scripted fixture reader); nothing here calls a live cluster in a
//! test.
//!
//! B83 note: each dispatched read opens its own [`ClusterAccess`] inside Core's read
//! API, whose materialized kubeconfig copy is owner-only, shared by the read's own
//! clones and removed when the read drops it. Sharing ONE copy across overlapping
//! reads of different kinds of the same target (B83's cross-kind rule) would need a
//! Core entry that reads `status` over an already-open access — its degraded-open
//! composition is not public — so that prerequisite is reported, not worked around:
//! no private or unsafe copy is invented here.

use std::sync::Arc;

use chrono::{DateTime, Utc};

use apprafter_core::cancel::CancellationToken;
use apprafter_core::context::Context;
use apprafter_core::error::CoreResult;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::target_ref::TargetRef;
use apprafter_core::top::TopRead;

/// Which native read a consumer asked for. The coalescing key's kind half: two
/// consumers of the same target and kind share one read; different kinds of one
/// target are different reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadKind {
    /// Core's `status` report for the target.
    Status,
    /// Core's `top` read for the target.
    Top,
    /// Core's `platform status` report for the target.
    Platform,
}

/// One read's typed answer: Core's own report, carried whole — the types the frozen
/// IPC contracts project, never a desktop-side rebuild of them. The two large reports
/// are boxed (clippy's `large_enum_variant`): the answer moves, it never sits in a
/// match arm's stack.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadAnswer {
    /// A `status` read's report.
    Status(Box<StatusReport>),
    /// A `top` read's honest outcome (`Report`, `NoNodeList` or `NoNodes`).
    Top(TopRead),
    /// A `platform status` read's report (`stack` honestly `None` before bootstrap).
    Platform(Box<PlatformReport>),
}

/// The dispatch seam the read registry runs reads through: one target's read of one
/// kind, against a cancellation token the registry owns for the run (B79). Production
/// wires [`CoreReads`]; a test wires its own fixture reader.
pub trait Dispatcher: Send + Sync + 'static {
    /// The read's answer, or the read's own error — a cancellation included.
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> CoreResult<ReadAnswer>;
}

/// The real dispatch: Core's own read APIs over the shell's own context — its target
/// store, its runtime dir, its `VaultAccess` (so a locked store answers the way the
/// store answers, never a desktop-side guess).
pub struct CoreReads {
    ctx: Context,
    /// The instant a status read reports, sampled once per read, before it (the
    /// sampler's single-sample rule): the shell hands its own clock's answer, already
    /// bridged to Core's type — this adapter reads no clock of its own.
    now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl CoreReads {
    /// The adapter over `ctx`, with `now` the instant source for status reads.
    pub fn new(ctx: Context, now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>) -> Self {
        CoreReads { ctx, now }
    }
}

impl Dispatcher for CoreReads {
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> CoreResult<ReadAnswer> {
        // The named-target guard, for every kind, before anything else runs: the
        // target must exist in the store now, and a vanished one is Core's own
        // `TargetNotFound` naming what is available.
        let target = TargetRef::named(&self.ctx, target)?;
        match kind {
            ReadKind::Status => {
                let now = (self.now)();
                apprafter_core::status::read(&self.ctx, &target, now, cancel)
                    .map(|report| ReadAnswer::Status(Box::new(report)))
            }
            ReadKind::Top => {
                apprafter_core::top::read(&self.ctx, &target, cancel).map(ReadAnswer::Top)
            }
            ReadKind::Platform => apprafter_core::platform::read(&self.ctx, &target, cancel)
                .map(|report| ReadAnswer::Platform(Box::new(report))),
        }
    }
}
