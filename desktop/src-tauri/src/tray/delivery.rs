// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Tray delivery over the owned coalesced runner (WI-925 Slice B, the
//! WI-928 implementation authority): [`TrayDelivery`] owns a
//! [`LoopOwner`] and a shared [`DeliveryState`]; its drain and terminal
//! callbacks capture ONLY that state, so the ownership graph stays a
//! directed chain — callback → state → leaf — with no state → owner and
//! no state → callback edge, and the leaf never reaches the callbacks
//! (the WI-927/GOTCHA-696 shape is preserved).
//!
//! Facts are bound ONCE at an explicit [`TrayDelivery::start`]: the
//! permanent `OnceLock` marker rejects any replacement while the
//! accepted source is executing out of its slot, after a panic and
//! after a spawn failure — checked without the source mutex, so it
//! never blocks a running sample. Every admitted drain samples the
//! bound source even with no seam installed (owner-gone must end the
//! loop regardless of delivery state); `SourceGone` answers
//! [`DrainControl::Stop`] — never an immortal idle loop. One
//! `Sample::Facts` `now_ms` judges the snapshot AND the presentation;
//! there is no TTL, no menu policy and no native factory here.
//!
//! The one-time install slot is the OCCUPIED descriptor itself:
//! [`DeliveryHandle::install`] publishes a whole
//! `InstalledDesc { seam, hint, presenter }` atomically, where the
//! presenter is `None` ONLY while a drain presents with no guard held.
//! Seam and hint stay reachable from the descriptor even then, so a
//! stop racing an in-flight sample still stops the accepted seam and
//! can still announce the capability invalidation. The exposed
//! capability is exactly `Unknown { reason: None }` until a real
//! installed read differs from it; commits require a non-terminal core
//! AND an open leaf admission, so a late read can never resurrect a
//! closed delivery, and [`DeliveryHandle::capability`] answers the
//! terminal `Unknown { reason: None }` as soon as admission closes —
//! even while the terminal hook is still running. The terminal hook
//! records that invalidation BEFORE its external calls, attempts
//! `seam.stop_request()` and the payloadless hint independently under
//! `catch_unwind`, and rethrows after both so A records
//! [`TerminalState::Failed`] only for a real hook failure; a drained
//! loop panic with a healthy hook is honest `Done`. Bounded observation
//! delegates to A's join-free `observe_within`; `join_blocking` is
//! deliberately NOT re-exposed, and `Drop` inherits A: the owner closes
//! admission, stops the installed seam and never joins.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use apprafter_desktop_ipc::TrayCapability;

use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::policy_seam::NativeSeam;
use crate::tray::refresh_presenter::{Emblem, RefreshPresenter};
use crate::tray::runner::{
    Completion, DrainControl, LoopOwner, StartError, TerminalCause, TrayStop, TrayWake,
};

/// What one sample of the once-bound fact source answers.
/// `SourceGone` ends the delivery's loop; `Facts` carry the caller's
/// single clock instant — the delivery reads no clock of its own — the
/// authoritative snapshot (`None` is the honest starting-unknown, and a
/// `SecondInstance` answer has no view at all), the tray-badge setting
/// and the Lock item's current truth carried verbatim.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Sample {
    /// The fact source is gone: stop the loop, install state or not.
    SourceGone,
    /// One authoritative instant of presentation facts.
    Facts {
        /// The caller's instant; judged against the snapshot only.
        now_ms: u64,
        /// The published generation, `None` before the first one.
        snapshot: Option<NotifierSnapshot>,
        /// The `tray_badge` setting as it stands.
        badge: bool,
        /// The Lock item's truth, mapped elsewhere, shown here.
        menu: LockMenu,
    },
}

/// The once-bound fact source: bound exactly once by
/// [`TrayDelivery::start`], moved out of its slot only while a drain
/// samples it (the guard restores it, even on unwind).
pub type FactSource = Box<dyn FnMut() -> Sample + Send>;

/// The payloadless capability-change hint (the Shell's tray-changed
/// publisher later), invoked outside every guard and only for an actual
/// stored/read-visible change.
pub type HintSink = Arc<dyn Fn() + Send + Sync>;

/// Why [`DeliveryHandle::install`] refused. The rejected seam stays the
/// caller's: the handle takes `&Arc` and never drops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// The delivery is terminal (stop, failure, drop or source gone):
    /// one successful lifetime only, no later install.
    Terminal,
    /// The one-time slot is occupied — including while a sample has the
    /// presenter out; the descriptor itself is the install marker.
    AlreadyInstalled,
}

