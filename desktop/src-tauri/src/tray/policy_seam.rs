// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Shell-facing tray seam (WI-910, ADR 0073), split from the pure
//! capability policy along the corrections' own boundary — Shell-facing
//! here, backend-internal in [`super::policy`]. [`NativeSeam`] is the
//! seam the Shell injects as `Arc<dyn NativeSeam>` (dyn-compatible,
//! ordinary boxed futures — no `async_trait`, no new dependency): it
//! accepts the owned latest [`Presentation`] for coalesced refresh,
//! exposes the IPC cache's cached capability and one bounded fresh-close
//! check whose [`CloseCheck`] result carries the opaque permit, immediate
//! permit validation, and the non-blocking stop. The raw Linux probe
//! asks are backend-internal and appear nowhere in this contract.
//! [`UnimplementedSeam`] is the honest no-I/O stand-in, usable as the
//! default on platforms whose tray backend has not landed: it opens no
//! bus, runs no probe, grants no permit, and answers exactly what an
//! unimplemented platform honestly can — [`TrayCapability::Unknown`]
//! and the fixed words.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use apprafter_desktop_ipc::TrayCapability;

use crate::tray::contract::Presentation;
use crate::tray::policy::{Permit, Policy, ProofFact};

/// The Shell-facing seam (WI-896 implements it; the Shell injects it as
/// `Arc<dyn NativeSeam>` — dyn-compatible, ordinary boxed futures, no
/// `async_trait`, no new dependency). It accepts the owned latest
/// [`Presentation`] for coalesced refresh, exposes the IPC cache's
/// cached capability and one bounded fresh-close check whose result
/// carries the opaque permit, immediate permit validation, and the
/// non-blocking stop. The raw Linux probe asks are backend-internal,
/// not part of this contract.
pub trait NativeSeam: Send + Sync {
    /// Hands the owned latest presentation to the platform face: the
    /// coalesced-refresh input — many hands, one rendered face.
    fn set_presentation(&self, presentation: Presentation);

    /// The IPC cache's current capability answer — cache only, no probe.
    fn cached_capability(&self) -> TrayCapability;

    /// One bounded fresh-close check: the boxed future resolves within
    /// the given whole-check budget, and the result carries the observed
    /// portable fact plus the opaque permit the policy delivered — at
    /// most once, and only for this fresh requested check.
    fn fresh_close_check(
        &self,
        budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>>;

    /// Immediate permit validation for the hide: same controller, same
    /// era, proof still standing.
    fn admits(&self, permit: &Permit) -> bool;

    /// The non-blocking stop request: returns at once, always.
    fn stop_request(&self);
}

/// The Shell-facing result of one bounded fresh-close check: the portable
/// fact the backend observed and the opaque permit the policy delivered
/// for it, if this was the fresh requested close check and it proved.
#[derive(Debug)]
pub struct CloseCheck {
    /// The observed fact, whatever the policy did with it.
    pub fact: ProofFact,
    /// The permit, present only for a fresh granted close check.
    pub permit: Option<Permit>,
}

/// The honest no-I/O stand-in, usable as the default on platforms whose
/// tray backend has not landed: it opens no bus, runs no probe, grants
/// no permit, and answers exactly what an unimplemented platform
/// honestly can — [`TrayCapability::Unknown`] and the fixed words.
pub struct UnimplementedSeam {
    policy: Mutex<Policy>,
    presentation: Mutex<Option<Presentation>>,
}

impl Default for UnimplementedSeam {
    fn default() -> Self {
        Self::new()
    }
}

impl UnimplementedSeam {
    /// Builds the stand-in over its own fresh policy.
    pub fn new() -> Self {
        Self {
            policy: Mutex::new(Policy::new()),
            presentation: Mutex::new(None),
        }
    }
}

impl NativeSeam for UnimplementedSeam {
    fn set_presentation(&self, presentation: Presentation) {
        *self.presentation.lock().unwrap() = Some(presentation);
    }

    fn cached_capability(&self) -> TrayCapability {
        self.policy.lock().unwrap().capability().clone()
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        // No bus, no probe, no I/O: the honest fact is fixed, and the
        // policy's own gates decide what such an answer may deliver.
        let fact = ProofFact::Unknown {
            reason: "the tray backend for this platform is not implemented yet",
        };
        let permit = {
            let mut policy = self.policy.lock().unwrap();
            policy
                .close_check_requested()
                .map(|ticket| policy.proof(ticket, fact).permit)
                .flatten()
        };
        Box::pin(std::future::ready(CloseCheck { fact, permit }))
    }

    fn admits(&self, permit: &Permit) -> bool {
        self.policy.lock().unwrap().admits(permit)
    }

    fn stop_request(&self) {
        self.policy.lock().unwrap().stop_requested();
    }
}
