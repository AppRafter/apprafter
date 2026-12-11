// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native UI root and its lifetime bridge (WI-949): the weak-root
//! ownership the whole native tray hangs off, the one Shell-lifetime
//! installer, the owner-loss terminal, the guarded tray actions and the
//! recovery actor's production window.
//!
//! # Ownership (the supervisor's root decision)
//!
//! [`NativeUiRoot`] owns the one long-term [`AppHandle`] in this bridge,
//! the shell's [`Weak`] (bound exactly once, C3), the owner-terminal
//! fact, the close admission leaf and the recovery handle. The ONLY
//! strong owner is the external named slot [`RootSlot`], held on `run`'s
//! own caller stack — outside Tauri's callback and manager storage. The
//! setup/run callbacks, the shell's own emit closures, the notifier's
//! sink, the action/loss sinks, the hint and every queued UI closure
//! capture only `Weak` roots (or nothing of the root at all); the root
//! itself is never `manage`d — a managed `Option<Arc<root>>` would still
//! close the root→AppHandle→manager→slot→root cycle. The cycle audit's
//! positive proof: every path from runtime callback storage into this
//! bridge goes through `Weak::upgrade` at use time; no field, closure or
//! managed state in this module holds an `Arc<NativeUiRoot>`.
//!
//! `RunEvent::ExitRequested` keeps the app's existing prevent+quit logic;
//! [`on_exit`] runs only on the real `Exit`: it detaches the external
//! slot, marks the root terminal, closes the close admission terminally
//! (the narrow WI-948 entry — never for ordinary loss), requests the
//! independent `TrayStop` and stops the recovery actor, all before the
//! shell's own disposal. A build error before publication finds the slot
//! empty: the fallback is the honest nothing.
//!
//! # The installer (reserve → acquire → construct → publish → start)
//!
//! [`install_native_backend`] is the explicit production Linux setup's
//! only native entry: one Shell-lifetime reservation
//! ([`Shell::reserve_tray_backend`]), then ONE named bounded installer
//! thread. Pending rigs, second instances, ended owners and non-Linux
//! never reserve, never spawn, never construct. Inside the thread the
//! order is fixed: the bounded owner acquisition that RETAINS the actual
//! [`NotifierTrayOwner`] lease (never an `Establishment::Primary`
//! sample; a post-establishment `StoreRefused` revokes nothing), the
//! hook-bearing [`LinuxController`] construction with the current
//! presentation, the guarded actions and the recovery/loss sinks,
//! publication through the delivery BEFORE the one-shot start, and the
//! start LAST. The live owner/quitting/root-terminal facts are re-gated
//! at every blocking boundary and at the main-thread effect commit. Any
//! failed or uncertain outcome spends the reservation: no respawn.
//!
//! # Owner loss is not quit
//!
//! The notifier terminal delivery's hook ([`owner_terminal_hook`],
//! bound before the notifier's workers start) stops new native work,
//! invalidates the close leaf terminally and requests the independent
//! `TrayStop` BEFORE the queued recovery and action effects — which
//! observe the terminal fact and no-op. It never calls the app's quit:
//! `OwnerGone` is distinct from `QuitRequested`, and the explicit quit
//! keeps its own `begin_quit` ordering and terminal cleanup.
//!
//! # Recovery before interception
//!
//! [`start_recovery`] installs the R4/R5 actor over the production
//! window and the main-thread dispatch BEFORE any native controller
//! runs, so recovery and the root exist before any future close
//! interception. The episode cap's fallback asks the app's existing quit
//! flow — a `QuitRequested` fact, never evidence of an exit. A
//! dispatched show or focus proves neither physical visibility nor
//! foreground focus (KSNI has no Wayland activation token); nothing here
//! claims otherwise.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Runtime};

use crate::app::{self, Shell};
use crate::lock::LockAvailability;
use crate::native_close::NativeCloseDeps;
use crate::notifier::runtime::TerminalHook;
use crate::tray::close_core::policy::runtime::{CloseCoordinator, CoordinatorStartRefusal};
use crate::tray::close_core::CloseCore;
use crate::tray::contract::{ActionSink, LossSink, Presentation, TrayAction};
use crate::tray::delivery::{HintSink, InstallError};
use crate::tray::policy::Ownership;
use crate::tray::recovery::{
    DispatchRefused, Job, JobDispatch, RecoveryActor, RecoveryHandle, StartRefusal, WindowOps,
};
use crate::tray::refresh_presenter::Emblem;

/// The installer's bounded owner-acquisition window, stamped once.
pub const TRAY_PRIMARY_WAIT: Duration = Duration::from_secs(10);

/// The bounded acquisition's spacing between its cancellable
/// observations.
pub const TRAY_ACQUIRE_STEP: Duration = Duration::from_millis(50);

/// Why the bridge's once-only registrations refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeUiError {
    /// The slot already holds a root.
    AlreadyPublished,
    /// The shell was already bound (C3's once-only bind).
    AlreadyBound,
}

impl std::fmt::Display for NativeUiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NativeUiError::AlreadyPublished => write!(f, "the native UI root was published twice"),
            NativeUiError::AlreadyBound => write!(f, "the shell was bound to the root twice"),
        }
    }
}

impl std::error::Error for NativeUiError {}

/// The external strong owner of the native UI root: a named slot held on
/// `run`'s own caller stack, outside Tauri's callback and manager
/// storage. It lends [`Weak`] root handles to every callback and sink
/// and never hands the strong root out — except the exit detach, which
/// is the strong owner coming home. Callbacks never capture the slot
/// itself either: through the slot's `OnceLock` that would still be a
/// strong runtime→slot→root path, so they capture the [`WeakSlot`] lend.
pub struct RootSlot<R: Runtime>(Arc<Mutex<Option<Arc<NativeUiRoot<R>>>>>);

/// The callbacks' weak slot handle: upgrades only while the owner frame
/// (and with it the strong slot) is alive.
#[derive(Clone)]
pub struct WeakSlot<R: Runtime>(Weak<Mutex<Option<Arc<NativeUiRoot<R>>>>>);

