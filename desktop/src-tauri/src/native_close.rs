// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The production close-effects adapter (WI-950): the concrete
//! [`CloseEffects`] implementation the coordinator runtime drives,
//! built over a `Weak<NativeUiRoot>` (the packet's capture rule — the
//! root's strong owner stays the external run stack), the shell's
//! weak binding, and the REAL recovery handle. No AppHandle clone
//! leaves the root; every use upgrades the weak root for one bounded
//! synchronous operation and drops.
//!
//! # Facts, sampled never cached
//!
//! - Settings: the store's packed projection
//!   ([`SettingsStore::tray_close_snapshot`]) — no writer mutex, no
//!   file read, safe on the main thread even mid-save. A gone root
//!   answers the disabled pair: nothing may hide on a dead root.
//! - Owner liveness: the [`NotifierTrayOwner`] RETAINED at
//!   construction from the runtime's own successful acquisition (never
//!   an `Establishment::Primary` sample, never a service-ok
//!   shorthand). No retained owner is simply not live.
//! - Quitting: the shell's own fact; a root whose shell is gone
//!   answers quitting — the conservative gate, no hide past a dead
//!   root.
//! - Recovery pending: the REAL [`RecoveryHandle`]'s one-snapshot
//!   `pending()` (episode, occupied physical job or retained demand).
//!   A missing recovery handle fails CLOSED: with recovery status
//!   unknowable, no hide is admitted — never a fabricated `false`.
//!
//! # Effects
//!
//! The proof future rides the installed seam through the shell's
//! delivery handle, paired with THAT exact seam `Arc` for the later
//! permit validation. The hide is the main window's bounded `hide()`
//! for the dispatched main-thread job (it touches nothing else — the
//! lock machine, the held key, the idle deadlines and the file polls
//! stay exactly as they were); the RUNTIME's hide arm arms the
//! recovery demand through this adapter when that hide fails. The quit
//! consumes a real [`QuitGrant`] through the app's existing
//! [`quit`](crate::app::quit) flow, and the settings acknowledgement is
//! the store's real blocking write — the coordinator calls it only
//! from its executor thread, never on main and never under a guard.
//!
//! Nothing here starts, registers, activates or intercepts: the
//! adapter is pure construction, and the future WI-898/922 activation
//! wires it.

use std::sync::{Arc, Weak};
use std::time::Duration;

use tauri::{Manager, Runtime};

use crate::app::{self, Shell};
use crate::native_ui::{MainDispatchRefused, MainThreadDispatch, MainThreadJob, NativeUiRoot};
use crate::notifier::runtime::NotifierTrayOwner;
use crate::settings::TrayCloseSettings;
use crate::tray::close_core::policy::persist::WriteResult;
use crate::tray::close_core::policy::runtime::{CloseEffects, PairedCheck, ProofFuture};
use crate::tray::close_core::policy::QuitGrant;
use crate::tray::recovery::RecoveryHandle;
use crate::window::MAIN;

/// The production adapter: weak root, the retained tray owner, the
/// main-thread dispatch and the REAL recovery handle when one exists.
/// Generic over the runtime so the owned fixtures drive it over
/// `tauri::test::MockRuntime` — never a desktop app.
pub struct NativeCloseDeps<R: Runtime> {
    root: Weak<NativeUiRoot<R>>,
    /// The owner retained at construction: the runtime's own
    /// acquisition lease, sampled for liveness only, never used for IO.
    owner: Option<NotifierTrayOwner>,
    /// The main-thread dispatch, built once over the same weak root.
    dispatch: MainThreadDispatch,
    /// The REAL recovery handle, when the root had one at construction.
    /// `None` fails every pending sample closed.
    recovery: Option<RecoveryHandle>,
}

impl<R: Runtime> NativeCloseDeps<R> {
    /// Builds the adapter over a published root. Call OFF MAIN and
    /// before any coordinator start: the owner retention and the
    /// recovery-handle read are construction-time; afterwards every
    /// use re-upgrades the weak root for one bounded ask. A root
    /// without a started recovery actor still constructs — its pending
    /// samples then fail closed — so a degraded start never fabricates
    /// recovery facts. The owner is acquired HERE (construction time):
    /// the owned fixtures establish the owner BEFORE constructing, so
    /// a `None` retention is impossible for them; the production
    /// binder uses [`Self::with_owner`] to move in the EXACT lease its
    /// bounded acquisition returned, never a re-sample.
    pub fn new(root: &Arc<NativeUiRoot<R>>) -> Self {
        let shell = root.shell();
        Self {
            root: Arc::downgrade(root),
            owner: shell
                .as_ref()
                .and_then(|shell| shell.notifier.tray_owner().ok()),
            dispatch: crate::native_ui::main_thread_dispatch(Arc::downgrade(root)),
            recovery: root.recovery(),
        }
    }

    /// The production constructor (WI-954): `owner` is the EXACT lease
    /// the binder's bounded acquisition returned — moved in, never
    /// re-sampled — so there is no sample-to-construction gap where the
    /// owner could end unnoticed. Later loss still fails closed:
    /// `owner_live` reads the retained lease's paired end signal on
    /// every ask. Everything else is identical to [`Self::new`],
    /// including the fail-closed recovery-handle read.
    pub(crate) fn with_owner(root: &Arc<NativeUiRoot<R>>, owner: NotifierTrayOwner) -> Self {
        Self {
            root: Arc::downgrade(root),
            owner: Some(owner),
            dispatch: crate::native_ui::main_thread_dispatch(Arc::downgrade(root)),
            recovery: root.recovery(),
        }
    }