/// The stable occupied descriptor: seam and hint stay reachable for the
/// delivery's whole life (the stop hook reads them even mid-sample),
/// the presenter is `None` ONLY while a drain presents guard-free.
struct InstalledDesc {
    seam: Arc<dyn NativeSeam>,
    hint: HintSink,
    presenter: Option<RefreshPresenter>,
}

/// The core mutex's state: the one-time slot, the exposed capability
/// (exactly `Unknown { reason: None }` until an installed read differs)
/// and the monotone terminal bit — written only by the terminal hook.
struct CoreState {
    slot: Option<InstalledDesc>,
    exposed: TrayCapability,
    terminal: bool,
}

/// The shared delivery state: two standalone mutexes (core and source
/// slot, never nested) plus the permanent bind marker and the
/// late-filled leaf wake. Declared lock graph: core → leaf for a SHORT
/// authoritative admission read; the terminal hook takes core only
/// after A's `fire_terminal` has released the leaf and the callbacks
/// slot; no guard is ever held across a source sample, a native call, a
/// hint, or a final `Arc` drop.
struct DeliveryState {
    core: Mutex<CoreState>,
    source: Mutex<Option<FactSource>>,
    bound: OnceLock<()>,
    wake: OnceLock<TrayWake>,
}

impl DeliveryState {
    fn lock_core(&self) -> MutexGuard<'_, CoreState> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The short authoritative admission read through the leaf: open
    /// only while the loop's admission is still open.
    fn admission_open(&self) -> bool {
        self.wake.get().is_some_and(TrayWake::admission_open)
    }

    /// The exposed capability: terminal truth the moment admission
    /// closes — even if the terminal hook is still running — otherwise
    /// the last committed installed read.
    fn capability(&self) -> TrayCapability {
        let core = self.lock_core();
        if core.terminal || !self.admission_open() {
            return TrayCapability::Unknown { reason: None };
        }
        core.exposed.clone()
    }

    /// Owned installed-seam access for later close/actions (WI-920/921);
    /// no factory lives here.
    fn installed_seam(&self) -> Option<Arc<dyn NativeSeam>> {
        self.lock_core()
            .slot
            .as_ref()
            .map(|desc| Arc::clone(&desc.seam))
    }

    /// One-time install: validates nothing itself — the caller supplies
    /// an already-validated [`Emblem`] (an invalid one cannot construct,
    /// so the slot is never consumed by a stand-in) — rejects after
    /// stop/failure or an occupied slot, publishes the WHOLE descriptor
    /// atomically, then asks a fresh drain to replay the then-current
    /// facts. Serialized with stop by the same core mutex: a committed
    /// install is always seen by the stop hook, so no accepted seam is
    /// ever left unstopped. The seam and hint arrive BY REFERENCE: a
    /// rejected install adds no reference and destroys no caller object
    /// — the arguments drop in the caller's frame, outside all guards.
    fn install(
        &self,
        seam: &Arc<dyn NativeSeam>,
        emblem: Emblem,
        hint: &HintSink,
    ) -> Result<(), InstallError> {
        {
            let mut core = self.lock_core();
            if core.terminal || !self.admission_open() {
                return Err(InstallError::Terminal);
            }
            if core.slot.is_some() {
                return Err(InstallError::AlreadyInstalled);
            }
            core.slot = Some(InstalledDesc {
                seam: Arc::clone(seam),
                hint: Arc::clone(hint),
                presenter: Some(RefreshPresenter::new(emblem)),
            });
        }
        if let Some(wake) = self.wake.get() {
            wake.wake();
        }
        Ok(())
    }
}

/// Takes the accepted source box out under the source mutex alone and
/// restores it on drop — including during an unwind — so the accepted
/// binding never disappears permanently while it executes.
struct SourceGuard<'a> {
    slot: &'a Mutex<Option<FactSource>>,
    source: Option<FactSource>,
}

fn take_source<'a>(slot: &'a Mutex<Option<FactSource>>) -> Option<SourceGuard<'a>> {
    let source = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    source.map(move |source| SourceGuard {
        slot,
        source: Some(source),
    })
}

impl SourceGuard<'_> {
    fn call(&mut self) -> Sample {
        (self
            .source
            .as_mut()
            .expect("the guard holds the accepted source"))()
    }
}

impl Drop for SourceGuard<'_> {
    fn drop(&mut self) {
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = self.source.take();
    }
}

/// Restores the presenter into the descriptor on drop: PRESENTER
/// BOOKKEEPING only — never capability, admission or terminal state —
/// and safe during an unwind because no lock is held while it drops.
struct PresenterGuard<'a> {
    core: &'a Mutex<CoreState>,
    presenter: Option<RefreshPresenter>,
}