impl<R: Runtime> Clone for RootSlot<R> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<R: Runtime> RootSlot<R> {
    /// The empty slot, for the caller's stack.
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(None)))
    }

    /// Publishes the root exactly once (in `run`, after the app is
    /// built, before the shell is constructed).
    pub fn publish(&self, root: Arc<NativeUiRoot<R>>) -> Result<(), NativeUiError> {
        let mut cell = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if cell.is_some() {
            return Err(NativeUiError::AlreadyPublished);
        }
        *cell = Some(root);
        Ok(())
    }

    /// The weak root lend for callbacks and sinks: `None` before
    /// publication or after the exit detach.
    pub fn lend(&self) -> Option<Weak<NativeUiRoot<R>>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Arc::downgrade)
    }

    /// The caller-frame strong borrow for the installer's entry checks
    /// and the emblem's derivation; the installer thread itself captures
    /// only the weak lend.
    pub fn strong(&self) -> Option<Arc<NativeUiRoot<R>>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The weak slot handle for callbacks (the run closure, the exit
    /// arm): the ONLY shape of the slot anything outside this frame may
    /// hold. It upgrades only while this frame — and with it the strong
    /// slot — is alive, so runtime callback storage can never reach the
    /// root strongly.
    pub fn weaken(&self) -> WeakSlot<R> {
        WeakSlot(Arc::downgrade(&self.0))
    }

    /// The exit detach: the strong owner leaves Tauri's reachable graph
    /// entirely — nothing else ever held one, so this empties it.
    fn take(&self) -> Option<Arc<NativeUiRoot<R>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl<R: Runtime> Default for RootSlot<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: Runtime> WeakSlot<R> {
    /// The strong slot, while its owner frame is alive.
    fn upgrade(&self) -> Option<RootSlot<R>> {
        self.0.upgrade().map(RootSlot)
    }
}

/// The native UI root: the app handle it owns, the shell's weak binding,
/// the owner-terminal fact, the close admission leaf and the recovery
/// handle. Generic over the runtime so the owned fixtures drive the real
/// bridges over `tauri::test::MockRuntime` — never a desktop app.
pub struct NativeUiRoot<R: Runtime> {
    /// The ONE long-term app handle in the bridge; every other capture
    /// is weak or frame-bounded.
    app: AppHandle<R>,
    /// The shell, bound exactly once; only ever upgraded for a bounded
    /// synchronous operation, never retained.
    shell: OnceLock<Weak<Shell>>,
    /// The owner-terminal fact: the terminal delivery, the exit detach
    /// and the forced exit set it; nothing native starts or acts after.
    terminal: AtomicBool,
    /// The close admission leaf: the terminal producer drives it through
    /// the narrow WI-948 entry, every loss producer through the ordinary
    /// external route.
    close: Arc<CloseCore>,
    /// The recovery actor's handle, set once before any controller runs.
    recovery: OnceLock<RecoveryHandle>,
}

impl<R: Runtime> NativeUiRoot<R> {
    /// The unbound root over its app handle and close leaf.
    pub fn new(app: AppHandle<R>, close: Arc<CloseCore>) -> Arc<Self> {
        Arc::new(Self {
            app,
            shell: OnceLock::new(),
            terminal: AtomicBool::new(false),
            close,
            recovery: OnceLock::new(),
        })
    }

    /// C3's once-only bind: the shell, weakly. No strong Shell edge ever
    /// points from the root's storage into the shell's closures — the
    /// closures the shell itself carries capture the root weakly too.
    pub fn bind_shell(&self, shell: &Arc<Shell>) -> Result<(), NativeUiError> {
        self.shell
            .set(Arc::downgrade(shell))
            .map_err(|_| NativeUiError::AlreadyBound)
    }

    /// A bounded upgrade for a synchronous operation; never retained.
    pub fn shell(&self) -> Option<Arc<Shell>> {
        self.shell.get()?.upgrade()
    }

    /// The owner-terminal fact.
    pub fn is_terminal(&self) -> bool {
        self.terminal.load(Ordering::Acquire)
    }

    /// Marks the owner-terminal fact: no native work starts or acts
    /// after it.
    pub fn mark_terminal(&self) {
        self.terminal.store(true, Ordering::Release);
    }

    /// The close admission leaf, for the sink builders.
    pub fn close_leaf(&self) -> Arc<CloseCore> {
        Arc::clone(&self.close)
    }

    /// The one long-term app handle, for the adapters that ride the
    /// weak root and upgrade for one bounded operation. Never retained
    /// beyond the call.
    pub fn app_handle(&self) -> &AppHandle<R> {
        &self.app
    }

    /// The recovery handle, once started.
    pub fn recovery(&self) -> Option<RecoveryHandle> {
        self.recovery.get().cloned()
    }

    fn set_recovery(&self, handle: RecoveryHandle) -> Result<(), NativeUiError> {
        self.recovery
            .set(handle)
            .map_err(|_| NativeUiError::AlreadyBound)
    }

    /// Test-only binding of an ALREADY-STARTED real recovery actor's
    /// handle (the owned-fixture form of the production order, which
    /// binds via [`start_recovery`]): the coordinator adapter reads the
    /// REAL handle through the root. No production caller; the handle
    /// is the actor's own, never forged.
    #[cfg(test)]
    pub(crate) fn set_recovery_for_test(
        &self,
        handle: RecoveryHandle,
    ) -> Result<(), NativeUiError> {
        self.set_recovery(handle)
    }
}

/// The payloadless pulse notice over the weak root (C3): upgrade, emit
/// through the root's own handle, drop. No Shell borrow, no retained
/// handle.
pub fn emit_pulse_changed<R: Runtime>(root: &NativeUiRoot<R>) {
    app::emit_pulse_changed(&root.app);
}

/// The payloadless inbox notice over the weak root (C3).
pub fn emit_inbox_changed<R: Runtime>(root: &NativeUiRoot<R>) {
    app::emit_inbox_changed(&root.app);
}

/// The lock-change notice over the weak root (C3): the lock hook's
/// receiver upgrades for the one emit's duration.
pub fn emit_lock_changed<R: Runtime>(
    root: &NativeUiRoot<R>,
    state: &apprafter_desktop_ipc::LockState,
) {
    app::emit_lock_changed(&root.app, state);
}

/// The store-change notice over the weak root (C3).
pub fn emit_store_changed<R: Runtime>(root: &NativeUiRoot<R>) {
    app::emit_store_changed(&root.app);
}

/// The tray capability-change notice over the weak root (WI-926's
/// consumer seam, WI-949's wiring): the delivery fires the hint only on
/// an actual cached-capability change.
pub fn emit_tray_changed<R: Runtime>(root: &NativeUiRoot<R>) {
    app::emit_tray_changed(&root.app);
}

/// The delivery's hint sink over the weak root.
pub fn tray_hint_sink<R: Runtime>(root: &Arc<NativeUiRoot<R>>) -> HintSink {
    let root = Arc::downgrade(root);
    Arc::new(move || {
        if let Some(root) = root.upgrade() {
            emit_tray_changed(&root);
        }
    })
}

/// The one terminal teardown: owner-terminal admission first — no new
/// native work — then the terminal close entry, the independent
/// `TrayStop` and the recovery actor's terminal, before any queued
/// recovery or action effect gets to act (each observes the terminal
/// fact and no-ops). OwnerGone is NOT QuitRequested: this never calls
/// the app's quit.
fn stop_native_for_terminal<R: Runtime>(root: &NativeUiRoot<R>) {
    root.mark_terminal();
    root.close.invalidate_terminal_entry();
    if let Some(shell) = root.shell() {
        shell.tray_stop_request();
    }
    if let Some(recovery) = root.recovery() {
        recovery.terminal();
    }
}

/// The notifier terminal delivery's hook (WI-933/949), bound BEFORE the
/// notifier's workers start. Weak-root only: the delivery outliving the
/// slot finds the root gone and honestly does nothing.
pub fn owner_terminal_hook<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> TerminalHook {
    Arc::new(move || {
        if let Some(root) = root.upgrade() {
            stop_native_for_terminal(&root);
        }
    })
}

/// `RunEvent::Exit` (WI-949): takes the strong owner back out of Tauri's
/// reachable graph and runs the one terminal teardown BEFORE the shell's
/// own disposal, which the caller runs next. The handle is the callbacks'
/// weak slot lend — it upgrades only while `run`'s frame (and with it the
/// strong slot) is alive, so a cancelled `ExitRequested` or an already-
/// returned loop finds it gone and honestly does nothing.
pub fn on_exit<R: Runtime>(slot: &WeakSlot<R>) {
    let Some(slot) = slot.upgrade() else {
        return;
    };
    if let Some(root) = slot.take() {
        stop_native_for_terminal(&root);
    }
}

/// One main-thread job: a bounded effect attempt, never a wait.
pub type MainThreadJob = Box<dyn FnOnce() + Send>;

/// The main-thread dispatch: enqueue one job or refuse. Running the job
/// is the event loop's; a refused enqueue loses the one-shot user intent
/// honestly — no invented retry. The production seam captures only the
/// WEAK root (the packet's capture rule: no long-term AppHandle clone
/// outside the root itself), so the v3 draft's `tauri::Result` answer is
/// superseded by this honest typed refusal.
pub type MainThreadDispatch =
    Arc<dyn Fn(MainThreadJob) -> Result<(), MainDispatchRefused> + Send + Sync>;

/// Why a dispatch refused: the root (with the only app handle) was gone
/// before the job could be enqueued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainDispatchRefused;

/// The production dispatch over the weak root: upgrade for the one
/// bounded enqueue, drop.
pub fn main_thread_dispatch<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> MainThreadDispatch {
    Arc::new(move |job| match root.upgrade() {
        Some(root) => root
            .app
            .run_on_main_thread(job)
            .map_err(|_| MainDispatchRefused),
        None => Err(MainDispatchRefused),
    })
}

/// The tray menu's action sink (v3 §4): one job per action, dispatched
/// and never waited for — blocking would freeze the menu. Guards at
/// dispatch: a dead or terminal root no-ops. Guards at commit (the job
/// body, on the main thread): the CURRENT root terminal, shell liveness
/// and quitting facts, and for Lock the machine's CURRENT availability —
/// stale native callbacks no-op, and nothing here unlocks a held key or
/// touches an idle deadline.
pub fn tray_action_sink<R: Runtime>(
    root: Weak<NativeUiRoot<R>>,
    dispatch: MainThreadDispatch,
) -> ActionSink {
    Arc::new(move |action| {
        let Some(root) = root.upgrade() else {
            tracing::warn!("tray action {action:?} arrived after the root went: dropped");
            return;
        };
        if root.is_terminal() {
            return;
        }
        let job = match action {
            TrayAction::Open => open_job(Arc::downgrade(&root)),
            TrayAction::Lock => lock_job(Arc::downgrade(&root)),
            TrayAction::Quit => quit_job(Arc::downgrade(&root)),
        };
        drop(root);
        if let Err(e) = dispatch(job) {
            tracing::warn!("tray action {action:?} not dispatched: {e:?}");
        }
    })
}

/// Open: the existing reveal path (unminimize, show, focus, the
/// visibility facts published). The dispatched show proves neither
/// physical visibility nor foreground focus; nothing claims it.
fn open_job<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> MainThreadJob {
    Box::new(move || {
        let Some(root) = root.upgrade() else {
            return;
        };
        if root.is_terminal() {
            return;
        }
        crate::window::show_and_focus(&root.app);
    })
}

/// Lock: the machine's CURRENT availability sampled at the commit, then
/// the existing `lock_now` — or the honest refusal word.
fn lock_job<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> MainThreadJob {
    Box::new(move || {
        let Some(root) = root.upgrade() else {
            return;
        };
        if root.is_terminal() {
            return;
        }
        let Some(shell) = root.shell() else {
            return;
        };
        if shell.quitting() {
            return;
        }
        match shell.manual_lock_availability() {
            LockAvailability::Eligible => {
                shell.lock_now();
            }
            other => tracing::warn!("tray lock refused: {}", lock_dispatch_word(other)),
        }
    })
}

/// The honest fixed word for a refused manual lock.
fn lock_dispatch_word(availability: LockAvailability) -> &'static str {
    match availability {
        LockAvailability::Eligible => "eligible",
        LockAvailability::AlreadyLocked => "already locked",
        LockAvailability::Disabled => "lock is off in settings",
        LockAvailability::AuthenticationUnavailable => "authentication unavailable",
    }
}

