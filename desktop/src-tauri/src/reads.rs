// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native live-read dispatch adapter (WI-796): which Core read a consumer asked
//! for, the frozen typed answer it gets back, and the one real adapter over this
//! process's own [`Context`].
//!
//! No domain logic lives here: every kind dispatches to Core's own read API
//! (`status::read_with_opener`, `top::read_with`, `platform::read_with` over the
//! shared access), whose report moves back whole —
//! the same frozen report types the IPC layer's `LiveRead` constructors project
//! (D.5-g). The target is always resolved with [`TargetRef::named`] against the store
//! as it is now, never the CLI's active pointer (ADR 0067 §2). Tests inject their own
//! [`Dispatcher`] (a scripted fixture reader); nothing here calls a live cluster in a
//! test.
//!
//! B83 (WI-801): the read kinds share ONE
//! [`ClusterAccess`](apprafter_core::cluster::ClusterAccess) per target and store
//! generation, borrowed from the [`AccessPool`] this adapter holds. Core's own
//! order is untouched — `status` runs
//! [`status::read_with_opener`](apprafter_core::status::read_with_opener), whose
//! opener slot is where the pool's borrow happens (header, a cancel check, the
//! open, a cancel check, the report), and the lease rides through `read_with` as
//! `A`, so the cleartext copy lives exactly while the read is the active one;
//! `top` and `platform` run their own `read_with` over the borrowed access's
//! `kube`. No private kubeconfig copy, no domain/report/health reconstruction:
//! every report still moves back from Core whole. The pool's generations retire
//! through the registry's lock seam ([`Dispatcher::invalidate`], outside every
//! guard); status sampling stays once per read, and the sample itself — the
//! actual instant — rides on the answer, so every coalesced consumer reports
//! the same report and instant (WI-807).

use std::sync::Arc;

use chrono::DateTime;

use apprafter_core::apps::{AppListRow, NamedRegistration};
use apprafter_core::cancel::CancellationToken;
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::target_ref::TargetRef;
use apprafter_core::top::TopRead;

use crate::access_cell::BorrowError;
use crate::access_pool::{AccessLease, AccessPool};

/// Which native read a consumer asked for. The coalescing key's kind half: two
/// consumers of the same target and kind share one read; different kinds of one
/// target are different reads. A kind that carries callers' selectors
/// ([`ReadKind::AppStatus`]) makes those selectors part of this half — two
/// consumers share a run only when they asked for the same thing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadKind {
    /// Core's `status` report for the target.
    Status,
    /// Core's `top` read for the target.
    Top,
    /// Core's `platform status` report for the target.
    Platform,
    /// Core's `app list` registration rows for the target (D.6, WI-1053), under
    /// the ONE fixed query of [`APPS_PROJECT`]: the CLI's default `apps`
    /// AppProject, managed registrations only. Never a caller-selectable filter —
    /// the registry coalesces target×kind, so an option would coalesce
    /// incompatible queries unless it joined the read identity first (WI-1053).
    Apps,
    /// Core's status read of ONE exact named registration (D.6, WI-1057): the
    /// selected list row's `/metadata/name` and the optional workload pick, carried
    /// in the kind itself as the structured data the dispatcher runs with — the
    /// identity is the payload, never a mutable last-selected name and never a
    /// lossy joined string. Different registrations (and different workload picks)
    /// are different reads; only identical selectors coalesce.
    AppStatus {
        /// The exact registration name, addressed as the list row carried it.
        registration: String,
        /// The optional workload drill-in pick.
        workload: Option<String>,
    },
}

/// The one `app list` query this desktop reads (D.6, WI-1053): the CLI's own
/// default (`apprafter app list` — project `apps`, managed registrations, no
/// `--all-projects`), fixed at the kind so the coalescing key stays unambiguous.
const APPS_PROJECT: &str = "apps";

/// One read's typed answer: Core's own report, carried whole — the types the frozen
/// IPC contracts project, never a desktop-side rebuild of them. The two large reports
/// are boxed (clippy's `large_enum_variant`): the answer moves, it never sits in a
/// match arm's stack.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadAnswer {
    /// A `status` read's report, with the actual epoch-milliseconds instant its
    /// one sample was taken at (WI-807): the same sample the adapter handed to
    /// Core for the read, carried whole to every coalesced consumer — never
    /// stamped at receipt, never resampled for a late joiner.
    Status {
        /// Core's own report, moved whole (boxed: the answer moves, it never sits
        /// in a match arm's stack).
        report: Box<StatusReport>,
        /// The very instant (epoch ms) this read was sampled at.
        checked_at: u64,
    },
    /// A `top` read's honest outcome (`Report`, `NoNodeList` or `NoNodes`).
    Top(TopRead),
    /// A `platform status` read's report (`stack` honestly `None` before bootstrap).
    Platform(Box<PlatformReport>),
    /// An `app list` read's registration rows, in the order the cluster listed
    /// them — an empty list included, never a null standing in for it (WI-1053).
    Apps(Vec<AppListRow>),
    /// An `app status` read's whole typed answer (WI-1057): Core's own
    /// [`NamedRegistration`] — `Missing` is a reached answer (the exact get
    /// answered, nothing there), never a transport failure and never a fabricated
    /// empty status.
    AppStatus(NamedRegistration),
}

/// The dispatch seam the read registry runs reads through: one target's read of one
/// kind, against a cancellation token the registry owns for the run (B79). The
/// error is the dispatcher's own, already shared (`Arc<CoreError>`) — WI-801's
/// coalesced open fails once for all its borrowers, and the identity moves whole.
/// Production wires [`CoreReads`]; a test wires its own fixture reader.
pub trait Dispatcher: Send + Sync + 'static {
    /// The read's answer, or the read's own error — a cancellation included.
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>>;

    /// Retire the dispatcher's shared-access generations gone by (a lock or a quit
    /// closed this one): called by the registry outside every guard. The default is
    /// nothing — a dispatcher without a pool retires nothing.
    fn invalidate(&self) {}
}