impl PresenterGuard<'_> {
    /// The semantic observation, guard-free: recomputed for exactly
    /// these inputs; `None` only where the accepted model has no view.
    fn observe(
        &mut self,
        snapshot: Option<&NotifierSnapshot>,
        badge: bool,
        now_ms: u64,
        menu: LockMenu,
    ) -> Option<Presentation> {
        self.presenter
            .as_mut()?
            .observe(snapshot, badge, now_ms, menu)
    }
}

impl Drop for PresenterGuard<'_> {
    fn drop(&mut self) {
        // Presenter bookkeeping ONLY: the presenter returns to the
        // descriptor if its slot is still empty; if it cannot return
        // (structurally unreachable — one drain at a time), the value
        // stays in this guard and drops after the lock is released.
        // Never capability, admission or terminal state.
        let mut core = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(desc) = core.slot.as_mut() {
            if desc.presenter.is_none() {
                desc.presenter = self.presenter.take();
            }
        }
    }
}

/// One admitted drain: samples the once-bound source ALWAYS (even
/// uninstalled), answers `Stop` on `SourceGone`, and otherwise presents
/// and observes capability with NO guard held, committing only over a
/// non-terminal core with open leaf admission.
fn run_drain(state: &DeliveryState) -> DrainControl {
    let sample = {
        let Some(mut guard) = take_source(&state.source) else {
            return DrainControl::Continue;
        };
        guard.call()
    };
    let Sample::Facts {
        now_ms,
        snapshot,
        badge,
        menu,
    } = sample
    else {
        return DrainControl::Stop;
    };
    let (seam, hint, presenter) = {
        let mut core = state.lock_core();
        match core.slot.as_mut() {
            Some(desc) => (
                Arc::clone(&desc.seam),
                Arc::clone(&desc.hint),
                desc.presenter.take(),
            ),
            // Sampled with no seam installed: presentation needs a seam;
            // source-lifetime detection does not.
            None => return DrainControl::Continue,
        }
    };
    let mut restore = PresenterGuard {
        core: &state.core,
        presenter,
    };
    if let Some(presentation) = restore.observe(snapshot.as_ref(), badge, now_ms, menu) {
        // The native handoff: may be slow or re-enter `wake`; no guard.
        seam.set_presentation(presentation);
    }
    let capability = seam.cached_capability();
    let changed = {
        let mut core = state.lock_core();
        if !core.terminal && state.admission_open() && core.exposed != capability {
            core.exposed = capability.clone();
            true
        } else {
            false
        }
    };
    if changed {
        hint();
    }
    DrainControl::Continue
}

/// The terminal hook, fired exactly once by A outside every guard.
/// Invalidation is recorded BEFORE any external call; both external
/// attempts are independent; a panic in either is rethrown after both,
/// which A records as [`TerminalState::Failed`] — never a clean
/// teardown — while the capability is already `Unknown` regardless.
fn run_terminal(state: &DeliveryState, cause: TerminalCause) {
    let _ = cause; // every cause is the same terminal truth here
    let (seam, hint, changed) = {
        let mut core = state.lock_core();
        let old = std::mem::replace(&mut core.exposed, TrayCapability::Unknown { reason: None });
        core.terminal = true;
        match core.slot.as_ref() {
            Some(desc) => (
                Arc::clone(&desc.seam),
                Arc::clone(&desc.hint),
                old != core.exposed,
            ),
            // Never installed: nothing external exists to stop or announce.
            None => return,
        }
    };
    let stop_failed = catch_unwind(AssertUnwindSafe(move || seam.stop_request())).is_err();
    let hint_failed = if changed {
        catch_unwind(AssertUnwindSafe(move || hint())).is_err()
    } else {
        false
    };
    if stop_failed || hint_failed {
        panic!("the delivery terminal callback failed after recording invalidation");
    }
}

/// The tray delivery owner: mutable-owner operations only. The
/// [`DeliveryHandle`] clone is the independent state-only access Shell
/// keeps while this owner is taken out for start/observe/Drop.
pub struct TrayDelivery {
    owner: LoopOwner,
    state: Arc<DeliveryState>,
}

/// The clonable state-only handle: capability, install and owned seam
/// access without borrowing the mutable owner. No owner, no
/// `join_blocking`, no callbacks reachable from here.
#[derive(Clone)]
pub struct DeliveryHandle {
    state: Arc<DeliveryState>,
}

impl DeliveryHandle {
    /// The exposed capability (terminal-honest).
    pub fn capability(&self) -> TrayCapability {
        self.state.capability()
    }