/// Quit: the existing quit flow — `begin_quit`'s once-guard absorbs
/// repeats; nothing here invents a second authority. A QUEUED Quit that
/// only reaches the main thread after the owner-terminal fact observes
/// that fact and no-ops: begin_quit's once-guard controls a REPEAT quit,
/// never a native action's admission — OwnerGone must not become
/// QuitRequested through a stale tray callback.
fn quit_job<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> MainThreadJob {
    Box::new(move || {
        let Some(root) = root.upgrade() else {
            return;
        };
        if root.is_terminal() {
            return;
        }
        let Some(shell) = root.shell() else {
            return;
        };
        app::quit(&root.app, &shell);
    })
}

/// Why the recovery actor refused to start or bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryStartRefusal {
    /// An actor is already running.
    AlreadyStarted,
    /// Its thread could not be spawned.
    SpawnFailed,
    /// The root already carries a recovery handle.
    AlreadyBound,
}

/// The production window asks over the weak root (R5): the root's own
/// handle is the only one; a gone root fails and counts hidden, a
/// missing window fails and counts hidden, a failed visibility query
/// counts hidden, and the minimized query trusts only the managed
/// [`crate::window_visibility::Support`] answer — visible-with-
/// unsupported-query stays explicitly uncertain.
struct MainWindowOps<R: Runtime> {
    root: Weak<NativeUiRoot<R>>,
}

