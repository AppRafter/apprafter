// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop's shared [`ClusterAccess`] pool (WI-801, B83): the concrete cell the
//! native reads borrow their one access per target and generation from.
//!
//! [`CoreReads`](crate::reads::CoreReads) holds one pool on the shell's own context;
//! its opener is Core's own [`ClusterAccess::open`] over a [`TargetRef::named`]
//! target, as the store is at open time — no private kubeconfig copy, no desktop-side
//! report logic. The opener may reach the store's secrets (a locked store answers
//! through the shell's vault), so it runs where the cell runs it: on the slot's own
//! dedicated worker, with no pool, registry, run or machine lock held.
//!
//! The pool is shareable by design and stays so. A generation's invalidation (the
//! registry's lock and quit seam calling [`AccessPool::invalidate`] outside every
//! guard) retires this pool's slots only: it is a store-generation boundary, not a
//! foreground cancellation, and it pauses no reader of its own. The notifier's own
//! reading keeps running while the foreground is locked (O-d1); it may share this
//! pool on its own slice's terms later — nothing here bakes in a global notifier
//! pause. A store change with no lock transition is not an invalidation in this
//! slice; the fence/desktop-live-context consumption that will bound it is the next
//! wiring (WI-532's remaining slice), not this one.
//!
//! Success and failure coalesce alike from the ONE open: every borrower of a failed
//! wave receives the same shared error, identity and payload whole, through
//! `Borrow<CoreError>` into Core's own seam — no desktop-side error reconstruction,
//! no retry patched on top, no off-map open that could bypass a generation. A later
//! independent read after the failed slot retired opens normally in its own right.
//!
//! Tests drive the same algorithm on the generic cell with owned fixtures; this
//! leaf is the thin, type-safe wiring of that algorithm onto Core's own access. No
//! test here claims a real kubectl or file-materialisation runtime proof.

use std::borrow::Borrow;
use std::sync::Arc;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::context::Context;
use apprafter_core::error::{CoreError, CoreResult};
use apprafter_core::kube::Kube;
use apprafter_core::target_ref::TargetRef;

use crate::access_cell::{BorrowError, CellLease};
use crate::shared_access::ResourceCell;

/// One borrower's hold on the pooled access: Core's own [`ClusterAccess`] behind
/// the pool's Arc, its materialised kubeconfig copy shared by every borrower's
/// clone and removed with the last one. `Borrow<ClusterAccess>` makes it a valid
/// opener answer for Core's `status::read_with_opener`, which holds it through the
/// read — the copy lives exactly while the read does.
pub type AccessLease = CellLease<Arc<ClusterAccess>, CoreError>;

/// The opener's type, boxed so the cell stays nameable.
type PoolOpener =
    Box<dyn Fn(&str, &CancellationToken) -> CoreResult<Arc<ClusterAccess>> + Send + Sync>;

/// One shell-context pool: one open [`ClusterAccess`] per target and store
/// generation while overlapping reads of that target are out, gone with the last
/// one.
pub struct AccessPool {
    cell: ResourceCell<Arc<ClusterAccess>, CoreError, PoolOpener>,
}

impl AccessPool {
    /// The pool over `ctx`: its opener is Core's own, over the named target.
    pub fn new(ctx: Context) -> Self {
        let open: PoolOpener = Box::new(move |name, cancel| {
            let target = TargetRef::named(&ctx, name)?;
            ClusterAccess::open(&ctx, &target, cancel).map(Arc::new)
        });
        AccessPool {
            cell: ResourceCell::new(open),
        }
    }

    /// Borrow the target's shared access in this generation: one open on its own
    /// worker, coalesced; the lease's drop releases this borrower's interest, and
    /// the last active borrower removes the cleartext copy. The refusal is this
    /// caller's own cancellation, the ONE shared open's failure (the same error
    /// every joined borrower gets), or a lost worker.
    pub fn access(
        &self,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<AccessLease, BorrowError<CoreError>> {
        self.cell.access(target, cancel)
    }

    /// Retire every slot of the generations gone by (the registry's lock/quit
    /// seam, outside every guard): in-flight opens are cancelled and their results
    /// dropped, live leases keep their own clones until they end, and the next
    /// borrow opens in the new generation.
    pub fn invalidate(&self) {
        self.cell.invalidate();
    }
}

impl CellLease<Arc<ClusterAccess>, CoreError> {
    /// The cluster API over this borrow's shared copy.
    pub fn kube(&self) -> &dyn Kube {
        self.resource().as_ref().kube()
    }
}

impl Borrow<ClusterAccess> for CellLease<Arc<ClusterAccess>, CoreError> {
    fn borrow(&self) -> &ClusterAccess {
        self.resource().as_ref()
    }
}