/// The real dispatch: Core's own read APIs over the shell's own context — its target
/// store, its runtime dir, its `VaultAccess` (so a locked store answers the way the
/// store answers, never a desktop-side guess).
pub struct CoreReads {
    ctx: Context,
    /// The instant a status read reports, sampled once per read, before it (the
    /// sampler's single-sample rule): the shell hands its own clock's epoch
    /// milliseconds — this adapter reads no clock of its own. The exact `u64`
    /// rides on the answer; the WI-712 `DateTime` bridge runs here, in the one
    /// place Core's `read_with_opener` needs the typed instant (WI-807).
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// B83's shared-access pool: one Core `ClusterAccess` per target and generation
    /// for the overlapping reads, opened through Core's own opener on the slot's own
    /// worker, gone with the last active read.
    pool: AccessPool,
}

impl CoreReads {
    /// The adapter over `ctx`, with `now` the epoch-milliseconds instant source
    /// for status reads.
    pub fn new(ctx: Context, now: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        CoreReads {
            pool: AccessPool::new(ctx.clone()),
            ctx,
            now,
        }
    }

    /// The target's shared access for this read: one coalesced open, this caller's
    /// own cancellation honored. Success and failure coalesce alike — what this
    /// caller drove nothing of, it answers with the shared error whole
    /// (`Arc<CoreError>`, never cloned or rebuilt); a lost worker is the read
    /// failing to run, and says so; a closed generation answers its own
    /// cancellation (the lock seam has already closed the world the read would
    /// answer in).
    pub(crate) fn shared_access(&self, target: &str, cancel: &CancellationToken) -> SharedAccess {
        match self.pool.access(target, cancel) {
            Ok(lease) => Ok(lease),
            Err(BorrowError::Failed(shared)) => Err(shared),
            Err(BorrowError::Lost) => {
                // Not a cluster answer and not a cancellation: the read failed to
                // run. Re-raising here routes it through the run's own
                // catch-unwind into `Outcome::Failed`, the one channel that never
                // shows a fabricated report.
                panic!("the shared open's worker was lost — the read failed to run");
            }
            Err(BorrowError::Cancelled) => Err(Arc::new(CoreError::Cancelled)),
        }
    }
}

/// The shared borrow or the shared error, as the caller holds it.
type SharedAccess = Result<AccessLease, Arc<CoreError>>;

impl Dispatcher for CoreReads {
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        // The named-target guard, for every kind, before anything else runs: the
        // target must exist in the store now, and a vanished one is Core's own
        // `TargetNotFound` naming what is available. The pool never opens for a
        // target the store does not contain.
        let target = TargetRef::named(&self.ctx, target).map_err(Arc::new)?;
        match kind {
            ReadKind::Status => {
                // One sample before the read (the sampler's single-sample rule).
                // The exact instant rides on the answer; Core receives the WI-712
                // bridge's `DateTime` of that same sample — the shell's clock, no
                // second sample, no truncation of the carried `u64`.
                let checked_at = (self.now)();
                let now = DateTime::from_timestamp_millis(i64::try_from(checked_at).unwrap_or(0))
                    .unwrap_or_default();
                // Core's own order (B83/WI-799): header, a cancel check, the open —
                // here the pool's shared borrow, inside the opener slot — a cancel
                // check, the report. The lease rides in `A` through `read_with`, so
                // the copy lives exactly while this read is the active one; a
                // failed coalesced open degrades through `Borrow<CoreError>` whole.
                apprafter_core::status::read_with_opener(
                    &self.ctx,
                    &target,
                    now,
                    cancel,
                    |_, target: &TargetRef, cancel| self.shared_access(target.name(), cancel),
                )
                .map(|report| ReadAnswer::Status {
                    report: Box::new(report),
                    checked_at,
                })
                .map_err(Arc::new)
            }
            ReadKind::Top => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::top::read_with(lease.kube(), cancel)
                    .map(ReadAnswer::Top)
                    .map_err(Arc::new)
            }
            ReadKind::Platform => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::platform::read_with(lease.kube(), cancel)
                    .map(|report| ReadAnswer::Platform(Box::new(report)))
                    .map_err(Arc::new)
            }
            ReadKind::Apps => {
                let lease = self.shared_access(target.name(), cancel)?;
                // The fixed D.6 query (WI-1053): [`APPS_PROJECT`]'s managed
                // registrations over this read's shared access — the same
                // borrowed-kube order as `top` and `platform`, no second read,
                // nothing but this list.
                apprafter_core::apps::read_with(lease.kube(), APPS_PROJECT, false, false, cancel)
                    .map(ReadAnswer::Apps)
                    .map_err(Arc::new)
            }
            ReadKind::AppStatus {
                registration,
                workload,
            } => {
                // The selectors rode in the kind (WI-1057): this run's identity is
                // exactly them, so Core is asked for the registration the
                // coalesced consumers agreed on — the same borrowed-kube order,
                // the whole typed answer (`Missing` included).
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::apps::registration_status_with(
                    lease.kube(),
                    &registration,
                    workload.as_deref(),
                    APPS_PROJECT,
                    false,
                    cancel,
                )
                .map(ReadAnswer::AppStatus)
                .map_err(Arc::new)
            }
        }
    }

    fn invalidate(&self) {
        self.pool.invalidate();
    }
}