impl<R: Runtime> MainWindowOps<R> {
    /// The upgraded root for one bounded ask; `None` when gone.
    fn root(&self) -> Option<NativeUiRootRef<R>> {
        self.root.upgrade()
    }
}

type NativeUiRootRef<R> = std::sync::Arc<NativeUiRoot<R>>;

impl<R: Runtime> WindowOps for MainWindowOps<R> {
    fn unminimize(&self) -> Result<(), String> {
        let Some(root) = self.root() else {
            return Err("the native UI root is gone".into());
        };
        match root.app.get_webview_window(crate::window::MAIN) {
            Some(window) => window.unminimize().map_err(|e| e.to_string()),
            None => Err("the main window is gone".into()),
        }
    }

    fn reveal(&self) -> Result<(), String> {
        let Some(root) = self.root() else {
            return Err("the native UI root is gone".into());
        };
        match root.app.get_webview_window(crate::window::MAIN) {
            Some(window) => crate::window::reveal(&window).map_err(|e| e.to_string()),
            None => Err("the main window is gone".into()),
        }
    }

    fn visible(&self) -> bool {
        self.root()
            .and_then(|root| root.app.get_webview_window(crate::window::MAIN))
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false)
    }

    fn minimized_supported(&self) -> bool {
        self.root()
            .map(|root| {
                root.app
                    .state::<crate::window_visibility::Support>()
                    .minimized_supported()
            })
            .unwrap_or(false)
    }

    fn minimized(&self) -> bool {
        self.root()
            .and_then(|root| root.app.get_webview_window(crate::window::MAIN))
            .and_then(|window| window.is_minimized().ok())
            .unwrap_or(false)
    }
}

/// The production dispatch seam for recovery jobs: the main-thread
/// dispatch's typed refusal, gated by the root's owner-terminal fact —
/// after the owner's terminal, no NEW native work is dispatched even
/// from a still-draining recovery actor.
struct RecoveryDispatch<R: Runtime> {
    root: Weak<NativeUiRoot<R>>,
    dispatch: MainThreadDispatch,
}

impl<R: Runtime> JobDispatch for RecoveryDispatch<R> {
    fn dispatch(&self, job: Job) -> Result<(), DispatchRefused> {
        if self.root.upgrade().is_some_and(|root| root.is_terminal()) {
            return Err(DispatchRefused);
        }
        (self.dispatch)(job).map_err(|_| DispatchRefused)
    }
}

/// Starts the recovery actor over the production window and dispatch —
/// WI-949's order: BEFORE any native controller runs, so recovery and
/// the root exist before any future close interception. The cap's quit
/// request rides the app's existing quit flow. Called once from `run`.
pub fn start_recovery<R: Runtime>(root: &Arc<NativeUiRoot<R>>) -> Result<(), RecoveryStartRefusal> {
    if root.recovery().is_some() {
        return Err(RecoveryStartRefusal::AlreadyBound);
    }
    let ops: Arc<dyn WindowOps> = Arc::new(MainWindowOps {
        root: Arc::downgrade(root),
    });
    let dispatch = Arc::new(RecoveryDispatch {
        root: Arc::downgrade(root),
        dispatch: main_thread_dispatch(Arc::downgrade(root)),
    });
    let quit: Arc<dyn Fn() + Send + Sync> = {
        let root = Arc::downgrade(root);
        Arc::new(move || {
            let Some(root) = root.upgrade() else {
                return;
            };
            if root.is_terminal() {
                return;
            }
            let Some(shell) = root.shell() else {
                return;
            };
            if shell.quitting() {
                return;
            }
            tracing::warn!("the tray recovery episode reached its cap; asking the app to quit");
            app::quit(&root.app, &shell);
        })
    };
    let handle = RecoveryActor::start(
        ops,
        dispatch,
        quit,
        Arc::new(Instant::now),
        Arc::new(Condvar::new()),
    )
    .map_err(|refusal| match refusal {
        StartRefusal::AlreadyStarted => RecoveryStartRefusal::AlreadyStarted,
        StartRefusal::SpawnFailed => RecoveryStartRefusal::SpawnFailed,
    })?;
    root.set_recovery(handle)
        .map_err(|_| RecoveryStartRefusal::AlreadyBound)
}

