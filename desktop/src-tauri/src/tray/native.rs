// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's native producers' route into the same close leaf and the
//! recovery actor (WI-949): the zero-arg callees the hook-bearing
//! controller construction carries. The external-loss sink invalidates
//! the close admission leaf synchronously — the ordinary external route
//! ([`CloseCore::invalidate_external`], WI-948; never the terminal
//! entry) — and then arms the recovery demand, so a repeated accepted
//! loss always invalidates first and schedules recovery second, and the
//! demand survives a later dispatch failure. The reveal sink arms the
//! same recovery demand: the actor observes the actual window before any
//! effect, so a reveal demand and a loss demand converge into one
//! retained truth. No lock, no wait, no Shell, no AppHandle: weak-free
//! owned handles only, send-and-return — the controller calls these
//! outside its own guards.

use std::sync::Arc;

use crate::tray::close_core::CloseCore;
use crate::tray::contract::LossSink;

use super::recovery::RecoveryHandle;

/// The controller construction's external-loss callee: synchronous
/// same-leaf invalidation first, then the recovery demand. A loss with no
/// current pipeline still arms recovery — an accepted loss is a loss even
/// when the close leaf had nothing to invalidate, and the demand bit
/// coalesces repeats.
pub fn external_loss_sink(close: Arc<CloseCore>, recovery: &RecoveryHandle) -> LossSink {
    let recovery = recovery.clone();
    Arc::new(move || {
        close.invalidate_external();
        recovery.request();
    })
}

/// The controller construction's hidden-window reveal callee: the same
/// recovery demand, nothing more. The actor's effect observes the window
/// itself, so a stale reveal demand shows nothing that is already visible.
pub fn reveal_sink(recovery: &RecoveryHandle) -> LossSink {
    let recovery = recovery.clone();
    Arc::new(move || {
        recovery.request();
    })
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