    /// The one-time install; see [`DeliveryState::install`]. The seam
    /// and hint stay caller-owned unless the install commits.
    pub fn install(
        &self,
        seam: &Arc<dyn NativeSeam>,
        emblem: Emblem,
        hint: &HintSink,
    ) -> Result<(), InstallError> {
        self.state.install(seam, emblem, hint)
    }

    /// The installed seam, if the one-time slot was ever consumed.
    pub fn installed_seam(&self) -> Option<Arc<dyn NativeSeam>> {
        self.state.installed_seam()
    }
}

impl Default for TrayDelivery {
    fn default() -> Self {
        Self::new()
    }
}

impl TrayDelivery {
    /// PURE: no thread, no clock read, no native work. The slot stays
    /// empty and the exposed capability exactly `Unknown { reason:
    /// None }`; the wake handle exists before Shell does.
    pub fn new() -> Self {
        Self::build(Arc::new(Self::fresh_state()))
    }

    fn fresh_state() -> DeliveryState {
        DeliveryState {
            core: Mutex::new(CoreState {
                slot: None,
                exposed: TrayCapability::Unknown { reason: None },
                terminal: false,
            }),
            source: Mutex::new(None),
            bound: OnceLock::new(),
            wake: OnceLock::new(),
        }
    }

    /// Builds the owner over the state-only callbacks and fills the
    /// late leaf wake BEFORE the delivery is published anywhere.
    fn build(state: Arc<DeliveryState>) -> Self {
        let (drain_state, hook_state) = (Arc::clone(&state), Arc::clone(&state));
        let owner = LoopOwner::new(
            move || run_drain(&drain_state),
            move |cause| run_terminal(&hook_state, cause),
        );
        Self::finish(state, owner)
    }

    fn finish(state: Arc<DeliveryState>, owner: LoopOwner) -> Self {
        let _ = state.wake.set(owner.wake_handle());
        Self { owner, state }
    }

    /// The clonable state-only handle.
    pub fn handle(&self) -> DeliveryHandle {
        DeliveryHandle {
            state: Arc::clone(&self.state),
        }
    }

    /// The quit-side stop handle over the REAL owner (WI-926): the Shell
    /// keeps it independently of this delivery's owner slot, so a quit
    /// closes admission and stops the installed seam even while the owner
    /// is out of the slot for a start or an observation. No stop handle
    /// and no callbacks live in [`DeliveryState`]; see
    /// [`runner::TrayStop`] for the weak-callback contract.
    pub fn stop_handle(&self) -> TrayStop {
        self.owner.stop_handle()
    }

    /// The leaf-only wake, available before Shell or LockMachine exist.
    pub fn wake_handle(&self) -> TrayWake {
        self.owner.wake_handle()
    }

    /// Binds the fact source EXACTLY once and starts the loop. The
    /// permanent marker is checked WITHOUT the source mutex, so a start
    /// is refused while the accepted source is executing out of its
    /// slot, after a panic and after a spawn failure — and it wins over
    /// the owner's own state. A stopped-before-start first call binds,
    /// then reports [`StartError::AdmissionClosed`] (the hook fired).
    pub fn start(&mut self, source: FactSource) -> Result<(), StartError> {
        if self.state.bound.get().is_some() {
            return Err(StartError::AlreadyStarted);
        }
        let _ = self.state.bound.set(());
        *self
            .state
            .source
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(source);
        self.owner.start()
    }

    /// Cooperative stop: A closes admission and fires the terminal hook
    /// — invalidation, seam stop and hint — exactly once.
    pub fn stop_request(&self) {
        self.owner.stop_request();
    }

    /// Bounded, join-free completion observation (A's API).
    pub fn observe_within(&mut self, budget: Duration) -> Completion {
        self.owner.observe_within(budget)
    }

    /// Test-only short positive backstop; production keeps the fixed
    /// 5-second one. Test support, counted separately.
    #[cfg(test)]
    pub(crate) fn with_interval(interval: Duration) -> Self {
        Self::build_test(interval, false)
    }

    /// Test-only failing spawn over the REAL production start handling.
    /// Test support, counted separately.
    #[cfg(test)]
    pub(crate) fn with_failing_spawn(interval: Duration) -> Self {
        Self::build_test(interval, true)
    }

    #[cfg(test)]
    fn build_test(interval: Duration, fail_spawn: bool) -> Self {
        let state = Arc::new(Self::fresh_state());
        let (drain_state, hook_state) = (Arc::clone(&state), Arc::clone(&state));
        let mut owner = LoopOwner::with_interval(
            move || run_drain(&drain_state),
            move |cause| run_terminal(&hook_state, cause),
            interval,
        );
        if fail_spawn {
            owner.fail_spawn_for_test();
        }
        Self::finish(state, owner)
    }
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