/// The validated tray icon bytes from the app's default window icon:
/// missing or invalid is an honest refusal — never a fabricated emblem.
pub struct TrayIcon {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl TrayIcon {
    /// The delivery's validated emblem.
    fn emblem(&self) -> Result<Emblem, crate::tray::icon::IconError> {
        Emblem::new(self.width, self.height, self.rgba.clone())
    }

    /// The presentation's borrowed base image.
    fn base(&self) -> Result<crate::tray::icon::BaseImage<'_>, crate::tray::icon::IconError> {
        crate::tray::icon::BaseImage::new(self.width, self.height, &self.rgba)
    }
}

/// Derives the tray icon from the app's default window icon.
pub fn tray_icon_from_app<R: Runtime>(app: &AppHandle<R>) -> Option<TrayIcon> {
    let icon = app.default_window_icon()?;
    Some(TrayIcon {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.rgba().to_vec(),
    })
}

/// What the hook-bearing controller construction receives and answers:
/// the seam publisher's one abstraction so the owned fixtures can drive
/// the real order — publication before start — with a recording
/// controller, while production builds the platform's real controller
/// (the KSNI [`LinuxController`] on Linux, the Tauri
/// [`TauriTrayController`] on macOS and Windows).
pub(crate) trait BackendController: Send + Sync {
    /// The seam the delivery publishes; the Arc comes home by value so
    /// the trait stays dyn compatible.
    fn seam(self: Arc<Self>) -> Arc<dyn crate::tray::policy_seam::NativeSeam>;
    /// The explicit one-shot activation.
    fn start_oneshot(&self) -> Result<(), &'static str>;
}

#[cfg(target_os = "linux")]
impl BackendController for crate::tray::linux::LinuxController {
    fn seam(self: Arc<Self>) -> Arc<dyn crate::tray::policy_seam::NativeSeam> {
        let seam: Arc<dyn crate::tray::policy_seam::NativeSeam> = self;
        seam
    }

    fn start_oneshot(&self) -> Result<(), &'static str> {
        crate::tray::linux::LinuxController::start(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl BackendController for crate::tray::tauri::TauriTrayController {
    fn seam(self: Arc<Self>) -> Arc<dyn crate::tray::policy_seam::NativeSeam> {
        let seam: Arc<dyn crate::tray::policy_seam::NativeSeam> = self;
        seam
    }

    fn start_oneshot(&self) -> Result<(), &'static str> {
        crate::tray::tauri::TauriTrayController::start_oneshot(self)
    }
}

/// Why the tray backend did not install (WI-949): every variant is the
/// honest whole truth of ONE spent Shell-lifetime attempt. No respawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayBackendRefusal {
    /// The quit had begun; nothing native starts after it.
    Quitting,
    /// Another attempt holds the one Shell-lifetime reservation.
    ReservationLost,
    /// The root slot was empty, or the shell was gone.
    RootUnavailable,
    /// The root's owner-terminal fact stands; no native work follows it.
    RootTerminal,
    /// The bounded acquisition saw only `Pending` before its deadline.
    OwnerPending,
    /// The typed busy lock: another instance owns the notifier.
    OwnerSecondInstance,
    /// The owner ended (quit or scheduler failure): terminal.
    OwnerEnded,
    /// The app's default window icon could not become a valid emblem.
    EmblemUnavailable,
    /// The delivery refused the one-time install (terminal or occupied).
    Install(InstallError),
    /// The one-shot controller start refused; the start stays spent.
    Start(&'static str),
    /// The one installer thread could not be spawned; the reservation
    /// stays spent.
    InstallThread,
}

/// The owner acquisition's typed stops beyond the runtime's own
/// refusals: the boundary gates (a dead root or shell, the root
/// terminal, a quitting app) cancel the bounded wait under their own
/// honest name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AcquireStop {
    /// No exclusive fact yet: keep trying until the deadline.
    Pending,
    /// The typed busy lock: immediate.
    SecondInstance,
    /// The owner ended: immediate.
    Ended,
    /// A boundary gate observed the attempt cancelled.
    Cancelled,
}

/// The bounded acquisition's honest outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AcquireOutcome {
    /// A terminal fact answered immediately.
    Stopped(AcquireStop),
    /// Only `Pending` answers before the deadline.
    Deadline,
}

/// The bounded owner acquisition (v3 U2, lease-shaped): every `Ok` is an
/// OWNED retained lease at that instant; `Pending` keeps trying with
/// bounded cancellable observations until the deadline; the terminal
/// facts answer immediately. No repeated installer threads exist to
/// race it — one reservation, one thread. Generalized cross-OS in
/// WI-954: the close-flow binder is the second (and only other) user.
pub(crate) fn await_owner(
    mut acquire: impl FnMut() -> Result<crate::notifier::runtime::NotifierTrayOwner, AcquireStop>,
    deadline: Instant,
    step: Duration,
    mut sleep: impl FnMut(Duration),
    now: impl Fn() -> Instant,
) -> Result<crate::notifier::runtime::NotifierTrayOwner, AcquireOutcome> {
    loop {
        match acquire() {
            Ok(owner) => return Ok(owner),
            Err(AcquireStop::Pending) => {
                if now() >= deadline {
                    return Err(AcquireOutcome::Deadline);
                }
                sleep(step);
            }
            Err(stop) => return Err(AcquireOutcome::Stopped(stop)),
        }
    }
}