    /// The upgraded root for one bounded ask; `None` when gone.
    fn root(&self) -> Option<Arc<NativeUiRoot<R>>> {
        self.root.upgrade()
    }

    /// The upgraded shell for one bounded ask; `None` when gone.
    fn shell(&self) -> Option<Arc<Shell>> {
        self.root().and_then(|root| root.shell())
    }
}

impl<R: Runtime> CloseEffects for NativeCloseDeps<R> {
    fn settings(&self) -> TrayCloseSettings {
        match self.shell() {
            Some(shell) => shell.settings.tray_close_snapshot(),
            // A gone root: nothing may hide on it — the disabled pair
            // is the honest projection of "no settings reachable".
            None => TrayCloseSettings {
                enabled: false,
                notice_seen: false,
            },
        }
    }

    fn owner_live(&self) -> bool {
        self.owner.as_ref().is_some_and(|owner| owner.live())
    }

    fn shell_quitting(&self) -> bool {
        match self.shell() {
            Some(shell) => shell.quitting(),
            // A gone shell cannot quit or stay — the conservative gate.
            None => true,
        }
    }

    fn recovery_pending(&self) -> bool {
        // Fail closed: without the real handle the pending fact is
        // unknowable, and an unknowable recovery state bars the hide.
        self.recovery
            .as_ref()
            .is_none_or(|recovery| recovery.pending())
    }

    fn fresh_close_check(&self, budget: Duration) -> Option<ProofFuture> {
        let seam = self.shell()?.tray_handle().installed_seam()?;
        let paired_seam = Arc::clone(&seam);
        let future = seam.fresh_close_check(budget);
        Some(Box::pin(async move {
            let check = future.await;
            Some(PairedCheck {
                check,
                seam: paired_seam,
            })
        }))
    }

    fn dispatch_main(&self, job: MainThreadJob) -> Result<(), MainDispatchRefused> {
        (self.dispatch)(job)
    }

    fn hide(&self) -> Result<(), String> {
        let root = self
            .root()
            .ok_or_else(|| "the native UI root is gone".to_string())?;
        let window = root
            .app_handle()
            .get_webview_window(MAIN)
            .ok_or_else(|| "the main window is gone".to_string())?;
        window.hide().map_err(|e| e.to_string())?;
        // The successful hide publishes the visibility facts — the same
        // publication the reveal path makes — so the page hears the
        // truth. A publication failure is logged and NEVER rewritten
        // into a hide failure: the window DID hide; the honest outcome
        // is a successful hide with a failed publication, not a
        // fabricated refusal.
        crate::window_visibility::publish_on(&window, "the window hiding to the tray");
        Ok(())
    }

    fn request_recovery(&self) {
        if let Some(recovery) = self.recovery.as_ref() {
            if !recovery.request() {
                tracing::warn!("the recovery demand was not armed: recovery is terminal");
            }
        }
    }

    fn arm_recovery_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        // The REAL handle takes the sender-shaped hook; a second bind
        // is refused and logged. Without a handle there is nothing to
        // arm — pending already fails closed, and the parked job's own
        // stored deadline still bounds every revalidation.
        if let Some(recovery) = self.recovery.as_ref() {
            if recovery.set_wake_hook(wake).is_err() {
                tracing::warn!("the recovery wake hook was already bound");
            }
        }
    }

    fn acknowledge_notice(&self) -> WriteResult {
        // The coordinator runs this only on its executor thread; the
        // store's writer mutex and file IO happen HERE and nowhere
        // else in the close path.
        match self.shell() {
            Some(shell) => match shell.settings.acknowledge_close_to_tray_notice() {
                Ok(()) => WriteResult::Succeeded,
                Err(e) => {
                    tracing::warn!("the close notice was not acknowledged: {e}");
                    WriteResult::Failed
                }
            },
            None => WriteResult::Failed,
        }
    }

    fn quit(&self, grant: QuitGrant) {
        // The grant's authority is consumed by THIS call — whichever
        // honest arm runs, the one-shot value is spent here and
        // nowhere else; dropping it resets no latch.
        let Some(root) = self.root() else {
            tracing::warn!("the close quit grant arrived after the root went");
            let _ = grant;
            return;
        };
        let Some(shell) = root.shell() else {
            tracing::warn!("the close quit grant arrived after the shell went");
            let _ = grant;
            return;
        };
        // WI-954: the already-minted grant routes through the app's
        // capacity-one close-Quit reservation — the SAME entry every
        // close-triggered quit uses — so the leaf's synchronous terminal
        // retirement and the single scheduled `app::quit` happen the one
        // honest way, off MAIN's admission path and off this actor
        // thread's guard scope alike.
        app::request_close_quit(root.app_handle(), &shell);
        let _ = grant;
    }

    fn tray_changed(&self) {
        // The weak, non-owning lifetime-safe emit (WI-951): upgrade for
        // the one payloadless publish, drop; called outside every guard
        // by the runtime. A gone root has no page to tell.
        if let Some(root) = self.root() {
            crate::native_ui::emit_tray_changed(&root);
        }
    }
}

#[cfg(test)]
#[path = "native_close_tests.rs"]
mod tests;