/// One Shell-lifetime install attempt in the fixed order, over injected
/// waits and controller construction for the owned fixtures: (2) the
/// bounded owner acquisition that RETAINS the actual lease; (3) the
/// hook-bearing controller with the current presentation, the guarded
/// actions and the recovery/loss sinks; (4) publication through the
/// delivery BEFORE the start; (5) the one-shot start LAST. The boundary
/// facts are re-gated before the wait, after it and at the effect
/// commit; the lease drops in this frame whatever the outcome.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn install_once<R: Runtime>(
    root: Weak<NativeUiRoot<R>>,
    shell: Weak<Shell>,
    deadline: Instant,
    step: Duration,
    sleep: &mut impl FnMut(Duration),
    now: &impl Fn() -> Instant,
    icon: TrayIcon,
    factory: &dyn Fn(
        Option<Presentation>,
        ActionSink,
        Option<LossSink>,
        Option<LossSink>,
    ) -> Arc<dyn BackendController>,
) -> Result<(), TrayBackendRefusal> {
    // Boundary: the root and the shell must both be alive.
    let Some(root) = root.upgrade() else {
        return Err(TrayBackendRefusal::RootUnavailable);
    };
    let Some(shell) = shell.upgrade() else {
        return Err(TrayBackendRefusal::RootUnavailable);
    };
    if root.is_terminal() {
        return Err(TrayBackendRefusal::RootTerminal);
    }
    if shell.quitting() {
        return Err(TrayBackendRefusal::Quitting);
    }
    let Some(recovery) = root.recovery() else {
        return Err(TrayBackendRefusal::RootUnavailable);
    };
    // (2) The bounded acquisition over the runtime's own lease.
    let notifier = Arc::clone(&shell.notifier);
    let gate_root = Arc::downgrade(&root);
    let gate_shell = Arc::downgrade(&shell);
    let owner = await_owner(
        move || {
            let (Some(root), Some(shell)) = (gate_root.upgrade(), gate_shell.upgrade()) else {
                return Err(AcquireStop::Cancelled);
            };
            if root.is_terminal() {
                return Err(AcquireStop::Cancelled);
            }
            if shell.quitting() {
                return Err(AcquireStop::Cancelled);
            }
            use crate::notifier::runtime::OwnerUnavailable;
            match notifier.tray_owner() {
                Ok(owner) => Ok(owner),
                Err(OwnerUnavailable::Pending) => Err(AcquireStop::Pending),
                Err(OwnerUnavailable::SecondInstance) => Err(AcquireStop::SecondInstance),
                Err(OwnerUnavailable::Ended) => Err(AcquireStop::Ended),
            }
        },
        deadline,
        step,
        sleep,
        now,
    )
    .map_err(|outcome| match outcome {
        AcquireOutcome::Stopped(AcquireStop::SecondInstance) => {
            TrayBackendRefusal::OwnerSecondInstance
        }
        AcquireOutcome::Stopped(AcquireStop::Ended) => TrayBackendRefusal::OwnerEnded,
        AcquireOutcome::Stopped(AcquireStop::Cancelled) => {
            if root.is_terminal() {
                TrayBackendRefusal::RootTerminal
            } else if shell.quitting() {
                TrayBackendRefusal::Quitting
            } else {
                TrayBackendRefusal::RootUnavailable
            }
        }
        AcquireOutcome::Stopped(AcquireStop::Pending) | AcquireOutcome::Deadline => {
            TrayBackendRefusal::OwnerPending
        }
    })?;
    // Boundary after the blocking wait.
    if root.is_terminal() {
        drop(owner);
        return Err(TrayBackendRefusal::RootTerminal);
    }
    if shell.quitting() {
        drop(owner);
        return Err(TrayBackendRefusal::Quitting);
    }
    // (3) The hook-bearing controller: the current presentation, the
    // guarded actions, the recovery reveal and the external loss sinks —
    // each carries only the weak root and the close leaf.
    let base = icon
        .base()
        .map_err(|_| TrayBackendRefusal::EmblemUnavailable)?;
    let presentation = shell.tray_presentation(&base);
    let _ = base;
    let action_sink = tray_action_sink(
        Arc::downgrade(&root),
        main_thread_dispatch(Arc::downgrade(&root)),
    );
    let reveal = crate::tray::native::reveal_sink(&recovery);
    let external = crate::tray::native::external_loss_sink(root.close_leaf(), &recovery);
    let controller = factory(presentation, action_sink, Some(reveal), Some(external));
    // (4) Publication BEFORE the start: the shell's independent
    // `TrayStop` stops the installed seam even mid-start, and a quit
    // racing here hits the delivery's terminal hook first.
    let emblem = icon
        .emblem()
        .map_err(|_| TrayBackendRefusal::EmblemUnavailable)?;
    let seam = Arc::clone(&controller).seam();
    shell
        .tray_handle()
        .install(&seam, emblem, &tray_hint_sink(&root))
        .map_err(TrayBackendRefusal::Install)?;
    // Boundary at the effect commit: a terminal owner or a quit never
    // starts the controller — the delivery's own stop has already fired.
    if root.is_terminal() {
        return Err(TrayBackendRefusal::RootTerminal);
    }
    if shell.quitting() {
        return Err(TrayBackendRefusal::Quitting);
    }
    // (5) The one-shot start, LAST.
    controller
        .start_oneshot()
        .map_err(TrayBackendRefusal::Start)?;
    // The lease drops here, outside every guard.
    Ok(())
}

/// The explicit production Linux setup's one native entry (WI-949):
/// exactly one Shell-lifetime reservation, then ONE named bounded
/// installer thread; its honest refusal is logged, never retried.
/// Pending rigs, second instances, ended owners and non-Linux never
/// reach a factory — and this entry is never called from anywhere but
/// `run`'s Linux setup.
#[cfg(target_os = "linux")]
pub fn install_native_backend<R: Runtime>(
    slot: &RootSlot<R>,
    shell: &Arc<Shell>,
) -> Result<(), TrayBackendRefusal> {
    if shell.quitting() {
        return Err(TrayBackendRefusal::Quitting);
    }
    // The FIRST thing, before any factory: the one Shell-lifetime
    // reservation. Concurrent and repeated callers lose here and never
    // spawn, never acquire, never construct.
    if !shell.reserve_tray_backend() {
        return Err(TrayBackendRefusal::ReservationLost);
    }
    let Some(root) = slot.lend() else {
        return Err(TrayBackendRefusal::RootUnavailable);
    };
    if root.upgrade().is_some_and(|root| root.is_terminal()) {
        return Err(TrayBackendRefusal::RootTerminal);
    }
    let Some(icon) = slot.strong().and_then(|root| tray_icon_from_app(&root.app)) else {
        return Err(TrayBackendRefusal::EmblemUnavailable);
    };
    let shell = Arc::downgrade(shell);
    let deadline = Instant::now() + TRAY_PRIMARY_WAIT;
    let factory = |presentation: Option<Presentation>,
                   sink: ActionSink,
                   reveal: Option<LossSink>,
                   external: Option<LossSink>|
     -> Arc<dyn BackendController> {
        let controller: Arc<dyn BackendController> =
            crate::tray::linux::LinuxController::new_with_external_loss(
                Ownership::Primary,
                presentation,
                sink,
                reveal,
                external,
            );
        controller
    };
    thread::Builder::new()
        .name("tray-install".into())
        .spawn(move || {
            let outcome = match root.upgrade() {
                Some(root) => install_once(
                    Arc::downgrade(&root),
                    shell,
                    deadline,
                    TRAY_ACQUIRE_STEP,
                    &mut |step| thread::sleep(step),
                    &Instant::now,
                    icon,
                    &factory,
                ),
                None => Err(TrayBackendRefusal::RootUnavailable),
            };
            if let Err(refusal) = outcome {
                tracing::warn!(?refusal, "the tray backend did not install this start");
            }
        })
        .map_err(|_| TrayBackendRefusal::InstallThread)?;
    Ok(())
}

/// The explicit production macOS/Windows setup's one native entry
/// (WI-982, ADR 0073): the Linux installer's exact shape — one
/// Shell-lifetime reservation, the bounded owner acquisition through
/// the same runtime route, then ONE named bounded installer thread that
/// constructs the [`crate::tray::tauri::TauriTrayController`] over the
/// retained primary lease, publishes its seam through the delivery and
/// one-shot-starts it. Its honest refusal is logged, never retried.
/// Pending rigs, second instances, ended owners, Linux and any other
/// platform never reach a factory — and this entry is never called from
/// anywhere but `run`'s own setup.
///
/// The factory keeps the runtime handle out of the reservation: the
/// [`crate::tray::tauri::TauriNative`] executor takes the one
/// `AppHandle` clone the Tauri tray constructors demand (the
/// controller module's doc states the deviation) and the guarded
/// action sink this bridge already owns.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn install_native_backend<R: Runtime>(
    slot: &RootSlot<R>,
    shell: &Arc<Shell>,
) -> Result<(), TrayBackendRefusal> {
    if shell.quitting() {
        return Err(TrayBackendRefusal::Quitting);
    }
    // The FIRST thing, before any factory: the one Shell-lifetime
    // reservation. Concurrent and repeated callers lose here and never
    // spawn, never acquire, never construct.
    if !shell.reserve_tray_backend() {
        return Err(TrayBackendRefusal::ReservationLost);
    }
    let Some(root) = slot.lend() else {
        return Err(TrayBackendRefusal::RootUnavailable);
    };
    if root.upgrade().is_some_and(|root| root.is_terminal()) {
        return Err(TrayBackendRefusal::RootTerminal);
    }
    let Some(icon) = slot.strong().and_then(|root| tray_icon_from_app(&root.app)) else {
        return Err(TrayBackendRefusal::EmblemUnavailable);
    };
    let shell = Arc::downgrade(shell);
    let deadline = Instant::now() + TRAY_PRIMARY_WAIT;
    let factory = |presentation: Option<Presentation>,
                   sink: ActionSink,
                   reveal: Option<LossSink>,
                   external: Option<LossSink>,
                   app: AppHandle<R>|
     -> Arc<dyn BackendController> {
        let executor = crate::tray::tauri::native::TauriNative::new(app, sink);
        crate::tray::tauri::TauriTrayController::new_with_external_loss(
            executor,
            Ownership::Primary,
            presentation,
            reveal,
            external,
        )
    };
    thread::Builder::new()
        .name("tray-install".into())
        .spawn(move || {
            let outcome = match root.upgrade() {
                Some(root) => install_once(
                    Arc::downgrade(&root),
                    shell,
                    deadline,
                    TRAY_ACQUIRE_STEP,
                    &mut |step| thread::sleep(step),
                    &Instant::now,
                    icon,
                    &|presentation, sink, reveal, external| {
                        factory(presentation, sink, reveal, external, root.app.clone())
                    },
                ),
                None => Err(TrayBackendRefusal::RootUnavailable),
            };
            if let Err(refusal) = outcome {
                tracing::warn!(?refusal, "the tray backend did not install this start");
            }
        })
        .map_err(|_| TrayBackendRefusal::InstallThread)?;
    Ok(())
}

/// Why the close coordinator did not bind and start (WI-954): every
/// variant is the honest whole truth of ONE spent Shell-lifetime
/// attempt. No respawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseFlowRefusal {
    /// The quit had begun; nothing native starts after it.
    Quitting,
    /// Another attempt holds the one Shell-lifetime reservation.
    ReservationLost,
    /// The root or the shell was gone from the weak handles.
    RootUnavailable,
    /// The root's owner-terminal fact stands; no native work follows it.
    RootTerminal,
    /// No recovery actor was installed before the binder ran: the
    /// production order (`run` starts recovery first) is violated.
    /// Fail closed, never construct half-wired.
    RecoveryMissing,
    /// The bounded acquisition saw only `Pending` before its deadline.
    OwnerPending,
    /// The typed busy lock: another instance owns the notifier.
    OwnerSecondInstance,
    /// The owner ended (quit or scheduler failure): terminal.
    OwnerEnded,
    /// The one binder thread could not be spawned; the reservation
    /// stays spent.
    BindThread,
    /// The one-shot coordinator start refused (terminal leaf or the
    /// spawn failed); the cold failed binding stays, its handlers
    /// answer truthfully.
    Start(CoordinatorStartRefusal),
}

/// The explicit production close-flow activation (WI-954): the one
/// Shell-lifetime reservation, then ONE named bounded binder thread
/// that waits for the ACTUAL primary owner lease, moves it into the
/// production adapter ([`NativeCloseDeps::with_owner`]), builds the
/// coordinator over the shell's ONE shared close leaf, binds it at the
/// real binding seam and one-shot-starts the serialized executor —
/// always after the notifier/owner and the recovery actor exist. The
/// reservation is spent by ANY outcome; a typed refusal is logged and
/// the app runs without close-to-tray (closes then quit through the
/// existing drained flow). No respawn, no second leaf, no strong
/// root/AppHandle cycle: the thread holds weak handles only.
pub(crate) fn start_close_flow<R: Runtime>(
    slot: &RootSlot<R>,
    shell: &Arc<Shell>,
) -> Result<(), CloseFlowRefusal> {
    if shell.quitting() {
        return Err(CloseFlowRefusal::Quitting);
    }
    if !shell.reserve_close_flow() {
        return Err(CloseFlowRefusal::ReservationLost);
    }
    let Some(lend) = slot.lend() else {
        return Err(CloseFlowRefusal::RootUnavailable);
    };
    let deadline = Instant::now() + TRAY_PRIMARY_WAIT;
    let shell = Arc::downgrade(shell);
    thread::Builder::new()
        .name("close-flow-bind".into())
        .spawn(move || {
            let outcome = match lend.upgrade() {
                Some(root) => bind_close_flow_once(
                    Arc::downgrade(&root),
                    shell,
                    deadline,
                    TRAY_ACQUIRE_STEP,
                    &mut |step| thread::sleep(step),
                    &Instant::now,
                ),
                None => Err(CloseFlowRefusal::RootUnavailable),
            };
            if let Err(refusal) = outcome {
                tracing::warn!(?refusal, "the close coordinator did not bind this start");
            }
        })
        .map(|_| ())
        .map_err(|_| CloseFlowRefusal::BindThread)
}

/// One Shell-lifetime bind attempt in the fixed order, over injected
/// waits so the owned fixtures drive it deterministically: (1) the
/// boundary gates; (2) the recovery handle must already exist (fail
/// closed — never construct half-wired); (3) the bounded acquisition
/// of an actual Primary lease (the adapter RETAINS the lease at
/// construction, so a Pending sample would be `None` forever and every
/// close would quit); (4) the re-gates after the blocking wait; (5)
/// construct over THE shared leaf, bind at the real seam (the
/// `shares_core` assertion), one-shot start — bind BEFORE start, so a
/// quit racing between the two finds a bound coordinator whose start
/// then refuses on the terminal leaf (the runtime's serialized gate),
/// never an unbound quit request.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bind_close_flow_once<R: Runtime>(
    root: Weak<NativeUiRoot<R>>,
    shell: Weak<Shell>,
    deadline: Instant,
    step: Duration,
    sleep: &mut impl FnMut(Duration),
    now: &impl Fn() -> Instant,
) -> Result<(), CloseFlowRefusal> {
    let Some(root) = root.upgrade() else {
        return Err(CloseFlowRefusal::RootUnavailable);
    };
    let Some(shell) = shell.upgrade() else {
        return Err(CloseFlowRefusal::RootUnavailable);
    };
    if root.is_terminal() {
        return Err(CloseFlowRefusal::RootTerminal);
    }
    if shell.quitting() {
        return Err(CloseFlowRefusal::Quitting);
    }
    if root.recovery().is_none() {
        return Err(CloseFlowRefusal::RecoveryMissing);
    }
    let notifier = Arc::clone(&shell.notifier);
    let gate_root = Arc::downgrade(&root);
    let gate_shell = Arc::downgrade(&shell);
    let owner = await_owner(
        move || {
            let (Some(root), Some(shell)) = (gate_root.upgrade(), gate_shell.upgrade()) else {
                return Err(AcquireStop::Cancelled);
            };
            if root.is_terminal() {
                return Err(AcquireStop::Cancelled);
            }
            if shell.quitting() {
                return Err(AcquireStop::Cancelled);
            }
            use crate::notifier::runtime::OwnerUnavailable;
            match notifier.tray_owner() {
                Ok(owner) => Ok(owner),
                Err(OwnerUnavailable::Pending) => Err(AcquireStop::Pending),
                Err(OwnerUnavailable::SecondInstance) => Err(AcquireStop::SecondInstance),
                Err(OwnerUnavailable::Ended) => Err(AcquireStop::Ended),
            }
        },
        deadline,
        step,
        sleep,
        now,
    )
    .map_err(|outcome| match outcome {
        AcquireOutcome::Stopped(AcquireStop::SecondInstance) => {
            CloseFlowRefusal::OwnerSecondInstance
        }
        AcquireOutcome::Stopped(AcquireStop::Ended) => CloseFlowRefusal::OwnerEnded,
        AcquireOutcome::Stopped(AcquireStop::Cancelled) => {
            if root.is_terminal() {
                CloseFlowRefusal::RootTerminal
            } else if shell.quitting() {
                CloseFlowRefusal::Quitting
            } else {
                CloseFlowRefusal::RootUnavailable
            }
        }
        AcquireOutcome::Stopped(AcquireStop::Pending) | AcquireOutcome::Deadline => {
            CloseFlowRefusal::OwnerPending
        }
    })?;
    if root.is_terminal() {
        return Err(CloseFlowRefusal::RootTerminal);
    }
    if shell.quitting() {
        return Err(CloseFlowRefusal::Quitting);
    }
    let deps = NativeCloseDeps::with_owner(&root, owner);
    let coordinator =
        CloseCoordinator::new(root.close_leaf(), Arc::new(deps), Arc::new(Instant::now));
    shell.bind_close_coordinator(Some(Arc::clone(&coordinator)));
    coordinator.start().map_err(CloseFlowRefusal::Start)
}

#[cfg(test)]
#[path = "native_ui_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "close_activation_tests.rs"]
mod close_activation_tests;
