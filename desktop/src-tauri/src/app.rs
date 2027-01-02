// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Tauri layer: the [`Shell`] every command works on, the one lock gate, the page-load
//! hook, and the process lifecycle (tickers, quit).
//!
//! # The lock gate
//!
//! [`builder`] wraps the generated invoke handler: before any command runs, the wrapper asks
//! [`LockMachine::guard`] — an atomic read, never a wait — and refuses with
//! `apprafter::desktop::locked`. It is the only place the lock is enforced, so no command can
//! forget it. Plugin commands (`plugin:*`) never reach an app's invoke handler in Tauri 2;
//! the capability therefore grants no plugin command beyond `core:event:allow-listen` and
//! `core:event:allow-unlisten`, which carry no data out.
//!
//! # Where the shell comes from
//!
//! The settings live in the app's config directory, which only the built app resolves (it
//! follows the identifier and the data-directory override). So the app is built first with a
//! [`ShellCell`], and [`install`] puts the shell in it and in the app's state before the
//! event loop starts — before any window, so before any command. The gate reads the cell
//! without a lock.
//!
//! # Quitting
//!
//! Every way out the app sees coming — the `quit` command, the last window closing, the macOS
//! app menu's Quit ([`crate::menu`]), a quit signal ([`crate::signals`]), an exit request
//! from the OS — goes through [`quit`]: [`Shell::begin_quit`] closes the operation manager
//! (nothing new starts) and the lock machine (no unlock prompt opens), closes every open
//! prompt, and drops every plan; then a `quit` thread cancels the running operations, waits up
//! to [`STOP_BOUND`] for them to stop, and exits. The run loop's exit request is refused until
//! that thread is done ([`on_exit_requested`]). While it waits, the window stays, and the page
//! says that it is stopping them (`quitting`, with how many and that bound).
//!
//! Some exits the OS starts never ask: macOS ends an app with `terminate:` (the Dock's Quit, a
//! logout, a shutdown), Windows ends a session's apps with `WM_ENDSESSION`, and the event loop
//! exits with no exit request. [`Shell::on_exit`] runs the same quit there, with a wait of
//! [`FORCED_STOP_BOUND`] on the main thread: the process ends as it returns. A process killed
//! outright (`SIGKILL`, the Task Manager) runs nothing at all.
//!
//! # The OS session watch
//!
//! [`Shell::watch_session`] keeps the OS's lock and sleep signals (`apprafter_os_auth::watch`):
//! each one locks the app when `lockOnSleep` says so ([`LockMachine::os_session`]), on the
//! watch's own thread. The shell keeps the watch until a quit drops it, once the quit has waited
//! for the running operations ([`quit`]'s thread, or [`Shell::on_exit`]). Dropping it waits for
//! a callback in progress, and a callback takes the lock machine's lock and the operation
//! manager's: so it is dropped holding nothing, not even the shell's own hold on it.
//!
//! What the OS reports to the app (`AppInfo.sessionEvents`: the session's locks, sleeps, both or
//! neither) is known once the watch is set up, which can take a moment (on Linux it connects to
//! two buses). A thread asks the watch every [`SESSION_READY_POLL`] until it says, never
//! blocking the main thread; `app_info` (on the blocking pool) waits for that answer for up to
//! [`SESSION_READY_WITHIN`] from the watch's start rather than answer early, so the page's first
//! `app_info` normally has it and no event is needed. A watch that says later is still asked,
//! every [`SESSION_LATE_POLL`], and counts once it has said: a later `app_info` reports it.
//!
//! # A protected store (D.4a T74)
//!
//! The shell's context carries [`DesktopVaultAccess`]: on a protected store the app is unlocked
//! exactly while it holds the store's key. The lock hook drops the key on every lock, and so
//! does a quit. [`Shell::recheck`] re-reads `store.yaml` on every `app_info` and unlock, on
//! window focus, before `lock_info` and doctor, when a read finds no key, and when the idle
//! tick sees the file change ([`Shell::recheck_if_changed`]), and follows it: protected
//! without the key held, the app locks with `SecretsLocked`; back in files, the key goes and the
//! lock's settings are no longer pinned. The lock screen's field opens the vault there.
//!
//! A re-read that finds the store's `SecretsInfo` changed since the shell last reported it tells
//! the page ([`ShellExtras::on_store_change`]; the app emits [`STORE_CHANGED`]), locked or not
//! (D.4a F17): the lock screen lives outside the page's shell, whose own listeners stop while
//! locked, and a terminal's `lock off` under a locked app would otherwise leave it asking for a
//! lock password that no longer exists. The idle tick's look at the store
//! ([`StoreStamp`]) also takes the root folder's mode and owner on Unix, so a root others can
//! now change is noticed without a focus; a loosened folder below the root is noticed at the
//! next focus or re-read.

use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
#[cfg(test)]
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use apprafter_core::lock::limits::{
    DisplayKind, LimitClient, SessionEvents as CoreSessionEvents, SshFacts,
};
use apprafter_core::lock::{HolderHardening, UnlockWindow};
use apprafter_core::secrets::{vault_id_on_disk, VaultAccess, STORE_FILE};
use apprafter_core::vault::{VaultId, VAULT_FILE};
use apprafter_core::{Context, CoreError, SecretString, UiError};
use apprafter_desktop_ipc::{
    AppInfo, LocalScaffoldArgs, LockReason, LockState, OpId, Os, PlanView, Quitting, ReadId,
    SecretsInfo, SessionEvents, Settings, StandaloneScaffoldArgs, SubscriptionId,
    UnavailableReason, INBOX_CHANGED, LOCK_CHANGED, PULSE_CHANGED, QUITTING, STORE_CHANGED,
    TRAY_CHANGED,
};
use apprafter_os_auth::{Listening, SessionEvent, SessionWatch};
use serde::Deserialize;
use tauri::ipc::{Invoke, InvokeBody};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, ExitRequestApi, Manager, Runtime};

use zeroize::Zeroizing;

use crate::auth::Authenticator;
use crate::auth_cache::AuthCache;
use crate::commands;
use crate::drafts::DraftStore;
use crate::env::ToolSearchPath;
use crate::errors::{DesktopError, Refusal};
use crate::lock::{LockAvailability, LockChange, LockHook, LockMachine};
use crate::lock_ops::LockOnTable;
use crate::notifier::notice_withdraw::WithdrawGate;
use crate::notifier::runtime::NotifierRuntime;
use crate::ops::{
    panic_message, Clock, EventSink, Executor, OperationManager, PlanParts, SecretGesture,
};
use crate::protection::Protection;
use crate::read_registry::Registry;
use crate::read_requests::PageReads;
use crate::reads::{CoreReads, Dispatcher};
use crate::secret_clip::{ClipboardMaker, SecretClipboard};
use crate::settings::SettingsStore;
use crate::theme::Appearance;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::delivery::{DeliveryHandle, FactSource, Sample, TrayDelivery};
use crate::tray::icon::BaseImage;
use crate::tray::runner::{Completion, StartError, TrayStop, TrayWake};
use crate::vault_access::{DesktopVaultAccess, OpenedSlot, OsPager, Pager, StoreSecretGesture};

/// How long a quit waits for cancelled operations to stop before it exits anyway: the CLI's
/// helper-pod stop bound.
pub const STOP_BOUND: Duration = Duration::from_secs(15);

/// How long an exit the OS forced waits for cancelled operations ([`Shell::on_exit`]): short,
/// since the OS is ending the process anyway and the wait blocks the main thread — Windows
/// gives a session's apps about five seconds once the session ends.
pub const FORCED_STOP_BOUND: Duration = Duration::from_secs(3);

/// How long an exit's tray observation waits (WI-926/949): one bounded,
/// nonwaiting observation in BOTH exit paths — the explicit quit's drain
/// and the forced exit — with the completion's honest per-variant logging.
/// An observation never joins and never claims native or TLS completion.
pub const TRAY_EXIT_BUDGET: Duration = Duration::from_millis(500);

/// How often the idle ticker asks the lock whether the idle time has passed.
pub const IDLE_TICK: Duration = Duration::from_secs(5);

/// How often the output flusher sends tool output that waited long enough (the reporter's
/// flush age).
pub const FLUSH_TICK: Duration = Duration::from_millis(crate::ops::reporter::FLUSH_AGE_MS);

/// What `app_info` says when the OS does not name the account or the host.
const UNKNOWN: &str = "unknown";

/// How long `app_info` waits for the authenticator's fresh answer before it gives the last one.
pub const APP_INFO_AUTH_WITHIN: Duration = Duration::from_secs(1);

/// How long `app_info` waits, from the OS session watch's start, for the watch to say what it
/// hears (`AppInfo.sessionEvents`); after it, `app_info` says what is known.
pub const SESSION_READY_WITHIN: Duration = Duration::from_secs(2);

/// How often the readiness thread asks the watch what it hears, within
/// [`SESSION_READY_WITHIN`].
pub const SESSION_READY_POLL: Duration = Duration::from_millis(20);

/// How often it asks a watch that has not said within [`SESSION_READY_WITHIN`].
pub const SESSION_LATE_POLL: Duration = Duration::from_millis(250);

/// What the OS session watch calls with each signal.
pub type SessionCallback = Box<dyn Fn(SessionEvent) + Send>;

/// What a re-read calls when it finds the store's `SecretsInfo` changed, with the new one
/// ([`ShellExtras::on_store_change`]).
pub type StoreNotice = Box<dyn Fn(&SecretsInfo) + Send + Sync>;

/// What the shell calls once a committed settings change actually invalidated a live close
/// pipeline ([`ShellExtras::on_tray_invalidation`], WI-951 correction v2): the payloadless
/// tray hint the page re-reads [`TrayInfo`](apprafter_desktop_ipc::TrayInfo) from. No payload:
/// the callback reenters the cached read itself.
pub type TrayInvalidationNotice = Box<dyn Fn() + Send + Sync>;

/// What only the running app knows of itself, and how it tells the page the store changed, given
/// to [`Shell::new_with`] (`lib.rs`); every test's shell takes the default — nothing hardened, so
/// nothing claimed, and nobody told.
pub struct ShellExtras {
    /// What the process did to protect itself before any secret (D.4a T77, `harden`).
    pub hardening: HolderHardening,
    /// The display the app's window is on, as GDK says on Linux (D.4a T72; `display`): what
    /// the limit rows say of what other programs see of the app's keystrokes.
    pub display: DisplayKind,
    /// The ssh-agent the limit rows ask (D.4a O1; `env::ssh_agent`).
    pub ssh_agent: Option<PathBuf>,
    /// Opens the OS clipboard for the recovery key's Copy (D.4a O12; `secret_clip`); `None`:
    /// no Copy here.
    pub clipboard: Option<ClipboardMaker>,
    /// Locks the held key's page in memory (D.4a T77; `vault_access`): the OS's, a test's.
    pub pager: Arc<dyn Pager>,
    /// Called when a re-read finds the store's `SecretsInfo` changed since the last report
    /// (D.4a F17; [`Shell::recheck`]): the app emits [`STORE_CHANGED`]. Never under the lock
    /// machine's lock, nor under the re-read's own: it may call into the shell.
    pub on_store_change: StoreNotice,
    /// Called once a committed settings change actually invalidated a live close pipeline
    /// (WI-951 correction v2): the app emits the payloadless [`TRAY_CHANGED`], so the page
    /// re-reads `tray_info` and learns its cached notice is gone. Called only after the
    /// save committed and every store, lock-machine and close-core guard is released, and
    /// only when a live pipeline was really killed — never on a failed save, never when
    /// nothing was current. It may call into the shell.
    pub on_tray_invalidation: TrayInvalidationNotice,
    /// The startup's live-read permission (B77, WI-808), computed once in `run` against
    /// the context it actually built. `None` — every fixture constructor's default —
    /// resolves at shell construction: fail closed in a development build, against the
    /// shell's own store root with no sandbox (`gate(enforced, root, None)`), pass in a
    /// release build. Never an implicit debug bypass.
    pub live_read_permission: Option<Result<(), UiError>>,
    /// The shared close admission leaf (WI-953): the ONE
    /// [`CloseCore`](crate::tray::close_core::CloseCore) the native root
    /// owns. `None` — every fixture constructor's default — lets the
    /// shell own its own cold core and starts no coordinator/backend;
    /// production passes `root.close_leaf()` so the root, the shell, the
    /// loss/terminal hooks and the future bound coordinator share the
    /// EXACT Arc, never a silent second leaf.
    pub close_leaf: Option<Arc<crate::tray::close_core::CloseCore>>,
    /// Test-only dispatcher injection (WI-812 fixture seam): when set, the shell's
    /// ONE registry is built over this scripted dispatcher, so the actual LockHook,
    /// the quit and a runtime started with `Arc::clone(&shell.reads)` all share the
    /// SAME registry the tests script. Production builds carry no such field.
    #[cfg(test)]
    pub dispatcher: Option<Arc<dyn crate::reads::Dispatcher>>,
}

impl Default for ShellExtras {
    fn default() -> Self {
        ShellExtras {
            hardening: crate::harden::not_applied(),
            display: DisplayKind::None,
            ssh_agent: None,
            clipboard: None,
            pager: Arc::new(OsPager),
            on_store_change: Box::new(|_| {}),
            on_tray_invalidation: Box::new(|| {}),
            live_read_permission: None,
            close_leaf: None,
            #[cfg(test)]
            dispatcher: None,
        }
    }
}

/// Held by a lock flow of the app's own — Protect, Finish, Stop protecting — while it runs:
/// taken by its executor's first statement, dropped at its end (D.4a T74). The store changes
/// as it runs, so the shell's re-read only reports meanwhile; the run's end re-reads. Never
/// from the plan: a confirm can stay open until the plans' sweep (20 minutes), and the
/// re-read must not be off for all of it (critic B finding 4). A run that panics skips its
/// end's re-read, so the guard's drop asks for one while the thread unwinds (the Rust
/// verifier's finding 11).
pub struct FlowGuard {
    flows: Arc<AtomicUsize>,
    shell: Weak<Shell>,
}

impl Drop for FlowGuard {
    fn drop(&mut self) {
        self.flows.fetch_sub(1, SeqCst);
        if thread::panicking() {
            if let Some(shell) = self.shell.upgrade() {
                shell.recheck_later();
            }
        }
    }
}

/// What the idle tick compares to notice the store changed under the app (D.4a T74; D.4b F16;
/// critic B finding 19): `store.yaml` and `vault` lengths and modification times (or their
/// absence), `vault_id` from the vault header prefix (so same-second / same-length rekeys still
/// trigger), plus on Unix the root folder's mode and owner (D.4a F17), so a re-lock, key
/// rotation, or root permission change is noticed within a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStamp {
    file: Option<(u64, Option<SystemTime>)>,
    vault: Option<(u64, Option<SystemTime>)>,
    vault_id: Option<VaultId>,
    #[cfg(unix)]
    root: Option<(u32, u32)>,
}

impl StoreStamp {
    pub fn read(root: &std::path::Path) -> StoreStamp {
        StoreStamp {
            file: std::fs::metadata(root.join(STORE_FILE))
                .ok()
                .map(|m| (m.len(), m.modified().ok())),
            vault: std::fs::metadata(root.join(VAULT_FILE))
                .ok()
                .map(|m| (m.len(), m.modified().ok())),
            vault_id: vault_id_on_disk(root).ok().flatten(),
            #[cfg(unix)]
            root: std::fs::metadata(root).ok().map(|m| {
                use std::os::unix::fs::MetadataExt;
                (m.mode(), m.uid())
            }),
        }
    }
}

/// The OS session watch as the shell keeps it: `apprafter_os_auth::SessionWatch` in the app, a
/// stand-in in the tests. Dropping it stops the watch, waiting for a callback in progress.
pub trait SessionSource: Send {
    /// What the watch hears once it is set up, asked without waiting; `None` until then.
    fn listening(&self) -> Option<Listening>;
}

impl SessionSource for SessionWatch {
    fn listening(&self) -> Option<Listening> {
        SessionWatch::listening(self, Duration::ZERO)
    }
}

/// Where [`Shell`] keeps the session watch, and what it knows of it.
#[derive(Default)]
struct Session {
    state: Mutex<SessionState>,
    /// Notified when `readiness` leaves `Pending`.
    known: Condvar,
    /// How many times `app_info` began to wait for the watch: how a test tells that it waits,
    /// or that it did not, without reading a clock (GOTCHA-332).
    #[cfg(test)]
    waits: AtomicUsize,
}

#[derive(Default)]
struct SessionState {
    watch: Option<Box<dyn SessionSource>>,
    readiness: Readiness,
    /// Until when `app_info` waits while `readiness` is `Pending`.
    wait_until: Option<Instant>,
    /// A quit dropped the watch: a later one is dropped at once.
    stopped: bool,
}

/// What the session watch hears.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Readiness {
    /// No watch: none started, or the quit dropped it.
    #[default]
    None,
    /// Started; not set up yet.
    Pending,
    /// Set up, hearing this.
    Known(Listening),
}

impl Readiness {
    /// As the page is told.
    fn events(self) -> SessionEvents {
        match self {
            Readiness::Known(listening) => SessionEvents {
                lock: listening.lock,
                sleep: listening.sleep,
            },
            Readiness::None | Readiness::Pending => SessionEvents::default(),
        }
    }
}

impl Session {
    fn lock(&self) -> MutexGuard<'_, SessionState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `watch`, `app_info` waiting for what it hears until `wait_until`; or drops it,
    /// after a quit.
    fn keep(&self, watch: Box<dyn SessionSource>, wait_until: Instant) -> bool {
        let mut state = self.lock();
        if state.stopped {
            drop(state);
            drop(watch);
            return false;
        }
        state.watch = Some(watch);
        state.readiness = Readiness::Pending;
        state.wait_until = Some(wait_until);
        true
    }

    /// Asks the watch once, under the lock, held for the asking only so a quit's drop never
    /// waits for the readiness thread; `true` once there is nothing more to ask (it said, or it
    /// is gone).
    fn ask(&self) -> bool {
        let mut state = self.lock();
        if state.readiness != Readiness::Pending {
            return true;
        }
        let Some(listening) = state.watch.as_ref().and_then(|watch| watch.listening()) else {
            return false;
        };
        if listening.any() {
            tracing::info!(?listening, "the OS session watch listens");
        } else {
            tracing::warn!(
                "the OS reports neither the session's locks nor sleeps to the app here: \
                 lock-on-sleep has nothing to follow"
            );
        }
        state.readiness = Readiness::Known(listening);
        self.known.notify_all();
        true
    }

    /// The readiness thread's work: ask the watch every [`SESSION_READY_POLL`] until it says or
    /// it is dropped, and once `app_info` has stopped waiting for it (`wait_until`), every
    /// [`SESSION_LATE_POLL`].
    fn settle(&self) {
        let mut said_late = false;
        while !self.ask() {
            let late = self
                .lock()
                .wait_until
                .is_some_and(|until| Instant::now() >= until);
            if late && !said_late {
                said_late = true;
                tracing::warn!(
                    "the OS session watch is not set up after {SESSION_READY_WITHIN:?}: \
                     lock-on-sleep is shown as unavailable until it is"
                );
            }
            thread::sleep(if late {
                SESSION_LATE_POLL
            } else {
                SESSION_READY_POLL
            });
        }
    }

    /// `AppInfo.session_events`: while the watch has not said, waits for it until its
    /// `wait_until`; after that, what is known now.
    fn events(&self) -> SessionEvents {
        let mut state = self.lock();
        while state.readiness == Readiness::Pending {
            let left = state
                .wait_until
                .and_then(|until| until.checked_duration_since(Instant::now()))
                .unwrap_or_default();
            if left.is_zero() {
                break;
            }
            #[cfg(test)]
            self.waits.fetch_add(1, SeqCst);
            state = self
                .known
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.readiness.events()
    }

    /// Drops the watch, holding nothing: a callback in progress may take any of the shell's
    /// locks. No watch is kept from here on.
    fn stop(&self) {
        let watch = {
            let mut state = self.lock();
            state.stopped = true;
            state.readiness = Readiness::None;
            self.known.notify_all();
            state.watch.take()
        };
        if watch.is_some() {
            tracing::info!("the OS session watch stops");
        }
        drop(watch);
    }
}

/// Everything the commands work on, built once per process.
pub struct Shell {
    pub settings: SettingsStore,
    pub lock: Arc<LockMachine>,
    pub ops: Arc<OperationManager>,
    /// Verified tokens waiting for their add plan; dropped on every lock transition and on
    /// quit.
    pub drafts: Arc<DraftStore>,
    /// Shared reads on the Shell's context (WI-806, O-d1). Files-store locks close
    /// foreground admission only; protected locks close both classes. The hook
    /// follows protection updates too, and quit is terminal.
    pub reads: Arc<Registry>,
    /// The page's owned live-read ids (WI-813): reserved synchronously at invoke
    /// dispatch, before the async command can be polled, so a `read_cancel` can
    /// never race a queued read into an empty map.
    pub page_reads: Arc<PageReads>,
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub before_live_gate: Mutex<Option<Box<dyn FnOnce(&Shell) + Send>>>,
    /// The native notifier's one runtime handle (WI-812): constructed purely,
    /// driven by the hook, the store-change notice and the quit, and started
    /// on its one thread by `run` only after this shell is installed.
    pub notifier: Arc<NotifierRuntime>,
    /// The approval-notice withdrawal gate (WI-987): pure, bound once by the
    /// start's wiring (`lib.rs`, the adapter's enqueue-only withdrawal act).
    /// The lock hook's facts go through it — at most one withdrawal per lock
    /// episode, a duplicate lock fact repeats nothing, the unlock re-arms.
    pub notice_withdraw: Arc<WithdrawGate>,
    /// The authenticator, its answer about what it can do kept ([`AuthCache`]).
    pub auth: Arc<AuthCache>,
    /// The core's view of this process: the target store and the provider API. Its tool search
    /// path is what was known when the app started; what runs tools takes
    /// [`tool_context`](Self::tool_context) instead.
    pub context: Context,
    /// The shell's own clock (WI-813), kept for the commands that stamp their own
    /// answers: a live read's receipt instant (§4.12) and the notifier marks' now
    /// (§4.6). `now_ms` is the one way in.
    clock: Arc<dyn Clock>,
    /// The tool search path as the app learns it: on macOS, the login shell's answer, asked from
    /// the start on a thread of its own ([`crate::env::tool_search_path`]).
    tools: ToolSearchPath,
    /// A test build (fake authentication): `app_info` tells the webview to say so.
    pub test_build: bool,
    /// Set by the first [`begin_quit`](Self::begin_quit).
    quitting: AtomicBool,
    /// Set once the quit has waited for the running operations: the exit may go through.
    drained: AtomicBool,
    /// Set when the event loop exits: the tickers stop.
    stop: Stop,
    /// The OS session watch ([`Shell::watch_session`]).
    session: Arc<Session>,
    /// The native window's theme ([`crate::theme`]): `theme_apply`'s, and on Linux the
    /// desktop's colour scheme under System.
    pub appearance: Arc<Appearance>,
    /// What only the running app knows of itself ([`ShellExtras`]).
    extras: ShellExtras,
    /// The store's key while the app holds it (D.4a T74, `vault_access`); the context's
    /// `VaultAccess` too.
    pub vault: Arc<DesktopVaultAccess>,
    /// The new recovery keys of the Protect plans waiting to run (D.4a T25, `lock_ops`).
    pub lock_ons: LockOnTable,
    /// The pending new-slot materials of `op_plan_slot_add` plans waiting to run (`lock_ops`).
    pub slot_adds: crate::lock_ops::SlotAddTable,
    /// The pending key changes of `op_plan_rekey` and `op_plan_recovery` plans (`lock_ops`).
    pub key_changes: crate::lock_ops::KeyChangeTable,
    /// The recovery key's Copy (D.4a O12, `secret_clip`).
    pub clipboard: Arc<SecretClipboard>,
    /// Active mutating lifecycle targets so concurrent writes to the same target are refused (D.12).
    pub lifecycle_busy: Arc<Mutex<std::collections::HashSet<String>>>,
    /// Lock flows of the app's own while they run ([`FlowGuard`]).
    flows: Arc<AtomicUsize>,
    /// Re-reads asked of [`Shell::recheck_later`] that its thread has not answered yet; 0
    /// while none runs.
    recheck_asks: AtomicUsize,
    /// One re-read acts at a time ([`Shell::recheck`]): a stale read never acts after a newer
    /// one (the Rust verifier's finding 10).
    rechecks: Mutex<()>,
    /// `store.yaml` as the idle tick last saw it ([`Shell::recheck_if_changed`]).
    store_seen: Mutex<StoreStamp>,
    /// The store's `SecretsInfo` as the page was last told it (at start: as the first read
    /// found it); a re-read that finds another tells the page ([`ShellExtras::on_store_change`]).
    reported: Mutex<SecretsInfo>,
    /// The tray's owned coalesced refresh (WI-926): the leaf-only wake the hooks and saves
    /// ask (a machine/settings lock → leaf edge, one-way, never the reverse), the mutable
    /// owner in a slot taken out only for its start and exit observation, the state-only
    /// handle (capability/install/seam access), and the quit-side stop handle that closes
    /// admission without the slot. Pure construction: no thread and no native work until
    /// [`Shell::tray_start`](Self::tray_start) from `run`.
    tray_wake: TrayWake,
    tray: Mutex<Option<TrayDelivery>>,
    tray_handle: DeliveryHandle,
    tray_stop: TrayStop,
    /// cfg(test) fixture output tap (WI-979): THIS shell's own bounded
    /// sample channel. The production adapter hands each built sample to
    /// it nonblocking, so concurrent fixture shells observe only their own
    /// samples — no process-global registry, no broadcast; the registering
    /// fixture's guard unregisters on drop. Never present in production
    /// builds.
    #[cfg(test)]
    tray_tap: Mutex<Option<mpsc::SyncSender<Sample>>>,
    /// The bound close coordinator (WI-950): cold until the
    /// explicit activation binds one — never constructed by any pure
    /// constructor. The settings saves and the quit route through it
    /// when bound; the production adapter holds only a weak root.
    close_coordinator:
        Mutex<Option<Arc<crate::tray::close_core::policy::runtime::CloseCoordinator>>>,
    /// The one Shell-lifetime tray-backend reservation (WI-949): the
    /// installer's first act, spent by ANY outcome — success, refusal,
    /// failure or panic — so no second native attempt exists, ever.
    reserved_tray_backend: AtomicBool,
    /// The capacity-one close-Quit reservation (WI-954): the FIRST
    /// close-triggered quit request spends it, synchronously, before
    /// anything is scheduled, and it is never reset — every later
    /// close-triggered request is a no-op, however many closes arrive
    /// before the scheduled quit's thread runs. Scheduling only: the
    /// actual quit and its normal draining stay the existing
    /// [`app::quit`](Self::quitting)'s flow.
    close_quit_reserved: AtomicBool,
    /// The one Shell-lifetime close-flow reservation (WI-954): the
    /// binder's first act, spent by ANY outcome — success, refusal,
    /// failure or panic — so no second coordinator bind attempt exists
    /// for this shell.
    reserved_close_flow: AtomicBool,
    /// cfg(test) close-quit fixture seams: `close_quit_hold` parks the
    /// ONE scheduled task in `held_close_quit_task` instead of running
    /// it (the reservation and the synchronous leaf retirement still
    /// happen — the SAME code path, only the run is held), and
    /// `close_quit_spawn_refused` replays the spawn-failure branch
    /// deterministically.
    #[cfg(test)]
    close_quit_hold: AtomicBool,
    #[cfg(test)]
    held_close_quit_task: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    close_quit_spawn_refused: AtomicBool,
    /// The shell's ONE close admission leaf (WI-953): the injected Arc
    /// the native root owns in production, or the shell's own cold core
    /// when no injection came — pure fixtures only. Readiness, page
    /// retirement, the quit's terminal close and the future coordinator
    /// binding all linearize on THIS leaf, never a second one.
    close_leaf: Arc<crate::tray::close_core::CloseCore>,
}

/// The tickers' stop signal: a ticker waits on it between ticks, so stopping wakes it at once.
/// An idle ticker waits on it too, for work ([`nudge`](Self::nudge)).
///
/// Its lock comes before the [`OperationManager`]'s: a waiter's `ready` may take the
/// manager's lock under it, so nothing may nudge or stop while holding the manager's lock.
#[derive(Default)]
struct Stop {
    stopped: Mutex<bool>,
    wake: Condvar,
    /// How many times a waiter went to wait: asked under the lock, which a stop or a nudge
    /// takes, so a test knows a ticker waits, never guesses it from a moment (GOTCHA-332).
    #[cfg(test)]
    waits: AtomicUsize,
}

impl Stop {
    /// Wait `every`, or until stopped; `true` once stopped.
    fn wait(&self, every: Duration) -> bool {
        self.wait_until(every, || false)
    }

    /// Wait until `ready` holds or `backstop` has passed, or until stopped; `true` once
    /// stopped. `ready` is asked under this lock, first and on every wake, so a
    /// [`nudge`](Self::nudge) after a change it reads is never missed.
    fn wait_until(&self, backstop: Duration, ready: impl Fn() -> bool) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        let (stopped, _) = self
            .wake
            .wait_timeout_while(stopped, backstop, |stopped| {
                let wait = !*stopped && !ready();
                #[cfg(test)]
                if wait {
                    self.waits.fetch_add(1, SeqCst);
                }
                wait
            })
            .unwrap_or_else(PoisonError::into_inner);
        *stopped
    }

    /// Something a waiter's `ready` reads changed: every waiter asks again. Under the lock,
    /// so the wake cannot fall between a waiter's asking and its waiting.
    fn nudge(&self) {
        let _held = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        self.wake.notify_all();
    }

    fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }
}

impl Shell {
    /// The shell over `settings`, its lock starting as they say. Every lock transition — to
    /// locked and to unlocked — drops every pending plan, cancels every running read, drops
    /// every verified token waiting as a draft, then ends every operation subscription, then
    /// calls `on_lock_change` with the new state (the app emits [`LOCK_CHANGED`]). All five run
    /// under the lock machine's lock: none may call back into it. An update — the same lock
    /// reported anew, its idle time changed — only calls `on_lock_change`: the page hears of
    /// it, and its plans, reads, drafts and subscriptions stay.
    ///
    /// A read stops on a lock where a confirmed plan runs on: nobody confirmed it, and a
    /// locked page cannot follow it. A draft goes for the reason a plan does: no token verified
    /// before the lock may be used after it.
    ///
    /// A lock ends the subscriptions because a locked page must receive nothing, and it
    /// cannot unsubscribe (the gate refuses `op_unsubscribe`): the shell unmounts on a lock and
    /// subscribes again after the unlock, from the replay, so a sink kept across the lock
    /// would show every later event twice. The operations themselves run on.
    ///
    /// Both go on an unlock too: a plan registered, or a subscription made, by a command that
    /// passed the guard just before a lock lands after the lock's sweep, and would otherwise
    /// survive it — a plan executable after the lock, a sink that doubles the page's output.
    /// Nothing else can subscribe while locked, and the page subscribes again only once it
    /// hears of the unlock, after this ran.
    ///
    /// `auth` is kept behind an [`AuthCache`], which the lock reads instead of the OS. It is
    /// given the settings first ([`Authenticator::apply_settings`]: Windows' `hello`), and again
    /// after every save. `tools` is where the tools are looked for ([`tool_context`]).
    ///
    /// [`tool_context`]: Self::tool_context
    pub fn new(
        settings: SettingsStore,
        auth: Arc<dyn Authenticator>,
        clock: Arc<dyn Clock>,
        context: Context,
        tools: ToolSearchPath,
        test_build: bool,
        on_lock_change: impl Fn(&LockState) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::new_with(
            settings,
            auth,
            clock,
            context,
            tools,
            test_build,
            ShellExtras::default(),
            on_lock_change,
        )
    }

    /// [`new`](Self::new), with what only the running app knows of itself (`extras`).
    #[allow(clippy::too_many_arguments)]
    pub fn new_with(
        settings: SettingsStore,
        auth: Arc<dyn Authenticator>,
        clock: Arc<dyn Clock>,
        context: Context,
        tools: ToolSearchPath,
        test_build: bool,
        extras: ShellExtras,
        on_lock_change: impl Fn(&LockState) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let ops = OperationManager::new(clock.clone());
        let drafts = Arc::new(DraftStore::new(clock.clone()));
        // D.4a T74: the key the app holds, behind the core's door to the secrets.
        let vault = DesktopVaultAccess::with_pager(clock.clone(), extras.pager.clone());
        let clipboard = SecretClipboard::new(extras.clipboard.clone(), clock.clone());
        let context = context.with_vault_access(vault.clone());
        let protection = Protection::read(context.config_root(), context.home_dir());
        let store_seen = Mutex::new(StoreStamp::read(context.config_root()));
        let reported = Mutex::new(protection.info());
        // WI-796: the native live-read registry over the shell's own context — its
        // target store (every read names its target against it as it is now), its
        // runtime dir, its vault access (a locked store answers the way the store
        // answers). The instant a status read reports is the clock's own epoch
        // milliseconds, sampled once per read; the adapter bridges that same
        // sample to Core's DateTime (the WI-712 conversion) and carries the exact
        // value on the answer (WI-807).
        //
        // WI-808 (B77): the registry is guarded by the startup's verdict — the extras'
        // computed one, or, for a fixture constructor (`None`), the fence asked right
        // here against this very store: fail closed in a development build, pass in a
        // release build. One shared registry, one shared `CoreReads`, as before.
        // WI-812: a test-injected dispatcher (cfg(test) only) replaces the adapter,
        // so every fixture shares the shell's ONE registry with the hook.
        let live_read_permission = extras.live_read_permission.clone().unwrap_or_else(|| {
            crate::env::native_fence::gate(
                crate::env::fence_enforced(),
                context.config_root(),
                None,
            )
        });
        #[cfg(test)]
        let injected = extras.dispatcher.clone();
        #[cfg(not(test))]
        let injected: Option<Arc<dyn Dispatcher>> = None;
        #[allow(clippy::unnecessary_literal_unwrap)]
        let reads = Registry::with_live_read_permission(
            live_read_permission,
            injected.unwrap_or_else(|| {
                Arc::new(CoreReads::with_tools(
                    context.clone(),
                    {
                        let clock = Arc::clone(&clock);
                        Arc::new(move || clock.now_ms()) as Arc<dyn Fn() -> u64 + Send + Sync>
                    },
                    tools.clone(),
                )) as Arc<dyn Dispatcher>
            }),
        );
        // WI-812: the notifier's pure handle — no IO, no thread. The hook
        // feeds it after the registry (B85), the born state seeds it below,
        // and only `run` starts its thread.
        let notifier = Arc::new(NotifierRuntime::new());
        // WI-813: the page's read-id ownership map, empty until the invoke wrapper
        // reserves a live read at dispatch. The hook and the quit cancel what is
        // queued (before any registry join) along with what is waiting.
        let page_reads = Arc::new(PageReads::new());
        // The shell's own clock (WI-813): the commands' receipt instants and the
        // notifier marks' now. Kept beside the managers that already hold clones.
        let clock_for_shell = Arc::clone(&clock);
        // WI-926: the tray's owned delivery is PURE — no thread, no native work — and
        // its leaf wake exists before the lock hook below does, so every hook ask is
        // an enqueue into an existing leaf. Only `run` starts the loop.
        let tray = TrayDelivery::new();
        let tray_wake = tray.wake_handle();
        let tray_handle = tray.handle();
        let tray_stop = tray.stop_handle();
        // WI-987: the approval-notice withdrawal gate — pure, no IO, no
        // thread — exists before the hook below does, so every lock fact
        // reaches it in hook order; the start's wiring binds the adapter's
        // withdrawal act into it (lib.rs).
        let notice_withdraw = Arc::new(WithdrawGate::new());
        let hook: LockHook = {
            let (
                ops,
                drafts,
                vault,
                clipboard,
                reads,
                notifier,
                page_reads,
                tray_wake,
                notice_withdraw,
            ) = (
                ops.clone(),
                drafts.clone(),
                vault.clone(),
                clipboard.clone(),
                reads.clone(),
                notifier.clone(),
                page_reads.clone(),
                tray_wake.clone(),
                notice_withdraw.clone(),
            );
            Box::new(move |state: &LockState, change, protected: bool| {
                if change == LockChange::Transition {
                    // Every lock drops the store's key, before the page hears of it.
                    if state.locked {
                        vault.forget();
                        // The recovery key, if it is still on the clipboard (O12).
                        clipboard.clear_soon();
                    }
                    ops.drop_all_plans();
                    ops.cancel_reads();
                    // WI-813: the page's own reads end with the lock too — the
                    // queued ones before they ever reach the registry, the waiting
                    // ones through their relayed tokens.
                    page_reads.cancel_all();
                }
                // B85: operation manager first, then registry. Updates also sync
                // protection changes, using the fact already held by the machine.
                reads.apply_lock_state(state.locked, protected);
                // The notifier's cycle hears the same historical fact right
                // after the registry (B85): pure memory, woken only on a real
                // change, never a re-entry into the machine.
                notifier.apply_lock_state(state.locked, protected, state.since_ms);
                // WI-987: the approval-notice withdrawal gate hears the same
                // fact — the FIRST locked transition of an episode forwards
                // once: the adapter invalidates the click routes HERE, on
                // this thread, and hands the close off (never plugin I/O
                // under the machine's lock); a duplicate lock fact repeats
                // nothing, and the unlock re-arms the gate.
                notice_withdraw.on_lock_state(state.locked, change == LockChange::Transition);
                // WI-926: after B85 the tray's owned refresh is asked — on updates
                // AND transitions. Enqueue-only under the machine's lock: a leaf
                // write and a notify, never a synchronous call back into the
                // machine or the tray's facts.
                tray_wake.wake();
                if change == LockChange::Transition {
                    drafts.drop_all();
                    ops.drop_all_subscribers();
                }
                on_lock_change(state);
            })
        };
        let auth = AuthCache::new(auth);
        auth.apply_settings(&settings.get());
        let lock = LockMachine::new_protected(
            settings.get(),
            auth.clone(),
            clock,
            hook,
            protection.protected,
        );
        // A shell born locked — a protected store's `Startup` lock, or lock-on-start
        // left unanswered — closes what the state it starts in closes (no transition
        // will fire for it, so the hook never would): a protected store closes both
        // classes; a files store's lock closes the foreground class and leaves the
        // notifier's admitted (O-d1). WI-812: the same born fact is recorded on the
        // notifier's handle, retained until its cycle attaches and replayed then.
        if lock.is_locked() {
            let born = lock.state();
            notifier.apply_lock_state(true, protection.protected, born.since_ms);
            if protection.protected {
                reads.pause_and_cancel();
            } else {
                reads.close_foreground();
            }
        }
        let appearance = Arc::new(Appearance::new(settings.get().theme));
        // WI-953: the shell's ONE close leaf — the injected Arc the
        // native root owns in production, or the shell's own cold core
        // (pure fixtures; starts nothing). Construction is pure: no
        // coordinator, no backend, no runtime starts here.
        let close_leaf = extras
            .close_leaf
            .clone()
            .unwrap_or_else(crate::tray::close_core::CloseCore::new);
        let shell = Arc::new(Self {
            settings,
            lock,
            ops,
            drafts,
            reads,
            page_reads,
            #[cfg(test)]
            before_live_gate: Mutex::new(None),
            notifier,
            notice_withdraw,
            auth,
            context,
            clock: clock_for_shell,
            tools,
            test_build,
            quitting: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            stop: Stop::default(),
            session: Arc::default(),
            appearance,
            extras,
            store_seen,
            reported,
            tray_wake,
            tray: Mutex::new(Some(tray)),
            tray_handle,
            tray_stop,
            #[cfg(test)]
            tray_tap: Mutex::new(None),
            close_coordinator: Mutex::new(None),
            reserved_tray_backend: AtomicBool::new(false),
            close_quit_reserved: AtomicBool::new(false),
            reserved_close_flow: AtomicBool::new(false),
            #[cfg(test)]
            close_quit_hold: AtomicBool::new(false),
            #[cfg(test)]
            held_close_quit_task: Mutex::new(None),
            #[cfg(test)]
            close_quit_spawn_refused: AtomicBool::new(false),
            close_leaf,
            vault,
            lock_ons: LockOnTable::default(),
            slot_adds: crate::lock_ops::SlotAddTable::default(),
            key_changes: crate::lock_ops::KeyChangeTable::default(),
            clipboard,
            lifecycle_busy: Arc::new(Mutex::new(std::collections::HashSet::new())),
            flows: Arc::default(),
            recheck_asks: AtomicUsize::new(0),
            rechecks: Mutex::new(()),
        });
        // A read that finds no key: the store may have been locked under the app.
        let weak = Arc::downgrade(&shell);
        shell.vault.on_missing(move || {
            if let Some(shell) = weak.upgrade() {
                shell.recheck();
            }
        });
        // O4 between ticks (Task 14): every secret's use looks for a sleep the OS did not
        // report first, so the first read after the wake is refused.
        let weak = Arc::downgrade(&shell);
        shell.vault.before_use(move || {
            if let Some(shell) = weak.upgrade() {
                shell.lock.check_sleep();
            }
        });
        // A change waiting for the store's lock goes on while the app is unlocked, and is
        // abandoned, nothing written, once it locks or quits (the final verifier's finding
        // 12; Tasks 10a, 13).
        let weak = Arc::downgrade(&shell);
        shell.vault.may_wait(move || {
            weak.upgrade()
                .is_some_and(|shell| !shell.quitting.load(SeqCst) && !shell.lock.is_locked())
        });
        shell
    }

    /// The `app_info` answer. Its `auth` is asked of the authenticator afresh, waiting up to
    /// [`APP_INFO_AUTH_WITHIN`] for it and else the last answer: it changes (a polkit dialog
    /// that found no agent moves Linux to the password field, a lock moves it back), and before
    /// any answer it is [`UNANSWERED`](crate::auth_cache::UNANSWERED). Its `session_events`
    /// waits, up to [`SESSION_READY_WITHIN`] from the watch's start, while the watch has not said
    /// what it hears (see the module docs): call it on a blocking worker, never on the main
    /// thread.
    pub fn app_info(&self) -> AppInfo {
        AppInfo {
            os: current_os(),
            desktop_version: env!("CARGO_PKG_VERSION").into(),
            core_version: apprafter_core::VERSION.into(),
            // D.4a T74: the shell's re-read, which also pins, locks and forgets.
            secrets: self.recheck().info(),
            account: whoami::username().unwrap_or_else(|_| UNKNOWN.into()),
            host: whoami::hostname().unwrap_or_else(|_| UNKNOWN.into()),
            auth: self
                .auth
                .fresh(APP_INFO_AUTH_WITHIN)
                .unwrap_or_else(|| self.auth.info()),
            session_events: self.session.events(),
            test_build: self.test_build,
            settings_notice: self.settings.notice(),
        }
    }

    /// Re-read where the store keeps its secrets, and follow it (D.4a T74): protected
    /// without the key held — locked from a terminal under the app, or re-locked with a new
    /// id — the key goes and the app locks with `SecretsLocked`; back in files, the key goes
    /// and the pins lift. Protection itself is followed even while a lock flow of the app's
    /// own runs ([`FlowGuard`]): the pins and the unlock's route then match the store, so the
    /// OS cannot open a store the flow just protected (the final verifier's finding 10); only
    /// the key's drop and the lock wait for the run, which re-reads as it ends. On a
    /// protected store the decision is taken under the machine's lock
    /// (`lock_unlocked_unless`), which an unlock's commit holds too, and the key is kept or
    /// dropped in one step (`keep_only`): a key an unlock is keeping is never dropped by a
    /// re-read, nor the app it opened re-locked (finding 8). On `app_info`, on window focus,
    /// before `lock_info` and doctor, before Protect is planned, and when a read finds no
    /// key; a file read, never on the main thread. One at a time. A key goes only when one is
    /// held: a re-read of an unchanged store moves nothing, so a Protect plan waiting for its
    /// confirm keeps its key at the end (T64).
    ///
    /// A re-read whose `SecretsInfo` differs from the last one the page was told tells it
    /// ([`ShellExtras::on_store_change`], D.4a F17), once, after the lock has followed the store:
    /// a lock this re-read causes reaches the page first. Compared and recorded one re-read at a
    /// time; told after both locks are let go.
    pub fn recheck(&self) -> Protection {
        let (now, changed) = {
            let _one = self.rechecks.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Protection::read(self.context.config_root(), self.context.home_dir());
            self.lock.set_protected(now.protected);
            if self.flows.load(SeqCst) == 0 {
                if now.protected {
                    let id = now.id.clone();
                    let vault_id = now.vault_id;
                    self.lock.lock_unlocked_with(|| match id.as_ref() {
                        Some(id) => match self.vault.keep_only(id, vault_id) {
                            crate::vault_access::KeepOutcome::Kept => None,
                            crate::vault_access::KeepOutcome::KeyChanged => {
                                Some(LockReason::KeyChanged)
                            }
                            crate::vault_access::KeepOutcome::NoKey => {
                                Some(LockReason::SecretsLocked)
                            }
                        },
                        None => Some(LockReason::SecretsLocked),
                    });
                } else {
                    self.vault.drop_key();
                }
            }
            let info = now.info();
            let mut reported = self.reported.lock().unwrap_or_else(PoisonError::into_inner);
            let changed = (*reported != info).then(|| {
                *reported = info.clone();
                info
            });
            (now, changed)
        };
        if let Some(info) = changed {
            (self.extras.on_store_change)(&info);
            // WI-812: an actual store change is actual work — the notifier's
            // scheduler wakes outside the re-read's guards (a refused start
            // retries, a due cycle runs at once).
            self.notifier.wake();
            // WI-926: the tray's owned refresh is asked by the same actual change,
            // in this same outside-the-guards spot (after `rechecks` and
            // `reported` have both been let go).
            self.tray_wake.wake();
        }
        now
    }

    /// [`recheck`](Self::recheck) on a thread of its own: the window gained the focus, or a
    /// lock flow's run panicked ([`FlowGuard`]). One thread at a time, and no ask is lost: an
    /// ask that lands while the thread re-reads makes it read once more. (A panicking run's ask
    /// can land just after a focus re-read found the run still going and acted on nothing; a
    /// flag that dropped it would leave a store the run protected unfollowed.)
    pub fn recheck_later(self: &Arc<Self>) {
        if self.recheck_asks.fetch_add(1, SeqCst) > 0 {
            return;
        }
        let shell = self.clone();
        let spawned = thread::Builder::new()
            .name("store-recheck".into())
            .spawn(move || loop {
                let asked = shell.recheck_asks.load(SeqCst);
                if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(|| shell.recheck())) {
                    tracing::error!(
                        "the target store's re-read panicked: {}",
                        panic_message(&*payload)
                    );
                }
                // Done only when no ask came in since this re-read began.
                if shell
                    .recheck_asks
                    .compare_exchange(asked, 0, SeqCst, SeqCst)
                    .is_ok()
                {
                    break;
                }
            });
        if let Err(e) = spawned {
            self.recheck_asks.store(0, SeqCst);
            tracing::warn!("no thread to re-read the target store on ({e})");
        }
    }

    /// A lock flow of the app's own starts to run (its executor's first statement): the
    /// re-read only reports until the guard goes.
    pub fn flow(self: &Arc<Self>) -> FlowGuard {
        self.flows.fetch_add(1, SeqCst);
        FlowGuard {
            flows: self.flows.clone(),
            shell: Arc::downgrade(self),
        }
    }

    /// The store-secret gesture for a destructive plan when the store is protected and no OS
    /// authenticator is available (D.4a T76). Shared across `Shell::register_plan` and held
    /// destructive-plan adapters (e.g. `app_remove`) so the fallback has one rule.
    pub(crate) fn destructive_secret_gesture(&self) -> Option<Arc<dyn SecretGesture>> {
        if self.lock.protected() && !self.auth.info().available {
            self.store_secret_gesture(None)
        } else {
            None
        }
    }

    /// Keep a plan ([`OperationManager::register_plan`]). On a protected store with no OS
    /// authenticator a destructive plan's gesture is the store's secret (D.4a T76), typed into
    /// the confirm dialog's field and opened against the vault, where D.2 refused the plan. A
    /// plan that only `requires_gesture` keeps D.2's rule until its slice decides (critic B
    /// finding 24): the manager gives the store's secret to a destructive plan only
    /// ([`OperationManager::register_plan_with`]), so that rule has one place.
    pub fn register_plan(&self, parts: PlanParts, exec: Executor) -> PlanView {
        let secret = self.destructive_secret_gesture();
        self.ops.register_plan_with(parts, exec, secret)
    }

    /// Keep a plan whose gesture, when it needs one, is `secret` ([`register_plan`]).
    ///
    /// [`register_plan`]: Self::register_plan
    pub fn register_plan_with(
        &self,
        parts: PlanParts,
        exec: Executor,
        secret: Option<Arc<dyn SecretGesture>>,
    ) -> PlanView {
        self.ops.register_plan_with(parts, exec, secret)
    }

    /// The store's secret as a gesture over the store as it is now; what it opens goes to
    /// `slot` when given. `None` when there is no vault to open (in files, or `store.yaml`
    /// unreadable).
    pub fn store_secret_gesture(&self, slot: Option<OpenedSlot>) -> Option<Arc<dyn SecretGesture>> {
        let now = Protection::read(self.context.config_root(), self.context.home_dir());
        let id = now.id?;
        Some(Arc::new(StoreSecretGesture::new(
            self.vault.clone(),
            self.context.config_root().to_path_buf(),
            id,
            slot,
        )))
    }

    /// The app's unlock window (D.4a T73): `App` while it holds the protected store's key,
    /// else `Closed`.
    pub fn window(&self, now: &Protection) -> UnlockWindow {
        let held = now.id.as_ref().is_some_and(|id| self.vault.holds(id));
        if now.protected && held {
            UnlockWindow::App
        } else {
            UnlockWindow::Closed
        }
    }

    /// What the lock's limit rows are told of this app (D.4a T72, T73), made later — on a
    /// read's own thread: the session watch's answer may wait. The fetch key is the default
    /// `~/.ssh/id_ed25519` (the desktop reads no `APPRAFTER_SSH_PRIVATE_KEY`, ADR 0067 §2).
    pub fn limit_client_later(&self) -> impl FnOnce() -> LimitClient + Send + 'static {
        let events = self.session_events_later();
        let display = self.extras.display;
        let ssh = SshFacts {
            key: self
                .context
                .home_dir()
                .map(|home| home.join(".ssh").join("id_ed25519")),
            agent: self.extras.ssh_agent.clone(),
        };
        move || {
            let events = events();
            LimitClient::Desktop {
                session_events: CoreSessionEvents {
                    lock: events.lock,
                    sleep: events.sleep,
                },
                display,
                ssh,
            }
        }
    }

    /// The idle tick's look at the store (critic B finding 19): when `store.yaml` changed
    /// since the last look — `lock on`, `lock off` or a re-lock from a terminal — a full
    /// [`recheck`](Self::recheck). A `stat` every [`IDLE_TICK`].
    pub fn recheck_if_changed(&self) {
        let now = StoreStamp::read(self.context.config_root());
        let changed = {
            let mut seen = self
                .store_seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let changed = *seen != now;
            *seen = now;
            changed
        };
        if changed {
            self.recheck();
        }
    }

    /// The lock screen's field on a protected store (D.4a T75): the lock password or the
    /// recovery key opens the vault through the gate, and its key is kept under the lock
    /// machine's lock just before the unlock. `now` is the re-read the caller just made.
    /// Back in files, the field's secret opens nothing (`use_system_prompt`: the OS is the
    /// way again); an unreadable `store.yaml` is refused with why.
    fn unlock_with_store_secret(
        &self,
        now: Protection,
        secret: Zeroizing<String>,
    ) -> Result<LockState, Refusal> {
        let Some(id) = now.id.clone() else {
            let root = self.context.config_root();
            let error = match apprafter_core::secrets::read_store_file(root) {
                Err(e) => DesktopError::Core(CoreError::Cli(e)),
                Ok(_) => DesktopError::AuthUnavailable {
                    reason: UnavailableReason::UseSystemPrompt,
                },
            };
            return Err(error.into());
        };
        let root = self.context.config_root().to_path_buf();
        let secret = SecretString::from(secret);
        let kept = id.clone();
        self.lock.unlock_with_store_secret(
            |_| self.vault.open_typed(&root, &id, secret),
            |opened| self.vault.keep(kept, opened),
        )?;
        // `id` came from a re-read made before a 0.7 s derivation: a terminal's re-lock
        // meanwhile would leave a key for an id the store no longer has. Read again (the
        // Rust verifier's finding 10).
        self.recheck();
        Ok(self.lock.state())
    }

    /// What the app's own process did to protect the store's key (D.4a T77), for `lock_info`.
    pub fn app_hardening(&self) -> HolderHardening {
        self.extras.hardening
    }

    /// What the OS reports of the session (`AppInfo.sessionEvents`), for doctor's
    /// `sleep_unreported` row (D.4a T72, G11), as a call to make later: it waits as `app_info`
    /// does while the session watch has not said (up to `SESSION_READY_WITHIN`), so a read
    /// makes it on its worker, never on the command's thread.
    pub fn session_events_later(&self) -> impl FnOnce() -> SessionEvents + Send + 'static {
        let session = self.session.clone();
        move || session.events()
    }

    /// Save `settings` and apply them, through the lock machine (which refuses switching the
    /// lock on with nothing to verify the owner), and give the authenticator the saved ones;
    /// the settings now in use. The authenticator hears of them within the machine's settings
    /// write, so concurrent saves reach it in the order they reach the file.
    pub fn set_settings(&self, settings: Settings) -> Result<Settings, DesktopError> {
        self.lock.set_settings(settings, |new| {
            self.settings.set(new.clone())?;
            self.auth.apply_settings(new);
            Ok(())
        })?;
        // WI-926: the tray's refresh is asked only after a successful save/apply —
        // a failed save enqueues nothing. The machine's settings write is released
        // by now; the ask is the same short leaf write the hooks make.
        self.tray_wake.wake();
        // WI-950: a committed settings change is an external invalidation of the
        // current close pipeline — the cached notice token becomes ineligible at
        // once, before any actor wakes, through the same leaf authority. A bound
        // coordinator routes there; unbound, there is nothing to invalidate.
        // WI-951 correction v2: when a live pipeline really was killed, the page
        // hears the payloadless hint — the callback runs AFTER the save committed
        // and every store, lock-machine and close-core guard above is released,
        // and never on a failed save (it is reached only past the `?`) or when
        // nothing was current (`invalidate_external` answered false).
        if self
            .close_coordinator()
            .is_some_and(|coordinator| coordinator.invalidate_external())
        {
            (self.extras.on_tray_invalidation)();
        }
        Ok(self.settings.get())
    }

    /// Lock now; the state that results — unlocked still when the lock is not in effect.
    pub fn lock_now(&self) -> LockState {
        self.lock.lock(LockReason::Manual);
        self.lock.state()
    }

    /// Ask the owner and unlock (blocks while the OS prompt is open); the state that results.
    pub fn unlock(&self) -> Result<LockState, DesktopError> {
        // D.4a T74 (critic B finding 19): the store may have been locked from a terminal
        // while the app was locked; then the OS opens nothing.
        self.recheck();
        self.lock.unlock()?;
        Ok(self.lock.state())
    }

    /// Unlock with the password from the lock screen's own field (blocks while it is checked);
    /// the state that results. On a protected store the field's text is the lock password or
    /// the recovery key, opened against the vault (D.4a T75).
    pub fn unlock_with_password(&self, password: Zeroizing<String>) -> Result<LockState, Refusal> {
        // D.4a T74, T75: re-read first (the store may have changed while the app was
        // locked); on a protected store the field takes the store's secret, on every OS.
        let now = self.recheck();
        if self.lock.protected() {
            return self.unlock_with_store_secret(now, password);
        }
        self.lock.unlock_with_password(password)?;
        Ok(self.lock.state())
    }

    /// Run plan `id`, `sink` following it from before the prompt. The subscription it holds,
    /// for `op_unsubscribe`; on an error the sink is unsubscribed again, so a busy prompt's
    /// retry does not leave the first attempt's sink behind. A started operation wakes the
    /// output flusher, which sleeps while nothing runs.
    pub fn execute(
        &self,
        id: OpId,
        sink: Arc<dyn EventSink>,
    ) -> Result<SubscriptionId, DesktopError> {
        self.execute_with(id, sink, None)
            .map_err(|refusal| *refusal.error)
    }

    /// [`execute`](Self::execute), the gesture checking `password` from the confirm dialog's
    /// own field when it is given ([`OperationManager::execute_with`]).
    pub fn execute_with(
        &self,
        id: OpId,
        sink: Arc<dyn EventSink>,
        password: Option<Zeroizing<String>>,
    ) -> Result<SubscriptionId, Refusal> {
        let subscription = self.ops.subscribe(id, sink)?.subscription;
        match self.ops.execute_with(id, &*self.auth, password) {
            Ok(_) => {
                self.stop.nudge();
                Ok(subscription)
            }
            Err(e) => {
                self.ops.unsubscribe(id, subscription);
                Err(e)
            }
        }
    }

    /// The core's context for work that runs tools (the toolchain, doctor): the tool search path
    /// as the app knows it, waiting the first time for the macOS login shell's answer — at most
    /// until [`TOOL_PATH_WAIT`](crate::env::TOOL_PATH_WAIT) has passed since the app asked
    /// ([`ToolSearchPath::get`]). Call it on a blocking worker or an operation's thread.
    pub fn tool_context(&self) -> Context {
        self.tool_context_later()()
    }

    /// [`tool_context`](Self::tool_context), made later by the closure this returns — on the
    /// thread of the work that runs the tools (a doctor read), so whoever starts that work never
    /// waits for the tool search path.
    pub fn tool_context_later(&self) -> impl FnOnce() -> Context + Send + 'static {
        let (context, tools) = (self.context.clone(), self.tools.clone());
        move || {
            let (path, source) = tools.get();
            context.with_tool_search_path(path, source)
        }
    }

    /// The shell's epoch milliseconds (WI-813): a live read's receipt instant
    /// (§4.12) and the notifier marks' now (§4.6). The one clock the commands stamp
    /// answers with — no command reads a clock of its own.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Whether a quit has begun ([`begin_quit`](Self::begin_quit)): the notifier's
    /// and inbox's commands answer `Closing` rather than start new work (§4.6).
    pub fn quitting(&self) -> bool {
        self.quitting.load(SeqCst)
    }

    /// Start a read ([`OperationManager::start`]) and wake the output flusher, which sleeps
    /// while nothing runs. `Closing` once a quit began.
    pub fn start_read(
        &self,
        title: impl Into<String>,
        target: Option<String>,
        exec: Executor,
    ) -> Result<OpId, DesktopError> {
        let id = self.ops.start(title, target, exec)?;
        self.stop.nudge();
        Ok(id)
    }

    /// The first step of a quit, once: no operation starts and no unlock prompt opens from
    /// here on (`Closing`), the open unlock prompt and every operation prompt are closed, and
    /// every pending plan and every draft is dropped. `false` when a quit had already begun.
    pub fn begin_quit(&self) -> bool {
        if self.quitting.swap(true, SeqCst) {
            return false;
        }
        self.ops.close();
        self.lock.close();
        // WI-796/WI-806: the native read service closes for good — both classes in
        // one hold, terminal: no later unlock or apply reopens anything, and no
        // answer of its own lands after this.
        self.reads.quit();
        // WI-813: the page's queued reads end with the quit too — terminal, like
        // everything else the quit closes.
        self.page_reads.cancel_all();
        // WI-812, B85: the registry closed first, the notifier's control is
        // next — terminal: the thread winds down and releases the exclusive
        // service when it is its last owner. No join, no wait, no guard held.
        self.notifier.quit();
        // WI-926: the tray's independent stop handle closes the runner's
        // authoritative leaf at once — admission, the terminal capability and
        // the installed seam's nonblocking stop do not wait for the owner slot,
        // and nothing here waits for them either.
        self.tray_stop.stop_request();
        // WI-950: the quit also closes the bound close coordinator's
        // admission terminally and stops its one-shot executor — no
        // respawn, no wait, no grant: this is the app's own quit, not a
        // close refusal.
        if let Some(coordinator) = self.close_coordinator() {
            coordinator.terminal_stop();
        }
        // WI-953 (contract correction 2): the quit retires the shared
        // close leaf TERMINALLY even when no coordinator was ever bound —
        // the mounted consumer's readiness dies with the app. Idempotent:
        // the same terminal latch answers every repeated quit, bound or
        // unbound.
        self.close_leaf.invalidate_terminal_entry();
        self.ops.drop_all_plans();
        self.drafts.drop_all();
        // D.4a T74: the quit drops the store's key too.
        self.vault.forget();
        // The recovery key off the clipboard, never waited for here (the main thread).
        self.clipboard.clear_soon();
        true
    }

    /// Watch the OS's lock and sleep signals: `start` (`apprafter_os_auth::watch` in the app)
    /// is called here with the callback, which locks as `lockOnSleep` says
    /// ([`LockMachine::os_session`]); the shell keeps what it returns until a quit drops it, and
    /// a thread of its own (`session-ready`) learns whether it listens (see the module docs).
    /// Call it once. After a quit the watch is dropped at once.
    pub fn watch_session(&self, start: impl FnOnce(SessionCallback) -> Box<dyn SessionSource>) {
        self.watch_session_within(start, SESSION_READY_WITHIN);
    }

    /// [`watch_session`](Self::watch_session), `app_info` waiting for the watch for up to
    /// `within`.
    fn watch_session_within(
        &self,
        start: impl FnOnce(SessionCallback) -> Box<dyn SessionSource>,
        within: Duration,
    ) {
        let lock = self.lock.clone();
        let wait_until = Instant::now() + within;
        let watch = start(Box::new(move |event| {
            tracing::info!(?event, "the OS session locked or is going to sleep");
            lock.os_session();
        }));
        if !self.session.keep(watch, wait_until) {
            return;
        }
        let session = self.session.clone();
        let spawned = thread::Builder::new()
            .name("session-ready".into())
            .spawn(move || session.settle());
        if let Err(e) = spawned {
            // No waiting here (this may be the main thread): what the watch says now is all
            // the app learns.
            tracing::warn!("no thread to learn what the OS session watch hears ({e})");
            self.session.ask();
        }
    }

    /// Drop the OS session watch (see the module docs): the quit calls it once the running
    /// operations have stopped. Never while holding a lock the watch's callback takes.
    pub fn stop_session_watch(&self) {
        self.session.stop();
    }

    /// The event loop is exiting (`RunEvent::Exit`, on the main thread): the process ends once
    /// this returns.
    ///
    /// When the quit has not waited for the running operations, the exit never went through
    /// [`quit`]: the OS ended the app without asking (see the module docs). The quit begins
    /// here, every subscription ends (the webview goes with the process), and this cancels the
    /// running operations and waits for them up to [`FORCED_STOP_BOUND`]. Either way the OS
    /// session watch is dropped, if the quit has not dropped it yet, and the tickers stop.
    pub fn on_exit(&self) {
        if !self.drained.load(SeqCst) {
            tracing::info!("the OS is ending the app: stopping the running operations");
            self.begin_quit();
            self.ops.drop_all_subscribers();
            if !self.ops.cancel_all_and_wait(FORCED_STOP_BOUND) {
                tracing::warn!(
                    running = self.ops.running(),
                    "operations still running {FORCED_STOP_BOUND:?} after the exit cancelled \
                     them; exiting"
                );
            }
        }
        // The recovery key off the clipboard: on Windows and macOS it would outlive the
        // process. On a thread of its own, waited for at most its bound.
        self.clipboard
            .clear_within(crate::secret_clip::CLEAR_ON_QUIT);
        self.stop_session_watch();
        self.stop_tickers();
        // WI-949: the forced exit's one bounded tray observation — honest
        // per-variant logging, never a join, never a native completion claim.
        let _ = self.tray_observe_exit(TRAY_EXIT_BUDGET);
    }

    /// The event loop exited: the tickers stop now.
    pub fn stop_tickers(&self) {
        self.stop.stop();
    }

    /// The tray's leaf-only wake, for callers outside this module that ask
    /// the owned refresh (WI-926): `run`'s notifier sink captures one, so a
    /// Pulse asks the tray. Cloning the leaf handle is the whole cost; the
    /// fields themselves stay private.
    pub fn tray_wake(&self) -> TrayWake {
        self.tray_wake.clone()
    }

    /// Binds the close coordinator (WI-950): the optional cold handle the
    /// explicit activation installs — never constructed by any pure
    /// constructor here, and never started by this call. The settings saves
    /// and the quit route through it once bound; the production adapter
    /// holds only a weak root, so no Shell→root strong edge is created.
    /// WI-953 (findings v3, correction 5): the binding seam is the REAL
    /// protection — a coordinator over ANY close leaf other than the
    /// shell's ONE shared leaf is refused BEFORE the binding changes, so a
    /// second core can never be bound silently.
    pub(crate) fn bind_close_coordinator(
        &self,
        coordinator: Option<Arc<crate::tray::close_core::policy::runtime::CloseCoordinator>>,
    ) {
        if let Some(coordinator) = &coordinator {
            assert!(
                coordinator.shares_core(&self.close_leaf),
                "the close coordinator must bind the shell's ONE close leaf"
            );
        }
        *self
            .close_coordinator
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = coordinator;
    }

    /// The bound close coordinator, if any.
    pub(crate) fn close_coordinator(
        &self,
    ) -> Option<Arc<crate::tray::close_core::policy::runtime::CloseCoordinator>> {
        self.close_coordinator
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The shell's ONE close admission leaf (WI-953): the same Arc the
    /// native root owns when the production injection
    /// ([`ShellExtras::close_leaf`]) carried it, or the shell's own cold
    /// core in a pure fixture. Readiness registration, page retirement,
    /// the quit's terminal close and the future coordinator binding all
    /// linearize HERE — callers must never construct a second core.
    pub(crate) fn close_leaf(&self) -> Arc<crate::tray::close_core::CloseCore> {
        Arc::clone(&self.close_leaf)
    }

    /// Binds the tray's fact source ONCE and starts its owned loop (WI-926).
    /// Called from `run` only, after the shell is installed and the notifier
    /// has started. The production adapter: a `Weak<Shell>` short upgrade per
    /// sample — dropped before the sample returns — reading ONE clock
    /// instant for both the authoritative snapshot and the sample itself, the
    /// saved `tray_badge`, and the machine's own manual-lock availability
    /// mapped to the menu words. No TTL, deadline or lock policy is invented
    /// here; the delivery adds none either. A refusal is logged and honest —
    /// the app runs without the tray's refresh — and a busy owner is not
    /// claimed to be any kind of start.
    pub fn tray_start(self: &Arc<Self>) -> Result<(), TrayStartRefusal> {
        if self.quitting() {
            tracing::warn!("no tray refresh start: the app is quitting");
            return Err(TrayStartRefusal::Quitting);
        }
        let shell = Arc::downgrade(self);
        let source: FactSource = Box::new(move || {
            let Some(shell) = shell.upgrade() else {
                return Sample::SourceGone;
            };
            let now_ms = shell.now_ms();
            let sample = Sample::Facts {
                now_ms,
                snapshot: shell.notifier.tray_snapshot(now_ms).ok(),
                badge: shell.settings.get().tray_badge,
                menu: tray_lock_menu(shell.lock.manual_lock_availability()),
            };
            #[cfg(test)]
            shell_tray_tests::tap_sample(&shell, &sample);
            drop(shell);
            sample
        });
        let extracted = extract_tray_owner(&self.tray);
        let Some(mut restore) = extracted.map(|owner| SlotRestore {
            slot: &self.tray,
            owner: Some(owner),
        }) else {
            tracing::warn!("no tray refresh start: the owner was held elsewhere");
            return Err(TrayStartRefusal::OwnerBusy);
        };
        match restore.owner().start(source) {
            Ok(()) => Ok(()),
            Err(error) => {
                tracing::warn!("the tray refresh loop did not start: {error:?}");
                Err(TrayStartRefusal::Start(error))
            }
        }
    }

    /// One bounded, nonwaiting observation of the tray's loop at exit
    /// (WI-926): a single `try_lock` on the owner slot. Held or empty
    /// answers [`TrayExitObservation::OwnerBusy`] — the holder may be
    /// starting, not observing, so nothing is claimed about completion and
    /// no wait is made for it; it is never reported as
    /// `NoThread(NeverStarted)`. An acquired owner is observed with one
    /// absolute budget and restored even on an unwind. The observation
    /// never joins: `Completion::ClosureFinished` proves only the loop
    /// closure's end — TLS destructors, native teardown and OS-thread
    /// completion stay unobserved — and no destructor wait is disguised as
    /// observation. Used by the quit drain and by [`Shell::on_exit`]; a
    /// second call never waits for the first caller's slot.
    pub fn tray_observe_exit(&self, budget: Duration) -> TrayExitObservation {
        let extracted = extract_tray_owner(&self.tray);
        let Some(mut restore) = extracted.map(|owner| SlotRestore {
            slot: &self.tray,
            owner: Some(owner),
        }) else {
            tracing::warn!("tray owner held elsewhere; completion not observed");
            return TrayExitObservation::OwnerBusy;
        };
        let completion = restore.owner().observe_within(budget);
        match completion {
            Completion::TimedOut => {
                tracing::warn!("the tray loop did not end within {budget:?}; exiting anyway")
            }
            Completion::ThreadPending => {
                tracing::warn!("the tray loop's closure is still finishing; exiting anyway")
            }
            Completion::ClosureFinished => tracing::info!(
                "the tray loop's closure ended; its thread's destructors are unobserved"
            ),
            Completion::Joined(_) => {
                tracing::info!("the tray loop's thread had already been joined")
            }
            Completion::NoThread(_) => tracing::info!("the tray loop never started"),
        }
        TrayExitObservation::Observed(completion)
    }

    /// The quit drain's fact (WI-949): the quit has waited for the
    /// running operations. The exit observations and the owned fixtures
    /// read it; nothing infers an exit from it.
    pub fn drained(&self) -> bool {
        self.drained.load(SeqCst)
    }

    /// The one Shell-lifetime tray-backend reservation (WI-949): the
    /// installer's first act, before any installer thread or factory.
    /// `true` only for the winner of the compare-and-set; every later
    /// caller loses, whatever the attempt's outcome becomes — the
    /// reservation is spent by success, refusal, failure and panic
    /// alike, so no second native attempt exists for this shell.
    pub fn reserve_tray_backend(&self) -> bool {
        !self.reserved_tray_backend.swap(true, SeqCst)
    }

    /// The capacity-one close-Quit reservation (WI-954): `true` only for
    /// the winner of the swap; spent by ANY close-triggered quit request,
    /// synchronously, never reset.
    pub(crate) fn reserve_close_quit(&self) -> bool {
        !self.close_quit_reserved.swap(true, SeqCst)
    }

    /// The one Shell-lifetime close-flow reservation (WI-954): `true`
    /// only for the winner of the compare-and-set; every later caller
    /// loses, whatever the attempt's outcome becomes.
    pub(crate) fn reserve_close_flow(&self) -> bool {
        !self.reserved_close_flow.swap(true, SeqCst)
    }

    /// Runs the ONE scheduled close-quit task (WI-954). Production: one
    /// named thread. On a real spawn failure the task closure is gone
    /// with the failed spawn, so the INDEPENDENT fallback closure —
    /// built before the spawn with its own handles — runs the existing
    /// [`quit`](crate::app::quit) inline as the explicit degraded path,
    /// logging the actual error; that rare fallback is blocking (the
    /// drained quit's real joins run here) and is never claimed
    /// otherwise. No thread per close and no retry: the capacity-one
    /// reservation guarantees at most one task per shell.
    pub(crate) fn run_close_quit(
        &self,
        task: Box<dyn FnOnce() + Send>,
        fallback: Box<dyn FnOnce() + Send>,
    ) {
        #[cfg(test)]
        {
            if self.close_quit_hold.load(SeqCst) {
                let mut held = self
                    .held_close_quit_task
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                assert!(
                    held.is_none(),
                    "the capacity-one reservation schedules at most one close-quit task"
                );
                *held = Some(task);
                return;
            }
            if self.close_quit_spawn_refused.swap(false, SeqCst) {
                // The simulated spawn consumed its closure exactly as a
                // real failure drops it; the independent fallback quits.
                drop(task);
                fallback();
                return;
            }
        }
        let spawned = thread::Builder::new().name("close-quit".into()).spawn(task);
        if let Err(e) = spawned {
            tracing::warn!("no thread to run the close quit on ({e}); quitting inline");
            fallback();
        }
    }

    /// Test readback of the held close-quit task (the slot is its own
    /// mutex; `&self` is enough through an `Arc<Shell>`), and the two
    /// fixture seams' setters: the SAME reservation/scheduling path,
    /// with only the run held or the spawn refused.
    #[cfg(test)]
    pub(crate) fn take_held_close_quit_task(&self) -> Option<Box<dyn FnOnce() + Send>> {
        self.held_close_quit_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    #[cfg(test)]
    pub(crate) fn hold_close_quit_tasks(&self, hold: bool) {
        self.close_quit_hold.store(hold, SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn refuse_close_quit_spawn(&self, refused: bool) {
        self.close_quit_spawn_refused.store(refused, SeqCst);
    }

    /// The tray delivery's state-only handle (WI-949): the installer
    /// publishes the controller's seam through it BEFORE the one-shot
    /// start. Cloning is the whole cost.
    pub fn tray_handle(&self) -> DeliveryHandle {
        self.tray_handle.clone()
    }

    /// The tray's independent stop (WI-949): closes the runner's
    /// authoritative leaf and stops the installed seam without the quit
    /// sequence — the owner-loss and exit-detach producers' request, never
    /// the app's quit. Idempotent, nonwaiting.
    pub fn tray_stop_request(&self) {
        self.tray_stop.stop_request();
    }

    /// The machine's CURRENT manual-lock availability (WI-949): what the
    /// tray's Lock action re-samples at its main-thread commit — the menu's
    /// carried word is presentation only.
    pub fn manual_lock_availability(&self) -> LockAvailability {
        self.lock.manual_lock_availability()
    }

    /// The tray's current presentation from this shell's own facts
    /// (WI-949): the same producer the refresh samples — the authoritative
    /// snapshot at the shell's now, the saved tray badge, the machine's
    /// current manual-lock menu, over the caller's validated emblem. `None`
    /// keeps the model's honest absence (a `SecondInstance` answer has no
    /// view). Pure over these inputs.
    pub fn tray_presentation(&self, base: &BaseImage<'_>) -> Option<Presentation> {
        let now_ms = self.now_ms();
        crate::tray::presentation::compose(
            self.notifier.tray_snapshot(now_ms).ok().as_ref(),
            self.settings.get().tray_badge,
            now_ms,
            tray_lock_menu(self.lock.manual_lock_availability()),
            base,
        )
    }
}

/// Why [`Shell::tray_start`] refused (WI-926): the quit has begun; the owner
/// was out of its slot (busy — a statement about the slot, never proof that a
/// start did or did not succeed); or the delivery/runner refused. A closed or
/// failed start is terminal; a duplicate start's refusal is not an implicit
/// stop and erases nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayStartRefusal {
    /// The quit has begun; no tray work starts after it.
    Quitting,
    /// The owner was held elsewhere; no wait was made.
    OwnerBusy,
    /// The delivery/runner refused; the cause is the runner's own typed one.
    Start(StartError),
}

/// What one bounded exit observation of the tray's owner answered (WI-926).
/// `OwnerBusy` says completion was NOT observed — nothing more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayExitObservation {
    /// The owner was observed within the budget; the completion is the
    /// runner's own honest answer.
    Observed(Completion),
    /// The one try_lock found the owner held elsewhere; no wait was made.
    OwnerBusy,
}

/// Panic-safe restoration of an extracted tray owner (WI-926): the owner
/// returns to its slot even when its holder unwinds, and the drop runs with
/// no other guard held — an owner's own `Drop` may fire the tray's terminal
/// callback (GOTCHA-704), so it never happens under a slot, machine or
/// config lock.
struct SlotRestore<'a> {
    slot: &'a Mutex<Option<TrayDelivery>>,
    owner: Option<TrayDelivery>,
}

impl SlotRestore<'_> {
    /// The extracted owner, for guard-free mutable use.
    fn owner(&mut self) -> &mut TrayDelivery {
        self.owner
            .as_mut()
            .expect("the extracted owner is held until restore")
    }
}

impl Drop for SlotRestore<'_> {
    fn drop(&mut self) {
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = self.owner.take();
    }
}

/// One short cooperative take of the tray owner out of its slot (WI-926):
/// a standard mutex acquisition — short and cooperative, not a timed or
/// wait-free bound — answered `None` when the mutex is held (`WouldBlock`)
/// or the slot is already empty (another holder has the owner out); a
/// poisoned lock is recovered with its recorded state.
fn extract_tray_owner(slot: &Mutex<Option<TrayDelivery>>) -> Option<TrayDelivery> {
    let mut slot = match slot.try_lock() {
        Ok(slot) => slot,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    slot.take()
}

/// The Lock item's menu truth from the machine's own availability sample
/// (WI-926): the words are presentation only — a menu dispatch re-checks the
/// current truth on the main thread — and the reasons are the honest fixed
/// words for why a manual lock would not fire. No machine, auth or OS call
/// lives here.
fn tray_lock_menu(availability: LockAvailability) -> LockMenu {
    match availability {
        LockAvailability::Eligible => LockMenu::Eligible,
        LockAvailability::AlreadyLocked => LockMenu::Ineligible {
            reason: "already locked".into(),
        },
        LockAvailability::Disabled => LockMenu::Ineligible {
            reason: "lock is off in settings".into(),
        },
        LockAvailability::AuthenticationUnavailable => LockMenu::Ineligible {
            reason: "authentication unavailable".into(),
        },
    }
}

fn current_os() -> Os {
    if cfg!(target_os = "windows") {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else {
        Os::Linux
    }
}

/// Where the gate and the page-load hook find the shell: set once by [`install`], read
/// without a lock.
#[derive(Clone, Default)]
pub struct ShellCell(Arc<OnceLock<Arc<Shell>>>, Arc<AtomicBool>);

impl ShellCell {
    fn get(&self) -> Option<&Arc<Shell>> {
        self.0.get()
    }

    /// Stores the coalesced pending startup-close fact (WI-954): a MAIN
    /// close that arrived before any shell was published leaves ONE
    /// intent here. `true` when THIS call set it.
    fn note_pending_close_quit(&self) -> bool {
        !self.1.swap(true, SeqCst)
    }

    /// Consumes the pending startup-close fact exactly once.
    fn take_pending_close_quit(&self) -> bool {
        self.1.swap(false, SeqCst)
    }

    /// Whether the pending startup-close fact is set (test readback).
    #[cfg(test)]
    pub(crate) fn pending_close_quit_is_set(&self) -> bool {
        self.1.load(SeqCst)
    }

    /// Publishes a shell into the cell directly (test-only form of
    /// `install`'s set), so a fixture can drive the event/install race
    /// through the REAL close-event code.
    #[cfg(test)]
    pub(crate) fn set_shell_for_test(&self, shell: Arc<Shell>) -> bool {
        self.0.set(shell).is_ok()
    }
}

/// `base` (`tauri::Builder::default()` in the app, the mock builder in tests) with every
/// command behind the lock gate, and the page-load hook that drops a reloaded page's
/// subscriptions. The shell comes later, through `cell` ([`install`]); until then every
/// command is refused as an internal error.
pub fn builder<R: Runtime>(base: tauri::Builder<R>, cell: ShellCell) -> tauri::Builder<R> {
    // WI-993: the foreground notification-authorization bridge is app
    // state — one per app, managed before any command can run: its one
    // ask-at-a-time flag and its platform-wired read/ask closures serve
    // every shell this builder starts, fixture and production alike.
    let base = base.manage(crate::notice_permission::Foreground::platform());
    let handler: Box<dyn Fn(Invoke<R>) -> bool + Send + Sync> = Box::new(tauri::generate_handler![
        commands::app_info,
        commands::settings_get,
        commands::settings_set,
        commands::lock_status,
        commands::lock_now,
        commands::unlock,
        commands::unlock_with_password,
        commands::activity,
        commands::quit,
        commands::op_list,
        commands::op_subscribe,
        commands::op_unsubscribe,
        commands::op_cancel,
        commands::op_discard,
        commands::op_execute,
        commands::window_ready,
        commands::theme_apply,
        commands::target_list,
        commands::target_show,
        commands::ssh_key_candidates,
        commands::ssh_key_inspect,
        commands::toolchain_status,
        commands::whoami,
        commands::op_start_verify_token,
        commands::op_start_machine_catalogue,
        commands::op_start_region_latencies,
        commands::op_start_doctor,
        commands::op_start_whoami,
        commands::op_plan_target_add,
        commands::op_plan_target_renew,
        commands::op_plan_target_use,
        commands::op_plan_target_rename,
        commands::op_plan_target_remove,
        commands::op_plan_target_machine,
        commands::target_draft_discard,
        commands::lock_info,
        commands::op_plan_lock_on,
        commands::op_confirm_recovery_key,
        commands::copy_recovery_key,
        commands::op_recovery_key_saved,
        commands::op_plan_lock_finish,
        commands::op_plan_lock_off,
        commands::op_plan_slot_remove,
        commands::lock_on_ways,
        commands::op_plan_slot_add,
        commands::op_slot_material,
        commands::op_plan_rekey,
        commands::op_plan_recovery,
        commands::op_key_change_open,
        commands::op_key_change_answer,
        // D.5 live reads (WI-813): the page's own reads and their cancels.
        // WI-1053 adds the D.6 app list beside them, the same path; WI-1057
        // adds one exact registration's status (an optional workload pick),
        // the selectors riding the arguments.
        commands::cluster_status,
        commands::cluster_top,
        commands::platform_show,
        commands::app_list,
        commands::app_status,
        // D.7 (WI-1180): the Approvals tab's two read-only reads — the whole
        // MigrationPlans list, and one exact plan's detail at its exact
        // namespace+name — the same dispatch reservation and registry
        // interest as the reads beside them. No decision command exists
        // here.
        commands::migration_plans,
        commands::migration_plan,
        commands::data_db_list,
        commands::data_db_status,
        commands::data_volume_list,
        commands::data_volume_status,
        commands::data_secret_list,
        commands::data_repo_creds_list,
        commands::data_repo_creds_show,
        commands::network_ip,
        commands::network_domains_list,
        commands::network_egress_show,
        commands::backup_status,
        // D.6 (WI-1081): the Add wizard's one local source inspection — the
        // chosen folder (and its optional remote) riding the arguments, the
        // same dispatch reservation and registry interest as the reads beside
        // it, answered about no cluster at all.
        commands::add_source_inspect,
        // D.6 (WI-1131): the Validate door's one local read — the explicitly
        // selected folder or `.cue` file riding the arguments, the same
        // dispatch reservation and registry interest as the reads beside it,
        // answered about no cluster at all.
        commands::app_validate,
        // D.6 (WI-1163): the Add form's one target-hints read — the named
        // target riding the arguments, the same dispatch reservation and
        // registry interest as the reads beside it; its typed answer carries
        // each half's honest arm (declared/unset/denied/unknown), and an
        // unavailable half is part of the answer — never the command's error
        // and never a prerequisite of the Add prepare.
        commands::app_add_hints,
        commands::read_cancel,
        // D.5 node, notifier and inbox (WI-813): the existing operation lifecycle
        // for the node read; the one exclusive service for the notifier's.
        commands::op_start_node_status,
        // D.6 (WI-1065): the application-logs operation, the same existing
        // operation lifecycle and the same foreground-ticket rules — one
        // synchronous wrapper, the executor's real Core read.
        commands::op_start_app_logs,
        // D.6 (WI-1070): the application-open operation — the real managed
        // port-forward over the same lifecycle, fence and cancel rules, its
        // typed readiness fact crossing as an operation event only while the
        // operation's own foreground admission stands.
        commands::op_start_app_open,
        // D.6 (WI-1085): the Add wizard's registration prepare — the exact
        // user-editable form riding the arguments, the native gate refusing
        // an unsupported form before any Git or cluster action, and the
        // typed answer holding the bounded review the page confirms once.
        commands::op_start_app_add_prepare,
        // D.6 (WI-1099): the Remove confirmation's prepare — the four
        // user-facing choices riding the arguments, the core's typed
        // refusals, and the typed answer holding the DESTRUCTIVE review the
        // page confirms once (the gesture asked inside op_execute).
        commands::op_start_app_remove_prepare,
        // D.6 (WI-1106): the Restart confirmation's prepare — the three
        // user-facing choices riding the arguments (the every-vs-one choice
        // REQUIRED, unknown fields refused at the form and the variant), the
        // core's typed refusals, and the typed answer holding the BOUNDED
        // review the page confirms once by op_execute (a bounded restart
        // asks no destructive owner gesture).
        commands::op_start_app_restart_prepare,
        commands::op_start_app_rotate_credentials_prepare,
        // D.6 (WI-1115): the Rollback confirmation's prepare — the four
        // user-facing choices riding the arguments (the two closed choices
        // REQUIRED, unknown fields refused at the form and each variant),
        // the core's typed refusals, and the typed answer holding the
        // BOUNDED Git-or-pin review the page confirms once by op_execute
        // (a bounded rollback asks no destructive owner gesture).
        commands::op_start_app_rollback_prepare,
        // D.6 (WI-1123): the Unpin confirmation's prepare — the three
        // user-facing choices riding the arguments (the workload REQUIRED,
        // unknown fields refused at the form, an omitted or null child
        // refused, a blank child never a default selection), the measured
        // already-unpinned no-op and the core's typed refusals holding
        // nothing runnable, and the typed answer holding the BOUNDED
        // release review the page confirms once by op_execute (a bounded
        // release asks no destructive owner gesture).
        commands::op_start_app_unpin_prepare,
        // D.7 (WI-1185): the MigrationPlan approval's prepare — the
        // explicitly selected target and the exact list row's
        // namespace+name, the typed answer holding the reviewed content and
        // the held bounded review the page confirms once by `op_execute`
        // (its gesture is the OS's, kept even when the store's secret is
        // offered), while every typed refusal holds nothing runnable.
        commands::op_start_migration_approve_prepare,
        commands::op_start_migration_reject_prepare,
        commands::op_start_db_create_prepare,
        commands::op_start_db_remove_prepare,
        commands::op_start_volume_create_prepare,
        commands::op_start_volume_remove_prepare,
        commands::op_start_secret_seal_prepare,
        commands::op_start_secret_remove_prepare,
        commands::op_start_repo_creds_add_prepare,
        commands::op_start_repo_creds_rotate_prepare,
        commands::op_start_repo_creds_remove_prepare,
        commands::op_start_domain_add_prepare,
        commands::op_start_domain_remove_prepare,
        commands::op_start_cert_import_prepare,
        commands::op_start_firewall_toggle_prepare,
        commands::op_start_egress_set_prepare,
        commands::op_start_platform_recheck,
        commands::op_start_platform_upgrade_prepare,
        commands::op_start_platform_freeze_prepare,
        commands::op_start_platform_unfreeze_prepare,
        commands::op_start_platform_rescue_prepare,
        commands::op_start_platform_autoscale_set_prepare,
        commands::op_start_platform_env_set_prepare,
        commands::op_start_backup_list,
        commands::op_start_backup_show,
        commands::op_start_backup_enable_prepare,
        commands::op_start_backup_disable_prepare,
        commands::op_start_backup_set_prepare,
        commands::op_start_backup_run_prepare,
        commands::op_start_backup_create_prepare,
        commands::op_start_backup_export_prepare,
        commands::op_start_backup_check_prepare,
        commands::op_start_backup_unlock_prepare,
        commands::op_start_backup_prune_prepare,
        commands::op_start_backup_restore_prepare,
        commands::target_access_status,
        commands::op_start_lifecycle_up_prepare,
        commands::op_start_lifecycle_apply_prepare,
        commands::op_start_lifecycle_destroy_prepare,
        commands::op_start_lifecycle_import_prepare,
        commands::op_start_lifecycle_bootstrap_prepare,
        commands::op_start_lifecycle_kubeconfig,
        commands::op_start_lifecycle_argocd_creds,
        commands::op_start_lifecycle_open_argocd,
        commands::op_start_node_prep_prepare,
        commands::clear_secret_clipboard,
        // D.6 (WI-1089): the Add wizard's LOCAL Generate surface — the one
        // shared runtime detection beside the registry's closed choices, and
        // the local manifest preparation holding the reviewed Generate plan
        // (confirmed once by the existing op_execute). Both async on the
        // blocking pool (the prepare spawns real git children), their consent
        // fence captured in the dispatch prologue, and answered about a
        // folder, never a cluster — separate from the registration prepare.
        commands::add_scaffold_suggest,
        commands::add_scaffold_prepare,
        commands::scaffold_prepare,
        commands::notifier_info,
        commands::notifier_set_target,
        commands::inbox_list,
        commands::inbox_mark,
        commands::inbox_mark_all_read,
        // The tray (WI-951): the cached read and the first-close notice's
        // reply. Both are allowed while locked so the first-close notice
        // remains usable outside the unlocked shell.
        commands::tray_info,
        commands::tray_notice_reply,
        // The mounted Notice consumer's readiness handshake (WI-953):
        // MAIN-only, answered while locked, stale ids refused fail-closed.
        commands::tray_notice_prepare,
        commands::tray_notice_ready,
        commands::tray_notice_revoke,
        // The foreground notification-authorization pair (WI-993):
        // MAIN-only, answered to the unlocked window only — the read
        // never asks, the ask single-flights the OS prompt under its own
        // guards. The introduction take beside them (WI-997) is the
        // once-per-installation offer's persistence: no OS service, the
        // store's own marker.
        commands::notice_permission_read,
        commands::notice_permission_request,
        commands::notice_permission_introduction_take,
        commands::update_check,
        commands::update_install,
    ]);
    let gate = cell.clone();
    let focus = cell.clone();
    base.invoke_handler(move |invoke| {
        // One gate for all commands; live reads carry its original admission.
        if let Err(e) = admit_command(&gate, invoke.message.command(), invoke.message.payload()) {
            invoke.resolver.reject(e);
            return true;
        }
        handler(invoke)
    })
    .on_page_load(move |webview, payload| {
        // A reload or a navigation: the old page's channels are dead.
        if payload.event() == PageLoadEvent::Started {
            if let Some(shell) = cell.get() {
                shell.ops.drop_subscribers_of(webview.label());
                // WI-813: the old page's live reads end with its channels — a
                // reload never leaves an answer coming for nobody.
                shell.page_reads.cancel_all();
                // WI-953: the readiness generation retires synchronously on
                // the SAME close leaf for the MAIN page only.
                page_load_started(shell, webview.label());
            }
        }
    })
    .on_window_event(move |window, event| {
        // WI-954: the MAIN window's close is intercepted FIRST —
        // destruction is prevented synchronously and unconditionally,
        // shell or no shell; the admission and the quit-scheduling rules
        // live in `main_window_close_event`. Every other window keeps
        // the default destruction.
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            if window.label() == crate::window::MAIN {
                main_window_close_event(window.app_handle(), &focus, move || api.prevent_close());
            }
        }
        // D.4a T74: the store may have been locked or put back in files from a terminal
        // while the window was away; the re-read runs off the main thread.
        if matches!(event, tauri::WindowEvent::Focused(true)) {
            if let Some(shell) = focus.get() {
                shell.recheck_later();
            }
        }
        // WI-814 (§4.12, B81): the frozen window-visibility event, on the events that
        // can accompany a visibility or minimize change. The facts are asked of the
        // window afresh and the focus itself is in no payload: a focus loss publishes
        // the unchanged facts — `visible` still true — and pauses no mounted read.
        if matches!(
            event,
            tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Resized(_)
        ) {
            // The event names the window; the facts live on its webview window.
            if let Some(main) = window.get_webview_window(window.label()) {
                crate::window_visibility::publish_on(&main, "a window event");
            }
        }
    })
}

/// The MAIN page's load started (WI-953): the readiness generation
/// retires synchronously on the SAME close leaf — every registration and
/// any outstanding close pipeline die with the old page, before any
/// new-page JavaScript can exist. A queued old id-carrying invoke is
/// fenced by the leaf's id+generation match; the only possible late
/// id-less prepare mints into the NEW generation, unready and bounded by
/// the one-current slot. A non-MAIN webview's lifecycle cannot affect
/// the tray's readiness. The payloadless hint is emitted only when a
/// live pipeline was really killed, outside every guard. Answers whether
/// a live pipeline was actually cleared, for the fixtures' assertions.
pub(crate) fn page_load_started(shell: &Shell, webview_label: &str) -> bool {
    if webview_label != crate::window::MAIN {
        return false;
    }
    let killed = shell.close_leaf().retire_readiness_page();
    if killed {
        (shell.extras.on_tray_invalidation)();
    }
    killed
}

/// The opener plugin as the app uses it: `open_url`, which the capability scopes to the app's
/// links and the install pages the core's tool specs name, exactly as written (pinned in
/// tests/ipc_mock.rs). No injected script: the plugin's default would also open any
/// `<a target="_blank">`, or a link clicked with Ctrl or Shift, in the browser on its own, a way
/// out the page never needs (its links go through `open_url`) and an injected link could use.
pub fn opener_plugin<R: Runtime>() -> impl tauri::plugin::Plugin<R> {
    tauri_plugin_opener::Builder::new()
        .open_js_links_on_click(false)
        .build()
}

/// Open a validated loopback URL through the native opener plugin when registered.
/// Returns `false` cleanly when the plugin is absent (e.g. mock test rigs) so tests never
/// launch a host browser; lives here so `commands.rs` obeys `tests/plugin_guard.rs`.
pub fn open_local_url<R: Runtime>(app: &AppHandle<R>, url: &str) -> bool {
    use tauri_plugin_opener::OpenerExt;
    if app.try_state::<tauri_plugin_opener::Opener<R>>().is_none() {
        return false;
    }
    app.opener().open_url(url, None::<&str>).is_ok()
}

/// The clipboard plugin. The capability grants `write_text` alone: the app copies a report or a
/// command out, and never reads what another program put on the clipboard (D.3 overview R11).
pub fn clipboard_plugin<R: Runtime>() -> impl tauri::plugin::Plugin<R> {
    tauri_plugin_clipboard_manager::init()
}

fn guard(cell: &ShellCell, command: &str) -> Result<(), DesktopError> {
    match cell.get() {
        Some(shell) => shell.lock.guard(command),
        None => Err(DesktopError::Internal(
            "the shell has not started yet".into(),
        )),
    }
}

/// A live read's arguments as the wire carries them, validated WHOLE at the
/// reservation: the page's own read id and the target it names. A shape that does
/// not parse reserves nothing — the command's own parser refuses it, and no entry
/// can outlive an invoke the command will never run.
#[derive(Deserialize)]
struct LiveReadArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    #[serde(rename = "target")]
    _target: String,
}

/// `app_status`'s own wire shape (WI-1057): the registration is required — the
/// reservation keeps the wrapper's invariant (only a shape the command will run
/// owns an id), so a registration-less invoke reserves nothing and the command's
/// own parser refuses it. The workload pick is optional on the wire, exactly as
/// the command reads it.
#[derive(Deserialize)]
struct AppStatusArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    #[serde(rename = "target")]
    _target: String,
    #[allow(dead_code)]
    registration: String,
    #[serde(rename = "workload")]
    _workload: Option<String>,
}

/// `migration_plan`'s own wire shape (D.7, WI-1180): the exact namespace AND name are
/// required — the reservation keeps the wrapper's invariant (only a shape the command
/// will run with reserves an id); the command's own parser refuses the rest.
#[derive(Deserialize)]
struct MigrationPlanArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    #[serde(rename = "target")]
    _target: String,
    #[allow(dead_code)]
    namespace: String,
    #[allow(dead_code)]
    name: String,
}

#[derive(Deserialize)]
struct RepoCredsShowArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    #[serde(rename = "target")]
    _target: String,
    #[serde(rename = "name")]
    _name: String,
}

/// `add_source_inspect`'s own wire shape (D.6, WI-1081): the chosen folder is
/// required — the reservation keeps the wrapper's invariant (only a shape the
/// command will run owns an id), so a path-less invoke reserves nothing and the
/// command's own parser refuses it. The remote is optional on the wire, exactly
/// as the command reads it (`origin` when omitted).
#[derive(Deserialize)]
struct AddSourceInspectArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    path: String,
    #[serde(rename = "remote")]
    _remote: Option<String>,
}

/// `app_validate`'s own wire shape (D.6, WI-1131): the selected source is
/// required — the reservation keeps the wrapper's invariant (only a shape the
/// command will run with owns an id), so a path-less invoke reserves nothing
/// and the command's own parser refuses it.
#[derive(Deserialize)]
struct AppValidateArgs {
    #[serde(rename = "readId")]
    read_id: ReadId,
    path: String,
}

/// `add_scaffold_suggest`'s wire shape (D.6, WI-1089): the chosen folder plus
/// the page's own owner id — only a shape the command will run with reserves.
#[derive(Deserialize)]
struct AddScaffoldSuggestArgs {
    folder: String,
    #[serde(rename = "readId")]
    read_id: ReadId,
}

/// `add_scaffold_prepare`'s wire shape (D.6, WI-1089): the WHOLE wizard
/// choices object ([`LocalScaffoldArgs`] — folder, slug, name, namespace,
/// needs) plus the owner id. A choices object that is missing or malformed
/// reserves nothing — the command's own parser refuses it, and no entry can
/// outlive an invoke the command will never run.
#[derive(Deserialize)]
struct AddScaffoldPrepareArgs {
    args: LocalScaffoldArgs,
    #[serde(rename = "readId")]
    read_id: ReadId,
}

/// `scaffold_prepare`'s wire shape (D.6, WI-1134): the WHOLE standalone
/// choices object ([`StandaloneScaffoldArgs`] — folder, closed Create/
/// Replace intent, slug, name, namespace, needs) plus the owner id. A
/// choices object that is missing or malformed reserves nothing — the
/// command's own parser refuses it, and no entry can outlive an invoke the
/// command will never run.
#[derive(Deserialize)]
struct ScaffoldPrepareArgs {
    args: StandaloneScaffoldArgs,
    #[serde(rename = "readId")]
    read_id: ReadId,
}

/// Capture before the lock gate, reserve after it, then demand that same stamp
/// at the registry join. Even a whole lock/unlock between gate and reservation
/// cannot admit the old request under a new stamp. The lock's refusal has priority
/// over the captured fence verdict; malformed arguments never own an id.
fn admit_command(cell: &ShellCell, command: &str, payload: &InvokeBody) -> Result<(), UiError> {
    const RESERVED: [&str; 24] = [
        "cluster_status",
        "cluster_top",
        "platform_show",
        "app_list",
        "app_status",
        "app_add_hints",
        // D.7 (WI-1180): the Approvals tab's two read-only reads ride the same
        // reservation-at-dispatch discipline as every live read beside them.
        "migration_plans",
        "migration_plan",
        "data_db_list",
        "data_db_status",
        "data_volume_list",
        "data_volume_status",
        "data_secret_list",
        "data_repo_creds_list",
        "data_repo_creds_show",
        "network_ip",
        "network_domains_list",
        "network_egress_show",
        "backup_status",
        "add_source_inspect",
        "app_validate",
        "add_scaffold_suggest",
        "add_scaffold_prepare",
        "scaffold_prepare",
    ];
    if !RESERVED.contains(&command) {
        return guard(cell, command).map_err(|error| error.to_ui());
    }
    let Some(shell) = cell.get() else {
        return guard(cell, command).map_err(|error| error.to_ui());
    };
    let captured = shell.reads.foreground_ticket();
    #[cfg(test)]
    {
        let hook = shell.before_live_gate.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(shell);
        }
    }
    guard(cell, command).map_err(|error| error.to_ui())?;
    let stamp = match captured {
        Ok(stamp) => stamp,
        // The fence's exact refusal and the lock's own answer, at the boundary.
        Err(crate::read_registry::JoinError::Refused(refused)) => return Err(refused),
        Err(crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale) => {
            return Err(crate::read_commands::closed(shell));
        }
    };
    let args = match payload {
        InvokeBody::Json(value) => match command {
            // The registration is part of the shape the command will run with
            // (WI-1057): a parse without it reserves nothing.
            "app_status" => {
                serde_json::from_value::<AppStatusArgs>(value.clone()).map(|args| LiveReadArgs {
                    read_id: args.read_id,
                    _target: args._target,
                })
            }
            // One exact plan's address is part of the shape the command will run
            // with (D.7, WI-1180): a parse without the namespace or the name
            // reserves nothing — the reservation can never outlive an invoke the
            // command would refuse.
            "migration_plan" | "data_db_status" | "data_volume_status" => {
                serde_json::from_value::<MigrationPlanArgs>(value.clone()).map(|args| {
                    LiveReadArgs {
                        read_id: args.read_id,
                        _target: args._target,
                    }
                })
            }
            "data_repo_creds_show" => serde_json::from_value::<RepoCredsShowArgs>(value.clone())
                .map(|args| LiveReadArgs {
                    read_id: args.read_id,
                    _target: args._target,
                }),
            // The chosen folder is part of the shape the command will run with
            // (WI-1081): a parse without it reserves nothing.
            "add_source_inspect" => serde_json::from_value::<AddSourceInspectArgs>(value.clone())
                .map(|args| LiveReadArgs {
                    read_id: args.read_id,
                    _target: args.path,
                }),
            // The selected source is part of the shape the command will run
            // with (WI-1131): a parse without it reserves nothing.
            "app_validate" => {
                serde_json::from_value::<AppValidateArgs>(value.clone()).map(|args| LiveReadArgs {
                    read_id: args.read_id,
                    _target: args.path,
                })
            }
            // The LOCAL Generate surface (WI-1089): the folder — and, for the
            // prepare, the WHOLE wizard choices object — is part of the shape
            // the command will run with: a parse without them reserves
            // nothing.
            "add_scaffold_suggest" => {
                serde_json::from_value::<AddScaffoldSuggestArgs>(value.clone()).map(|args| {
                    LiveReadArgs {
                        read_id: args.read_id,
                        _target: args.folder,
                    }
                })
            }
            "add_scaffold_prepare" => {
                serde_json::from_value::<AddScaffoldPrepareArgs>(value.clone()).map(|args| {
                    LiveReadArgs {
                        read_id: args.read_id,
                        _target: args.args.folder,
                    }
                })
            }
            // The STANDALONE scaffold's prepare (WI-1134): the folder — and
            // the WHOLE choices object with its closed intent — is part of
            // the shape the command will run with: a parse without them
            // reserves nothing.
            "scaffold_prepare" => {
                serde_json::from_value::<ScaffoldPrepareArgs>(value.clone()).map(|args| {
                    LiveReadArgs {
                        read_id: args.read_id,
                        _target: args.args.folder,
                    }
                })
            }
            _ => serde_json::from_value::<LiveReadArgs>(value.clone()),
        },
        InvokeBody::Raw(_) => Err(serde::de::Error::custom(
            "a live read's arguments arrive as JSON",
        )),
    };
    let Ok(args) = args else {
        // No well-formed read, no ownership: the command's own parser answers this.
        return Ok(());
    };
    // A ReadId crosses to JavaScript, so only a JS-safe integer owns a read:
    // an unsafe id reserves nothing, and the command refuses it as unowned.
    if args.read_id.0 > (1 << 53) - 1 {
        return Ok(());
    }
    shell
        .page_reads
        .reserve(args.read_id, stamp)
        .map_err(|why| UiError {
            code: Some(apprafter_desktop_ipc::errors::INTERNAL.to_string()),
            message: match why {
                crate::read_requests::ReserveError::Duplicate => format!(
                    "read {} is already running: cancel it first, or pick another id",
                    args.read_id.0
                ),
            },
            help: None,
            causes: Vec::new(),
            fields: Default::default(),
        })
}

/// Make `shell` the one the gate (through `cell`) and the commands (as state) use. Call it
/// once, after the app is built and before it runs.
pub fn install<R: Runtime>(
    app: &tauri::App<R>,
    cell: &ShellCell,
    shell: Arc<Shell>,
) -> Result<(), DesktopError> {
    cell.0
        .set(shell.clone())
        .map_err(|_| DesktopError::Internal("the shell was installed twice".into()))?;
    app.manage(shell.clone());
    // WI-954: a MAIN close that arrived before this publication stored
    // its coalesced intent in the cell. Consume it NOW, after the shell
    // is published, through the same capacity-one quit route. Both
    // orders lose nothing: the event side rechecks the publication
    // after storing (and takes the fact when it handles the close
    // itself), and this take is atomic — exactly one of the two sides
    // consumes it.
    if cell.take_pending_close_quit() {
        request_close_quit(app.handle(), &shell);
    }
    Ok(())
}

/// The lock hook's notice to the webview. No Rust-side listener exists for it, and none may
/// call into the lock machine: Tauri runs Rust listeners here, under the machine's lock.
pub fn emit_lock_changed<R: Runtime>(app: &AppHandle<R>, state: &LockState) {
    if let Err(e) = app.emit(LOCK_CHANGED, state.clone()) {
        tracing::warn!("{LOCK_CHANGED} was not delivered: {e}");
    }
}

/// A re-read's notice to the webview that the store changed ([`ShellExtras::on_store_change`]):
/// no payload, the page reads `app_info` again (D.4a F17). Called under no lock of the shell's.
pub fn emit_store_changed<R: Runtime>(app: &AppHandle<R>) {
    if let Err(e) = app.emit(STORE_CHANGED, ()) {
        tracing::warn!("{STORE_CHANGED} was not delivered: {e}");
    }
}

/// The notifier runtime's pulse notice (WI-812): no payload, the page asks
/// `notifier_info` when its handler lands. Sent by the runtime's own sink,
/// outside every guard.
pub fn emit_pulse_changed<R: Runtime>(app: &AppHandle<R>) {
    if let Err(e) = app.emit(PULSE_CHANGED, ()) {
        tracing::warn!("{PULSE_CHANGED} was not delivered: {e}");
    }
}

/// The notifier's inbox notice (WI-812): no payload, the page asks
/// `inbox_list`. Sent by the runtime's own sink, outside every guard.
pub fn emit_inbox_changed<R: Runtime>(app: &AppHandle<R>) {
    if let Err(e) = app.emit(INBOX_CHANGED, ()) {
        tracing::warn!("{INBOX_CHANGED} was not delivered: {e}");
    }
}

/// The notifier sink's tray routing (WI-926): a Pulse emits its payloadless
/// notice and THEN asks the tray's owned refresh; an Inbox only emits. The
/// runtime fires the returned sink outside every of its guards, so the ask
/// is the same guard-free leaf write the hooks make. Pure over its inputs:
/// `run` hands it the real AppHandle emitters, a headless fixture records
/// ones — the SAME closure either way, never a parallel route.
pub fn notifier_sink(
    pulse_emit: impl Fn() + Send + Sync + 'static,
    inbox_emit: impl Fn() + Send + Sync + 'static,
    wake: TrayWake,
) -> crate::notifier::runtime::NotifierSink {
    use crate::notifier::runtime::SinkEvent;
    Box::new(move |event| match event {
        SinkEvent::Pulse => {
            pulse_emit();
            wake.wake();
        }
        SinkEvent::Inbox => inbox_emit(),
    })
}

/// The tray's capability-change notice (WI-926): payloadless, the page asks
/// `tray_info` when its consumer lands (WI-898). Sent by the delivery's own
/// hint ONLY on an actual cached-capability change, outside every guard; the
/// WI-920 install wires that closure around an AppHandle alone — nothing
/// here reads capability or keeps a delivery reference.
pub fn emit_tray_changed<R: Runtime>(app: &AppHandle<R>) {
    if let Err(e) = app.emit(TRAY_CHANGED, ()) {
        tracing::warn!("{TRAY_CHANGED} was not delivered: {e}");
    }
}

/// The close-triggered Quit route (WI-954): ONE Shell-lifetime
/// capacity-one reservation, spent synchronously BEFORE anything is
/// scheduled and never reset, then the SAME shared close leaf retires
/// TERMINALLY right here — synchronously, while the quit task is still
/// queued — so no readiness registration, successor pipeline or other
/// close work can enter the leaf after this returns. A grant-minted
/// leaf is already terminal and the idempotent invalidation rewrites
/// nothing. This is scheduling, not a second quit authority: the
/// actual quit and its normal draining remain the EXISTING
/// [`quit`](crate::app::quit) (its real read-cancellation joins and
/// exactly-once `begin_quit`), run by at most one scheduled task. No
/// foreign effect happens under any leaf guard — the reservation, the
/// one-guard invalidation and the handle clones are all there is.
pub(crate) fn request_close_quit<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    if !shell.reserve_close_quit() {
        return;
    }
    shell.close_leaf().invalidate_terminal_entry();
    // `thread::spawn` consumes its closure: the degraded spawn-failure
    // fallback keeps its OWN handles, built before the spawn.
    let (task_app, task_shell) = (app.clone(), Arc::clone(shell));
    let task = Box::new(move || quit(&task_app, &task_shell));
    let (fallback_app, fallback_shell) = (app.clone(), Arc::clone(shell));
    let fallback = Box::new(move || quit(&fallback_app, &fallback_shell));
    shell.run_close_quit(task, fallback);
}

/// The MAIN window's CloseRequested event (WI-954): destruction is
/// prevented SYNCHRONOUSLY and unconditionally FIRST — before the shell
/// is even looked up — so the window never destructs on close, with or
/// without a shell. Without a shell the close intent is stored as the
/// cell's coalesced pending fact and the publication is rechecked right
/// after storing: an install racing this event is handled HERE (the
/// stored fact consumed atomically), otherwise `install` consumes it
/// when the shell arrives — both orders lose nothing, and exactly one
/// handling happens (the fact's take plus the shell's capacity-one
/// reservation are both one-shot). With the shell present the bounded
/// cache-only admission runs on this thread and every quit route goes
/// through [`request_close_quit`]. Deliberately no direct exit and no
/// drained claim on the missing-shell path: a close event is not a quit
/// request, and the intent is retained, not dropped. Non-MAIN windows
/// keep the default destruction.
pub(crate) fn main_window_close_event<R: Runtime>(
    app: &AppHandle<R>,
    cell: &ShellCell,
    prevent: impl FnOnce(),
) {
    prevent();
    if cell.get().is_none() {
        cell.note_pending_close_quit();
    }
    if let Some(shell) = cell.get() {
        cell.take_pending_close_quit();
        main_close_requested(app, shell);
    }
}

/// The installed shell's MAIN close admission (WI-954): the
/// coordinator's cache-only ask runs synchronously HERE — bounded
/// memory work under the leaf's own guard, no IO, no wait, and the
/// leaf is never held across a foreign call — while every fresh proof,
/// the persistence write and the main dispatch stay on the
/// coordinator's serialized actor. Every non-submitted receipt is this
/// fresh event's own single quit fallback through the capacity-one
/// reservation; stale asynchronous completions never reach this
/// function at all (the leaf's identity checks dispose of them inside
/// the actor).
pub(crate) fn main_close_requested<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    let Some(coordinator) = shell.close_coordinator() else {
        request_close_quit(app, shell);
        return;
    };
    if close_ask_needs_quit(coordinator.ask()) {
        request_close_quit(app, shell);
    }
}

/// The receipt→quit mapping (WI-954): everything except a submitted ask
/// and an already-consumed grant is this fresh event's quit fallback.
/// `Quit` needs nothing here — the adapter consumed the grant through
/// [`request_close_quit`] inside the ask itself. `Dead` covers both a
/// spent terminal latch (a quit is already underway; `begin_quit`
/// absorbs the repeat) and a generic refusal arm that minted no grant
/// (this event genuinely needs its fallback).
fn close_ask_needs_quit(receipt: crate::tray::close_core::policy::runtime::AskReceipt) -> bool {
    !matches!(
        receipt,
        crate::tray::close_core::policy::runtime::AskReceipt::Submitted
            | crate::tray::close_core::policy::runtime::AskReceipt::Quit
    )
}

/// Quit (see the module docs): returns at once; a `quit` thread waits for the running
/// operations and then exits. Only the first call does anything.
pub fn quit<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>) {
    if !shell.begin_quit() {
        return;
    }
    tracing::info!("quitting");
    tell_quitting(app, shell.ops.running());
    let spawned = thread::Builder::new().name("quit".into()).spawn({
        let (app, shell) = (app.clone(), shell.clone());
        move || drain_and_exit(&app, &shell)
    });
    if let Err(e) = spawned {
        tracing::error!("no thread to wait for running operations on ({e}); exiting at once");
        shell.drained.store(true, SeqCst);
        app.exit(0);
    }
}

/// Quit ([`quit`]) on the first of `signals` to arrive — the app passes
/// [`QUIT_SIGNALS`](crate::signals::QUIT_SIGNALS); [`crate::signals`] has the rules.
#[cfg(unix)]
pub fn quit_on_signals<R: Runtime>(
    app: &AppHandle<R>,
    shell: &Arc<Shell>,
    signals: &[std::os::raw::c_int],
) -> io::Result<()> {
    let (app, shell) = (app.clone(), shell.clone());
    crate::signals::on_quit_signals(signals, move |_| quit(&app, &shell))
}

/// A quit waiting for `running` operations tells the page ([`QUITTING`]), which shows that it
/// is stopping them rather than a window whose every command is refused. With none running it
/// exits at once, and nothing is said.
fn tell_quitting<R: Runtime>(app: &AppHandle<R>, running: usize) {
    if running == 0 {
        return;
    }
    let quitting = Quitting {
        running: u32::try_from(running).unwrap_or(u32::MAX),
        wait_ms: u64::try_from(STOP_BOUND.as_millis()).unwrap_or(u64::MAX),
    };
    if let Err(e) = app.emit(QUITTING, quitting) {
        tracing::warn!("{QUITTING} was not delivered: {e}");
    }
}

fn drain_and_exit<R: Runtime>(app: &AppHandle<R>, shell: &Shell) {
    if !shell.ops.cancel_all_and_wait(STOP_BOUND) {
        tracing::warn!(
            running = shell.ops.running(),
            "operations still running {STOP_BOUND:?} after the quit cancelled them; exiting"
        );
    }
    // On this thread, which holds nothing the watch's callback takes.
    shell.stop_session_watch();
    // WI-949: the explicit quit's one bounded tray observation — honest
    // per-variant logging, never a join, never a native completion claim.
    let _ = shell.tray_observe_exit(TRAY_EXIT_BUDGET);
    // The recovery key off the clipboard before the exit, waited for at most its bound.
    shell
        .clipboard
        .clear_within(crate::secret_clip::CLEAR_ON_QUIT);
    shell.drained.store(true, SeqCst);
    app.exit(0);
}

/// The run loop wants to exit (the last window closed, the OS asked, or [`quit`]'s own exit):
/// refused until the quit has waited for the running operations, then let through.
pub fn on_exit_requested<R: Runtime>(app: &AppHandle<R>, shell: &Arc<Shell>, api: &ExitRequestApi) {
    if shell.drained.load(SeqCst) {
        return;
    }
    api.prevent_exit();
    quit(app, shell);
}

/// Start the idle ticker (every [`IDLE_TICK`]: the lock's idle check and the sweep of
/// long-expired plans) and the output flusher (every [`FLUSH_TICK`] while an operation runs:
/// the output that waited long enough), each on a `std::thread` of its own — never an async
/// task: the lock hook they can set off drops plans and starts threads. While nothing runs the
/// flusher sleeps, so an idle app does not wake twenty times a second; [`Shell::execute`] wakes
/// it, and [`IDLE_TICK`] is its backstop. They stop once the event loop exits
/// ([`Shell::stop_tickers`]). An `Err` means no idle lock, so the app must not start.
pub fn start_tickers(shell: &Arc<Shell>) -> io::Result<()> {
    start_tickers_every(shell, IDLE_TICK)
}

/// [`start_tickers`], the idle ticker ticking, and both waiting while idle, every `idle`.
fn start_tickers_every(shell: &Arc<Shell>, idle: Duration) -> io::Result<()> {
    spawn_ticker("idle-ticker", idle, idle, shell, |_| true, idle_tick)?;
    spawn_ticker(
        "output-flusher",
        FLUSH_TICK,
        idle,
        shell,
        running,
        |shell| shell.ops.flush_due(),
    )
}

/// The idle ticker's work: lock once the idle time has passed, drop the plans one time to live
/// past their expiry, and the drafts past theirs, and re-read the store when `store.yaml` changed
/// (D.4a T74).
fn idle_tick(shell: &Shell) {
    shell.lock.tick();
    shell.recheck_if_changed();
    shell.ops.sweep();
    shell.drafts.sweep();
}

/// Remove the `kubeconfig-*` copies a gone process left in `context`'s runtime dir (by owner,
/// never by age: D.4a T44); how many went. A failure is a logged warning, never fatal: the next
/// start, and every doctor run, tries again.
pub fn sweep_runtime_dir(context: &Context) -> usize {
    use apprafter_core::runtime::sweep_stale;
    match sweep_stale(context) {
        Ok(removed) => {
            if removed > 0 {
                tracing::info!(removed, "removed stale kubeconfigs from the runtime dir");
            }
            removed
        }
        Err(e) => {
            tracing::warn!("the runtime dir could not be swept: {e}");
            0
        }
    }
}

/// Whether an operation runs: the output flusher has work.
fn running(shell: &Shell) -> bool {
    shell.ops.running() > 0
}

/// A ticker that calls `tick` every `every` while `active` holds, and otherwise sleeps until
/// it does (asked on a nudge, and at least every `backstop`: [`IDLE_TICK`] in the app).
fn spawn_ticker(
    name: &str,
    every: Duration,
    backstop: Duration,
    shell: &Arc<Shell>,
    active: fn(&Shell) -> bool,
    tick: fn(&Shell),
) -> io::Result<()> {
    let shell = shell.clone();
    let label = name.to_string();
    thread::Builder::new()
        .name(label.clone())
        .spawn(move || loop {
            if shell.stop.wait_until(backstop, || active(&shell)) {
                break;
            }
            if !active(&shell) {
                continue;
            }
            if shell.stop.wait(every) {
                break;
            }
            // One bad tick must not end the ticker, and with it every later auto-lock.
            if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(|| tick(&shell))) {
                tracing::error!("{label} panicked: {}", panic_message(&*payload));
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use apprafter_core::lock::limits::{DisplayKind, LimitClient};
    use apprafter_core::lock::UnlockWindow;
    use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
    use apprafter_core::secrets::SecretsMode;
    use apprafter_core::secrets::VaultRequest;
    use apprafter_core::vault::VAULT_FILE;
    use apprafter_core::{
        CancellationToken, Context, CoreError, Event, Outcome, PathSource, PlanClass, SecretString,
    };
    use apprafter_desktop_ipc::{
        errors, AuthInfo, AuthOutcome, AutoLock, CancelledBy, LockReason, LockState, OpEvent, OpId,
        OpState, Settings, UnavailableReason,
    };
    use apprafter_desktop_ipc::{SecretsInfo, SessionEvents};
    use apprafter_os_auth::{Listening, SessionEvent};
    use serde_json::json;

    use zeroize::Zeroizing;

    use super::Shell;
    use crate::auth::test_os::{self, Call, ScriptedOs};
    use crate::auth::{AuthPurpose, Authenticator, FakeAuthenticator, NoAuthenticator};
    use crate::drafts::DRAFT_TTL_MS;
    use crate::env::ToolSearchPath;
    use crate::errors::DesktopError;
    use crate::ops::test_clock::ManualClock;
    use crate::ops::test_wait::{within, YEAR};
    use crate::ops::{Clock, EventSink, Executor, PlanParts, PLAN_TTL_MS};
    use crate::read_interest::InterestClass;
    use crate::read_registry::{JoinError, Registry};
    use crate::settings::SettingsStore;

    const T0: u64 = 1_700_000_000_000;
    const LONG: Duration = Duration::from_secs(10);

    struct Rig {
        _dir: tempfile::TempDir,
        clock: Arc<ManualClock>,
        shell: Arc<Shell>,
        notified: Arc<Mutex<Vec<LockState>>>,
        /// What the page was told of the store, in order (D.4a F17).
        stores: Arc<Mutex<Vec<SecretsInfo>>>,
    }

    /// A shell over `root`, its settings in `dir`, every lock change and store notice recorded.
    fn rig_at(
        dir: tempfile::TempDir,
        root: std::path::PathBuf,
        settings: Settings,
        auth: Arc<dyn Authenticator>,
    ) -> Rig {
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store.set(settings).unwrap();
        let notified = Arc::new(Mutex::new(Vec::new()));
        let stores = Arc::new(Mutex::new(Vec::new()));
        let shell = {
            let notified = notified.clone();
            let told = stores.clone();
            Shell::new_with(
                store,
                auth,
                clock.clone(),
                Context::for_desktop(root, "http://127.0.0.1:9"),
                ToolSearchPath::known(Default::default(), PathSource::Explicit),
                false,
                super::ShellExtras {
                    on_store_change: Box::new(move |info: &SecretsInfo| {
                        told.lock().unwrap().push(info.clone());
                    }),
                    ..super::ShellExtras::default()
                },
                move |state| notified.lock().unwrap().push(state.clone()),
            )
        };
        assert!(shell.auth.settled(LONG), "the authenticator never answered");
        Rig {
            _dir: dir,
            clock,
            shell,
            notified,
            stores,
        }
    }

    fn rig(settings: Settings, auth: Arc<dyn Authenticator>) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        rig_at(dir, root, settings, auth)
    }

    fn unlocked_at_start() -> Settings {
        Settings {
            lock_on_start: false,
            ..Settings::default()
        }
    }

    fn fake() -> Arc<dyn Authenticator> {
        Arc::new(FakeAuthenticator::new())
    }

    fn plan(shell: &Shell, ran: &Arc<AtomicBool>) -> OpId {
        let ran = ran.clone();
        let exec: Executor = Box::new(move |_, _| {
            ran.store(true, SeqCst);
            Ok(Outcome::Completed { result: json!(0) })
        });
        shell
            .ops
            .register_plan(
                PlanParts::new(PlanClass::Bounded, "Upgrade", "upgrade"),
                exec,
            )
            .op_id
    }

    #[derive(Default)]
    struct Sink(Mutex<Vec<OpEvent>>);

    impl EventSink for Sink {
        fn send(&self, event: &OpEvent) -> bool {
            self.0.lock().unwrap().push(event.clone());
            true
        }

        fn webview(&self) -> &str {
            "main"
        }
    }

    #[test]
    fn locking_and_unlocking_each_drop_every_plan_and_notify_the_webview() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let ran = Arc::new(AtomicBool::new(false));
        let before_lock = plan(&r.shell, &ran);
        let state = r.shell.lock_now();
        assert!(state.locked);
        assert_eq!(state.reason, Some(LockReason::Manual));
        assert!(matches!(
            r.shell.ops.execute(before_lock, &FakeAuthenticator::new()),
            Err(DesktopError::PlanNotFound { .. })
        ));
        // A plan registered while locked (a command that passed the guard just before the
        // lock) goes with the unlock.
        let during_lock = plan(&r.shell, &ran);
        let state = r.shell.unlock().unwrap();
        assert!(!state.locked);
        assert!(matches!(
            r.shell.ops.execute(during_lock, &FakeAuthenticator::new()),
            Err(DesktopError::PlanNotFound { .. })
        ));
        assert!(!ran.load(SeqCst));
        let notified = r.notified.lock().unwrap().clone();
        assert_eq!(notified.len(), 2, "{notified:?}");
        assert!(notified[0].locked && !notified[1].locked);
    }

    fn stage(index: u32) -> OpEvent {
        OpEvent::Stage {
            index,
            total: 2,
            title: format!("step {index}"),
        }
    }

    /// Waits until `done` holds; a test that waits longer than `LONG` fails.
    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + LONG;
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// A plan whose operation reports stage 1 at once, then stage 2 and its end once the
    /// sender returned with its id sends.
    fn two_stages(shell: &Shell) -> (OpId, mpsc::Sender<()>) {
        let (next, wait) = mpsc::channel::<()>();
        let exec: Executor = Box::new(move |r, _| {
            r.report(Event::Stage {
                index: 1,
                total: 2,
                title: "step 1".into(),
            });
            let _ = wait.recv_timeout(LONG);
            r.report(Event::Stage {
                index: 2,
                total: 2,
                title: "step 2".into(),
            });
            Ok(Outcome::Completed { result: json!(2) })
        });
        let id = shell
            .ops
            .register_plan(
                PlanParts::new(PlanClass::Bounded, "Upgrade", "upgrade"),
                exec,
            )
            .op_id;
        (id, next)
    }

    fn finished() -> OpEvent {
        OpEvent::Finished {
            outcome: Outcome::Completed { result: json!(2) },
        }
    }

    #[test]
    fn a_lock_ends_every_subscription_and_a_page_catches_up_after_the_unlock() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let (id, next) = two_stages(&r.shell);
        let page = Arc::new(Sink::default());
        r.shell.execute(id, page.clone()).unwrap();
        wait_until("stage 1 reached the page", || {
            page.0.lock().unwrap().contains(&stage(1))
        });

        assert!(r.shell.lock_now().locked);
        // The operation runs on, and ends, while the app is locked.
        next.send(()).unwrap();
        wait_until("the operation ended", || r.shell.ops.running() == 0);
        assert_eq!(
            *page.0.lock().unwrap(),
            vec![stage(1)],
            "a locked page receives nothing"
        );

        r.shell.unlock().unwrap();
        // The page subscribes again, once: what it missed is in the replay.
        let again = Arc::new(Sink::default());
        let subscribed = r.shell.ops.subscribe(id, again).unwrap();
        assert_eq!(subscribed.replay, vec![stage(1), stage(2), finished()]);
        assert_eq!(*page.0.lock().unwrap(), vec![stage(1)], "never twice");
    }

    #[test]
    fn a_subscription_that_lands_while_locked_ends_with_the_unlock() {
        // `op_subscribe` passed the gate just before a lock, and its subscription landed after
        // the lock had ended every other: the unlock ends it, as the page subscribes afresh.
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let (id, next) = two_stages(&r.shell);
        let first = Arc::new(Sink::default());
        r.shell.execute(id, first.clone()).unwrap();
        // Step 1 is reported on the operation's own thread: wait for it, or it could land
        // between the raced subscription and the unlock and reach that sink legitimately.
        wait_until("step 1 was reported", || {
            !first.0.lock().unwrap().is_empty()
        });
        assert!(r.shell.lock_now().locked);
        let raced = Arc::new(Sink::default());
        r.shell.ops.subscribe(id, raced.clone()).unwrap();
        r.shell.unlock().unwrap();
        next.send(()).unwrap();
        wait_until("the operation ended", || r.shell.ops.running() == 0);
        assert!(raced.0.lock().unwrap().is_empty(), "{:?}", raced.0);
    }

    #[test]
    fn lock_now_with_the_lock_not_in_effect_reports_unlocked() {
        let r = rig(Settings::default(), Arc::new(NoAuthenticator));
        let state = r.shell.lock_now();
        assert!(!state.locked, "a lock nobody could open is no lock");
        assert!(r.notified.lock().unwrap().is_empty());
    }

    #[test]
    fn a_new_idle_time_tells_the_page_and_keeps_its_plans_and_subscriptions() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let ran = Arc::new(AtomicBool::new(false));
        let pending = plan(&r.shell, &ran);
        let page = Arc::new(Sink::default());
        r.shell.ops.subscribe(pending, page.clone()).unwrap();
        let five = Settings {
            auto_lock: AutoLock::Min5,
            ..unlocked_at_start()
        };
        r.shell.set_settings(five).unwrap();
        let heard = r.notified.lock().unwrap().clone();
        assert_eq!(
            heard.len(),
            1,
            "the page heard of it from the save: {heard:?}"
        );
        assert_eq!((heard[0].auto_lock_minutes, heard[0].seq), (Some(5), 1));
        assert_eq!(r.shell.lock.state(), heard[0]);
        assert!(page.0.lock().unwrap().is_empty(), "nothing ended");
        r.shell.execute(pending, page.clone()).unwrap();
        wait_until("the plan ran", || ran.load(SeqCst));
    }

    #[test]
    fn settings_go_through_the_lock_machine_and_the_file() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let never = Settings {
            auto_lock: AutoLock::Never,
            ..unlocked_at_start()
        };
        assert_eq!(r.shell.set_settings(never.clone()).unwrap(), never);
        assert_eq!(r.shell.settings.get(), never);
        assert_eq!(r.shell.lock.state().auto_lock_minutes, None);

        // Without an authenticator the lock cannot be switched on, and nothing is saved.
        let r = rig(
            Settings {
                lock_enabled: false,
                ..Settings::default()
            },
            Arc::new(NoAuthenticator),
        );
        let err = r.shell.set_settings(Settings::default()).unwrap_err();
        assert!(
            matches!(err, DesktopError::AuthUnavailable { .. }),
            "{err:?}"
        );
        assert!(!r.shell.settings.get().lock_enabled);
    }

    #[test]
    fn app_info_names_this_build_and_its_authenticator() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let info = r.shell.app_info();
        assert_eq!(info.desktop_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.core_version, apprafter_core::VERSION);
        assert_eq!(info.auth, NoAuthenticator.info());
        assert!(!info.test_build);
        assert!(!info.account.is_empty() && !info.host.is_empty());
        assert_eq!(info.settings_notice, None);
        // The rig's store is in files (D.4a §3.14, T74).
        assert_eq!(
            info.secrets,
            apprafter_desktop_ipc::SecretsInfo {
                mode: apprafter_core::secrets::SecretsMode::Files,
                slots: Vec::new(),
                protected: false,
                store: r.shell.context.config_root().display().to_string(),
                problem: None,
                hello_here: false,
                only_recovery_here: false,
                rotation_running: false,
            }
        );
    }

    /// D.4a T74: app_info reads store.yaml — a locked store's mode, slots and protection.
    #[test]
    fn app_info_reads_where_the_store_keeps_its_secrets() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        apprafter_core::secrets::testing::locked_store(r.shell.context.config_root(), &[]);
        let info = r.shell.app_info();
        assert_eq!(
            info.secrets.mode,
            apprafter_core::secrets::SecretsMode::Locked
        );
        assert_eq!(
            info.secrets.slots,
            vec![apprafter_core::secrets::LockSlotKind::RecoveryKey]
        );
        assert!(info.secrets.protected && info.secrets.problem.is_none());
    }

    #[test]
    fn the_settings_reach_the_authenticator_at_start_and_after_every_save() {
        let os = ScriptedOs::new(FakeAuthenticator::new().info(), AuthOutcome::Verified);
        let (auth, calls) = test_os::system(os);
        let no_hello = Settings {
            hello: false,
            ..unlocked_at_start()
        };
        let r = rig(no_hello.clone(), auth);
        let hellos = || -> Vec<bool> {
            calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|call| match call {
                    Call::Hello(on) => Some(*on),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(hellos(), [false], "at start");
        r.shell.set_settings(unlocked_at_start()).unwrap();
        assert_eq!(hellos(), [false, true], "after the save");

        // A save the lock machine refuses reaches nothing.
        let reason = UnavailableReason::NotConfigured;
        let (auth, calls) = test_os::system(ScriptedOs::new(
            AuthInfo {
                available: false,
                method: None,
                unavailable: Some(reason),
                biometrics_choice: false,
                password_field: false,
            },
            AuthOutcome::Unavailable { reason },
        ));
        let off = Settings {
            lock_enabled: false,
            ..no_hello
        };
        let r = rig(off, auth);
        assert!(r.shell.set_settings(Settings::default()).is_err());
        let said: Vec<Call> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| matches!(call, Call::Hello(_)))
            .cloned()
            .collect();
        assert_eq!(said, [Call::Hello(false)], "only the start's");
    }

    /// Answers `info` with a password field once `field` is set.
    struct Changes {
        field: AtomicBool,
    }

    impl Authenticator for Changes {
        fn info(&self) -> AuthInfo {
            AuthInfo {
                password_field: self.field.load(SeqCst),
                ..FakeAuthenticator::new().info()
            }
        }

        fn verify(&self, _purpose: &AuthPurpose, _cancel: &CancellationToken) -> AuthOutcome {
            AuthOutcome::Verified
        }
    }

    #[test]
    fn app_info_says_what_the_authenticator_says_now() {
        // A polkit dialog that found no agent moves Linux to the password field: the page reads
        // app_info again and must see it.
        let auth = Arc::new(Changes {
            field: AtomicBool::new(false),
        });
        let r = rig(unlocked_at_start(), auth.clone());
        assert!(!r.shell.app_info().auth.password_field);
        auth.field.store(true, SeqCst);
        assert!(r.shell.app_info().auth.password_field);
    }

    #[test]
    fn the_password_unlock_answers_the_state_it_left() {
        let auth = Arc::new(FakeAuthenticator::new().with_password("open sesame".to_owned()));
        auth.saying(&["Authentication failure"]);
        let r = rig(Settings::default(), auth);
        let refusal = r
            .shell
            .unlock_with_password(Zeroizing::new("guess".into()))
            .unwrap_err();
        assert_eq!(
            refusal.to_ui().fields["messages"],
            json!(["Authentication failure"])
        );
        let state = r
            .shell
            .unlock_with_password(Zeroizing::new("open sesame".into()))
            .unwrap();
        assert!(!state.locked);
        assert_eq!(state, r.shell.lock.state());
        assert_eq!(r.notified.lock().unwrap().clone(), [state]);
    }

    #[test]
    fn execute_follows_the_plan_and_a_failed_try_leaves_no_sink_behind() {
        let auth = Arc::new(FakeAuthenticator::new());
        let r = rig(unlocked_at_start(), auth.clone());
        let ran = Arc::new(AtomicBool::new(false));
        let view = r.shell.ops.register_plan(
            PlanParts::new(PlanClass::Destructive, "Remove", "delete"),
            {
                let ran = ran.clone();
                Box::new(move |_, _| {
                    ran.store(true, SeqCst);
                    Ok(Outcome::Completed { result: json!(1) })
                })
            },
        );
        auth.then(AuthOutcome::Busy);
        let first = Arc::new(Sink::default());
        let err = r.shell.execute(view.op_id, first.clone()).unwrap_err();
        assert!(matches!(err, DesktopError::AuthBusy), "{err:?}");
        let second = Arc::new(Sink::default());
        r.shell.execute(view.op_id, second.clone()).unwrap();
        let deadline = Instant::now() + LONG;
        while second.0.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "the op never ended");
            thread::sleep(Duration::from_millis(2));
        }
        assert!(ran.load(SeqCst));
        assert!(
            first.0.lock().unwrap().is_empty(),
            "the busy try's sink was unsubscribed"
        );
        assert!(matches!(
            second.0.lock().unwrap().as_slice(),
            [OpEvent::Finished { .. }]
        ));
    }

    /// An unlock prompt that stays open until the test answers it, and says when it opened.
    struct HeldPrompt {
        opened: Mutex<mpsc::Sender<()>>,
        answer: Mutex<mpsc::Receiver<AuthOutcome>>,
    }

    impl Authenticator for HeldPrompt {
        fn info(&self) -> AuthInfo {
            FakeAuthenticator::new().info()
        }

        fn verify(&self, _purpose: &AuthPurpose, _cancel: &CancellationToken) -> AuthOutcome {
            let _ = self.opened.lock().unwrap().send(());
            self.answer
                .lock()
                .unwrap()
                .recv_timeout(LONG)
                .unwrap_or(AuthOutcome::Cancelled {
                    by: CancelledBy::App,
                })
        }
    }

    #[test]
    fn a_quit_closes_the_unlock_prompt_drops_plans_and_starts_nothing_new() {
        let (opened_tx, opened) = mpsc::channel();
        let (answer, answer_rx) = mpsc::channel();
        let prompt = Arc::new(HeldPrompt {
            opened: Mutex::new(opened_tx),
            answer: Mutex::new(answer_rx),
        });
        let r = rig(Settings::default(), prompt);
        assert!(r.shell.lock.state().locked);
        let ran = Arc::new(AtomicBool::new(false));
        let pending = plan(&r.shell, &ran);
        let sink = Arc::new(Sink::default());
        r.shell.ops.subscribe(pending, sink.clone()).unwrap();
        let unlocking = {
            let shell = r.shell.clone();
            thread::spawn(move || shell.unlock())
        };
        opened.recv_timeout(LONG).expect("the unlock prompt opened");

        assert!(r.shell.begin_quit());
        assert!(!r.shell.begin_quit(), "a quit begins once");
        answer.send(AuthOutcome::Verified).unwrap();
        let unlocked = unlocking.join().unwrap();
        assert!(
            matches!(unlocked, Err(DesktopError::AuthCancelled)),
            "a yes after the quit began does not unlock: {unlocked:?}"
        );
        assert!(r.shell.lock.state().locked);
        assert_eq!(
            *sink.0.lock().unwrap(),
            vec![OpEvent::Failed {
                error: DesktopError::Closing.to_ui()
            }],
            "the plan's page heard why"
        );
        assert!(matches!(
            r.shell.ops.execute(pending, &FakeAuthenticator::new()),
            Err(DesktopError::PlanNotFound { .. })
        ));
        let after = plan(&r.shell, &ran);
        let err = r
            .shell
            .ops
            .execute(after, &FakeAuthenticator::new())
            .unwrap_err();
        assert_eq!(err.to_ui().code.as_deref(), Some(errors::CLOSING));
        assert!(!ran.load(SeqCst));
    }

    /// A running operation that ignores its token until `release` sends; `tripped` hears when
    /// the token trips.
    struct Stubborn {
        id: OpId,
        tripped: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
    }

    fn stubborn(shell: &Shell, page: Arc<Sink>) -> Stubborn {
        let (tripped_tx, tripped) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let exec: Executor = Box::new(move |_, token| {
            let _registration = token.on_cancel(move || {
                let _ = tripped_tx.send(());
            });
            let _ = released.recv_timeout(LONG);
            Ok(Outcome::Completed {
                result: json!("ignored the token"),
            })
        });
        let id = shell
            .ops
            .register_plan(
                PlanParts::new(PlanClass::Bounded, "Upgrade", "upgrade"),
                exec,
            )
            .op_id;
        shell.execute(id, page).unwrap();
        Stubborn {
            id,
            tripped,
            release,
        }
    }

    #[test]
    fn an_exit_the_os_forced_quits_and_waits_its_short_bound_for_a_stubborn_op() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let page = Arc::new(Sink::default());
        let op = stubborn(&r.shell, page.clone());
        let ran = Arc::new(AtomicBool::new(false));
        let pending = plan(&r.shell, &ran);

        {
            let shell = r.shell.clone();
            within("the exit", move || shell.on_exit());
        }
        // It waited with its short bound, and no other, and gave up: the op ends only once let
        // go, below (GOTCHA-332: the record, not the clock).
        assert_eq!(r.shell.ops.stop_bounds(), [super::FORCED_STOP_BOUND]);
        assert_eq!(super::FORCED_STOP_BOUND, Duration::from_secs(3));
        op.tripped
            .recv_timeout(LONG)
            .expect("the exit tripped the operation's token");

        // The quit began: the plans are gone, nothing new starts, no unlock prompt opens.
        assert!(matches!(
            r.shell.ops.execute(pending, &FakeAuthenticator::new()),
            Err(DesktopError::PlanNotFound { .. })
        ));
        let after = plan(&r.shell, &ran);
        let err = r
            .shell
            .ops
            .execute(after, &FakeAuthenticator::new())
            .unwrap_err();
        assert!(matches!(err, DesktopError::Closing), "{err:?}");
        assert!(!ran.load(SeqCst));
        assert!(r.shell.stop.wait(LONG), "the tickers stopped");

        // Nothing reaches the departing webview, the operation's end included.
        op.release.send(()).unwrap();
        wait_until("the operation ended", || r.shell.ops.running() == 0);
        assert!(page.0.lock().unwrap().is_empty(), "{:?}", page.0);
        assert!(r.shell.lock_now().locked, "a lock still locks");
        assert!(matches!(r.shell.unlock(), Err(DesktopError::Closing)));
    }

    #[test]
    fn an_exit_after_the_quit_drained_waits_for_nothing() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let op = stubborn(&r.shell, Arc::new(Sink::default()));
        // As the quit thread leaves it, once its own wait is over.
        r.shell.drained.store(true, SeqCst);
        {
            let shell = r.shell.clone();
            within("the exit", move || shell.on_exit());
        }
        assert!(
            r.shell.ops.stop_bounds().is_empty(),
            "the exit waited for the operations again: {:?}",
            r.shell.ops.stop_bounds()
        );
        assert!(
            op.tripped.recv_timeout(Duration::from_millis(100)).is_err(),
            "the exit cancelled nothing more"
        );
        assert!(r.shell.stop.wait(LONG), "the tickers stopped");
        op.release.send(()).unwrap();
        wait_until("the operation ended", || r.shell.ops.running() == 0);
        assert!(r.shell.ops.list().iter().any(|op_| op_.op_id == op.id));
    }

    #[test]
    fn the_idle_tick_sweeps_the_plans_long_expired() {
        // No auto-lock: a lock would drop the plan first.
        let never = Settings {
            auto_lock: AutoLock::Never,
            ..unlocked_at_start()
        };
        let r = rig(never, Arc::new(FakeAuthenticator::new()));
        let ran = Arc::new(AtomicBool::new(false));
        let abandoned = plan(&r.shell, &ran);
        let page = Arc::new(Sink::default());
        r.shell.ops.subscribe(abandoned, page.clone()).unwrap();
        r.clock.advance(2 * PLAN_TTL_MS);
        super::idle_tick(&r.shell);
        assert!(
            page.0.lock().unwrap().is_empty(),
            "kept one TTL past its expiry"
        );
        r.clock.advance(1);
        r.shell.ops.flush_due();
        assert!(
            page.0.lock().unwrap().is_empty(),
            "the flusher sweeps nothing"
        );
        super::idle_tick(&r.shell);
        assert_eq!(
            *page.0.lock().unwrap(),
            vec![OpEvent::Failed {
                error: DesktopError::PlanExpired { op_id: abandoned }.to_ui()
            }],
            "swept, and its page told why"
        );
    }

    /// Counts the test flusher's ticks.
    static FLUSHES: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn the_output_flusher_sleeps_while_nothing_runs() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        // Idle, it waits a year: only a start's nudge wakes it. It is waiting, without a tick,
        // before the start (GOTCHA-332: its wait, not a moment).
        super::spawn_ticker(
            "test-flusher",
            Duration::from_millis(1),
            YEAR,
            &r.shell,
            super::running,
            |_| {
                FLUSHES.fetch_add(1, SeqCst);
            },
        )
        .unwrap();
        wait_until("the flusher waits", || r.shell.stop.waits.load(SeqCst) > 0);
        assert_eq!(FLUSHES.load(SeqCst), 0, "idle: not a tick");

        let (id, next) = two_stages(&r.shell);
        r.shell.execute(id, Arc::new(Sink::default())).unwrap();
        wait_until("the start woke the flusher", || FLUSHES.load(SeqCst) > 2);

        next.send(()).unwrap();
        wait_until("the operation ended", || r.shell.ops.running() == 0);
        // A tick already past its check may still land, however slow the machine; no other.
        let after = FLUSHES.load(SeqCst);
        thread::sleep(Duration::from_millis(200));
        assert!(FLUSHES.load(SeqCst) <= after + 1, "idle again: asleep");
        r.shell.stop_tickers();
    }

    #[test]
    fn the_tickers_stop_as_soon_as_the_event_loop_exits() {
        // The ticker threads hold the shell; stopped, they let it go at once — without waiting
        // out a tick: every wait of theirs is a year long here, so only the stop can end it
        // (GOTCHA-332).
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let weak = Arc::downgrade(&r.shell);
        super::start_tickers_every(&r.shell, YEAR).unwrap();
        // Both wait before the stop, so its wake is what ends their waits.
        wait_until("the tickers wait", || r.shell.stop.waits.load(SeqCst) >= 2);
        r.shell.stop_tickers();
        drop(r);
        wait_until("the tickers let the shell go", || weak.strong_count() == 0);
    }

    /// The OS session watch as a test drives it: what it hears once set up (`None`: not set up
    /// yet), and what its drop does.
    struct FakeWatch {
        listening: Arc<Mutex<Option<Listening>>>,
        /// When it was asked what it hears.
        asked: Arc<Mutex<Vec<Instant>>>,
        /// Run by the drop, as the real watch's drop waits for a callback in progress.
        on_drop: Option<Box<dyn FnOnce() + Send>>,
        dropped: mpsc::Sender<thread::ThreadId>,
    }

    impl super::SessionSource for FakeWatch {
        fn listening(&self) -> Option<Listening> {
            self.asked.lock().unwrap().push(Instant::now());
            *self.listening.lock().unwrap()
        }
    }

    impl Drop for FakeWatch {
        fn drop(&mut self) {
            if let Some(on_drop) = self.on_drop.take() {
                on_drop();
            }
            let _ = self.dropped.send(thread::current().id());
        }
    }

    /// The callback the shell gave the watch, what it hears, and what tells of its drop.
    struct Watched {
        callback: Arc<Mutex<Option<super::SessionCallback>>>,
        listening: Arc<Mutex<Option<Listening>>>,
        asked: Arc<Mutex<Vec<Instant>>>,
        dropped: mpsc::Receiver<thread::ThreadId>,
    }

    impl Watched {
        fn signal(&self, event: SessionEvent) {
            (self.callback.lock().unwrap().as_ref().expect("a watch"))(event);
        }
    }

    const BOTH: Listening = Listening {
        lock: true,
        sleep: true,
    };

    /// Starts a fake watch on `shell`, set up at once with `listening` (`None`: not yet), whose
    /// answer `app_info` waits for up to `within`; `on_drop` runs in its drop.
    fn watch(
        shell: &Shell,
        listening: Option<Listening>,
        within: Duration,
        on_drop: Option<Box<dyn FnOnce() + Send>>,
    ) -> Watched {
        let callback = Arc::new(Mutex::new(None));
        let listening = Arc::new(Mutex::new(listening));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (dropped_tx, dropped) = mpsc::channel();
        shell.watch_session_within(
            {
                let (callback, listening, asked) =
                    (callback.clone(), listening.clone(), asked.clone());
                move |on_event| {
                    *callback.lock().unwrap() = Some(on_event);
                    Box::new(FakeWatch {
                        listening,
                        asked,
                        on_drop,
                        dropped: dropped_tx,
                    })
                }
            },
            within,
        );
        Watched {
            callback,
            listening,
            asked,
            dropped,
        }
    }

    fn events(lock: bool, sleep: bool) -> SessionEvents {
        SessionEvents { lock, sleep }
    }

    #[test]
    fn an_os_lock_or_sleep_locks_as_lock_on_sleep_says_and_the_page_hears_it() {
        for event in [SessionEvent::Locked, SessionEvent::Sleeping] {
            let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
            let watched = watch(&r.shell, Some(BOTH), LONG, None);
            watched.signal(event);
            let state = r.shell.lock.state();
            assert_eq!(state.reason, Some(LockReason::OsSession), "{event:?}");
            assert_eq!(*r.notified.lock().unwrap(), [state], "{event:?}");
        }
        let no_sleep = Settings {
            lock_on_sleep: false,
            ..unlocked_at_start()
        };
        let r = rig(no_sleep, Arc::new(FakeAuthenticator::new()));
        watch(&r.shell, Some(BOTH), LONG, None).signal(SessionEvent::Locked);
        assert!(!r.shell.lock.state().locked);
        assert!(r.notified.lock().unwrap().is_empty());
    }

    #[test]
    fn app_info_says_what_the_watch_hears_and_waits_for_it_within_its_bound() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        assert_eq!(
            r.shell.app_info().session_events,
            events(false, false),
            "no watch"
        );
        assert_eq!(r.shell.session.waits.load(SeqCst), 0, "no wait");

        // Set up once the first answer waits for it (GOTCHA-332: an event, not a moment): the
        // answer waits for it, up to a year.
        let watched = watch(&r.shell, None, YEAR, None);
        let answer = {
            let shell = r.shell.clone();
            thread::spawn(move || shell.app_info().session_events)
        };
        wait_until("app_info waits for the watch", || {
            r.shell.session.waits.load(SeqCst) > 0
        });
        *watched.listening.lock().unwrap() = Some(BOTH);
        let answer = within("app_info", move || answer.join().unwrap());
        assert_eq!(answer, events(true, true));
    }

    /// A watch that sets up nothing (no bus: WSL, a container) says so, and so does one that
    /// hears only the locks or only the sleeps.
    #[test]
    fn app_info_says_which_half_listens_and_nothing_when_nothing_does() {
        for (listening, expected) in [
            (Listening::NONE, events(false, false)),
            (
                Listening {
                    lock: true,
                    sleep: false,
                },
                events(true, false),
            ),
            (
                Listening {
                    lock: false,
                    sleep: true,
                },
                events(false, true),
            ),
            (BOTH, events(true, true)),
        ] {
            // Answered once known: its bound a year away, only the watch's answer ends a wait.
            let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
            let _watched = watch(&r.shell, Some(listening), YEAR, None);
            let shell = r.shell.clone();
            let heard = within("app_info", move || shell.app_info().session_events);
            assert_eq!(heard, expected, "{listening:?}");
        }
    }

    /// Past its bound `app_info` waits no more and says what is known now; a watch set up later
    /// still counts from then on.
    #[test]
    fn a_watch_set_up_after_the_bound_still_counts_once_it_is() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let bound = Duration::from_millis(150);
        let started = Instant::now();
        let watched = watch(&r.shell, None, bound, None);
        // Not set up: the first answer waits no further than the bound, after which it is past.
        assert_eq!(r.shell.app_info().session_events, events(false, false));
        let waits = r.shell.session.waits.load(SeqCst);
        assert_eq!(r.shell.app_info().session_events, events(false, false));
        assert_eq!(
            r.shell.session.waits.load(SeqCst),
            waits,
            "past the bound, no wait"
        );
        // Set up only once the watch was asked past the bound, when the readiness thread knows
        // it is late: from then on only a thread that keeps asking can learn it.
        let deadline = Instant::now() + LONG;
        while !watched
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|at| at.duration_since(started) > bound)
        {
            assert!(Instant::now() < deadline, "never asked past the bound");
            thread::sleep(Duration::from_millis(2));
        }
        *watched.listening.lock().unwrap() = Some(BOTH);
        let deadline = Instant::now() + LONG;
        while r.shell.app_info().session_events != events(true, true) {
            assert!(Instant::now() < deadline, "the late watch never counted");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn an_exit_drops_the_watch_holding_nothing_its_callback_takes() {
        // The real watch's drop waits for a callback in progress, which takes the lock
        // machine's lock and the operation manager's: the stand-in runs one on a thread of its
        // own and waits for it. Holding either while dropping would never return.
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let callback: Arc<Mutex<Option<super::SessionCallback>>> = Arc::default();
        let on_drop: Box<dyn FnOnce() + Send> = Box::new({
            let callback = callback.clone();
            move || {
                let callback = callback.lock().unwrap().take().expect("a watch");
                thread::spawn(move || callback(SessionEvent::Sleeping))
                    .join()
                    .unwrap();
            }
        });
        let watched = watch(&r.shell, Some(BOTH), LONG, Some(on_drop));
        *callback.lock().unwrap() = watched.callback.lock().unwrap().take();
        assert_eq!(r.shell.app_info().session_events, events(true, true));
        let ran = Arc::new(AtomicBool::new(false));
        let pending = plan(&r.shell, &ran);
        let page = Arc::new(Sink::default());
        r.shell.ops.subscribe(pending, page.clone()).unwrap();

        let exiting = {
            let shell = r.shell.clone();
            thread::spawn(move || shell.on_exit())
        };
        let dropper = watched
            .dropped
            .recv_timeout(LONG)
            .expect("the exit dropped the watch, without waiting for itself");
        assert_eq!(dropper, exiting.thread().id(), "dropped by the exit itself");
        exiting.join().unwrap();
        assert_eq!(
            r.shell.lock.state().reason,
            Some(LockReason::OsSession),
            "the callback in progress ran to its end"
        );
        assert_eq!(
            r.shell.app_info().session_events,
            events(false, false),
            "no watch any more"
        );
        // A watch started after the quit is dropped at once.
        let late = watch(&r.shell, Some(BOTH), LONG, None);
        late.dropped
            .recv_timeout(LONG)
            .expect("dropped at once after the quit");
        assert_eq!(r.shell.app_info().session_events, events(false, false));
    }

    #[test]
    fn a_nudge_wakes_a_waiter_once_its_condition_holds_and_the_backstop_bounds_it() {
        // The waiter's backstop a year away: only the nudge can end its wait. It is waiting
        // once it has asked `ready` (a nudge takes the lock it asks under), not after a moment
        // (GOTCHA-332).
        let stop = Arc::new(super::Stop::default());
        let ready = Arc::new(AtomicBool::new(false));
        let (asked_tx, asked) = mpsc::channel();
        let waiter = {
            let (stop, ready) = (stop.clone(), ready.clone());
            thread::spawn(move || {
                stop.wait_until(YEAR, || {
                    let _ = asked_tx.send(());
                    ready.load(SeqCst)
                })
            })
        };
        asked.recv_timeout(LONG).expect("the waiter asked");
        ready.store(true, SeqCst);
        stop.nudge();
        let stopped = within("the nudged waiter", move || waiter.join().unwrap());
        assert!(!stopped, "woken, not stopped");
        // Nothing to wake it: the backstop alone ends the wait.
        let backstopped = stop.clone();
        assert!(!within("a backstopped wait", move || {
            backstopped.wait_until(Duration::from_millis(20), || false)
        }));
        stop.stop();
        assert!(stop.wait_until(LONG, || false), "stopped");
    }

    #[test]
    fn a_stop_signal_waits_out_its_interval_until_stopped() {
        let stop = Arc::new(super::Stop::default());
        let waiting = stop.clone();
        assert!(!within("an interval", move || waiting
            .wait(Duration::from_millis(20))));
        stop.stop();
        // Stopped, a wait of a year ends at once (GOTCHA-332: not a bound on the clock).
        assert!(within("a stopped wait", move || stop.wait(YEAR)), "stopped");
    }

    /// The opener as the app builds it puts no script in the page: the plugin's own
    /// (`init-iife.js`, added with `open_js_links_on_click`) would open links in the browser
    /// without `open_url`'s scope.
    #[test]
    fn the_opener_plugin_injects_no_script() {
        use tauri::plugin::Plugin;
        let opener = super::opener_plugin::<tauri::test::MockRuntime>();
        assert!(opener.initialization_script().is_none());
        assert!(opener.initialization_script_2().is_none());
    }

    // Drafts and reads: a lock or a quit drops the drafts and stops the reads; the idle tick
    // sweeps the drafts past their time; stale kubeconfigs go at start.

    /// A read that waits for its token, then ends cancelled — or, when it never trips, ends
    /// completed once `LONG` has passed, so a cancel that never came is the wrong end.
    fn waits_for_cancel() -> Executor {
        Box::new(|_, cancel| {
            let deadline = Instant::now() + LONG;
            while !cancel.is_cancelled() {
                if Instant::now() >= deadline {
                    return Ok(Outcome::Completed {
                        result: json!("never cancelled"),
                    });
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(CoreError::Cancelled)
        })
    }

    fn a_token(c: char) -> SecretString {
        SecretString::new(c.to_string().repeat(64))
    }

    #[test]
    fn a_lock_drops_the_drafts_cancels_the_reads_and_a_late_verify_keeps_nothing() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let before = r.shell.drafts.epoch();
        let kept = r
            .shell
            .drafts
            .insert(before, "hetzner-cloud".into(), a_token('k'))
            .unwrap();
        let read = r
            .shell
            .start_read("Doctor · prod", Some("prod".into()), waits_for_cancel())
            .unwrap();
        assert!(r.shell.lock_now().locked);
        assert!(matches!(
            r.shell.drafts.get(kept),
            Err(DesktopError::DraftNotFound { .. })
        ));
        wait_until("the read ended", || {
            r.shell
                .ops
                .list()
                .iter()
                .any(|s| s.op_id == read && s.state != OpState::Running)
        });
        let state = r.shell.ops.list().into_iter().find(|s| s.op_id == read);
        assert_eq!(state.map(|s| s.state), Some(OpState::Cancelled));
        assert_eq!(
            r.shell
                .drafts
                .insert(before, "hetzner-cloud".into(), a_token('m')),
            None,
            "a verify that began before the lock keeps nothing"
        );
    }

    #[test]
    fn a_quit_drops_the_drafts_and_starts_no_read() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let id = r
            .shell
            .drafts
            .insert(r.shell.drafts.epoch(), "hetzner-cloud".into(), a_token('k'))
            .unwrap();
        assert!(r.shell.begin_quit());
        assert!(matches!(
            r.shell.drafts.get(id),
            Err(DesktopError::DraftNotFound { .. })
        ));
        assert!(matches!(
            r.shell.start_read("Doctor", None, waits_for_cancel()),
            Err(DesktopError::Closing)
        ));
        assert!(r.shell.ops.list().is_empty());
    }

    #[test]
    fn the_idle_tick_sweeps_the_expired_drafts() {
        // No auto-lock: a lock would drop the draft first.
        let never = Settings {
            auto_lock: AutoLock::Never,
            ..unlocked_at_start()
        };
        let r = rig(never, Arc::new(FakeAuthenticator::new()));
        let id = r
            .shell
            .drafts
            .insert(r.shell.drafts.epoch(), "hetzner-cloud".into(), a_token('k'))
            .unwrap();
        r.clock.advance(DRAFT_TTL_MS + 1);
        super::idle_tick(&r.shell);
        assert!(!r.shell.lock.state().locked);
        assert!(
            matches!(
                r.shell.drafts.get(id),
                Err(DesktopError::DraftNotFound { .. })
            ),
            "swept, not merely expired"
        );
    }

    #[test]
    fn a_started_read_wakes_the_output_flusher() {
        let r = rig(unlocked_at_start(), Arc::new(FakeAuthenticator::new()));
        let asked = Arc::new(AtomicUsize::new(0));
        let (woke_tx, woke) = mpsc::channel();
        {
            let (shell, asked) = (r.shell.clone(), asked.clone());
            // Its backstop a year away: only the start's nudge can wake it (GOTCHA-332).
            thread::spawn(move || {
                shell.stop.wait_until(YEAR, || {
                    asked.fetch_add(1, SeqCst);
                    super::running(&shell)
                });
                let _ = woke_tx.send(());
            });
        }
        // Forced, not sampled: the flusher asked once under the stop lock and found nothing, so
        // it waits; the nudge takes that lock, so it lands only once the flusher is waiting.
        wait_until("the flusher asked", || asked.load(SeqCst) > 0);
        let id = r
            .shell
            .start_read("Doctor", None, waits_for_cancel())
            .unwrap();
        woke.recv_timeout(LONG)
            .expect("the flusher slept through the read");
        r.shell.ops.cancel(id).unwrap();
        wait_until("the read ended", || r.shell.ops.running() == 0);
    }

    #[test]
    fn the_runtime_sweep_removes_only_what_a_gone_process_left() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        std::fs::create_dir_all(&run).unwrap();
        // Names without a recorded start, as a pre-D.4a client wrote them: judged by the pid
        // alone (the core's tests cover the recorded start, `runtime.rs`).
        let gone = format!("kubeconfig-{}-1.yaml", 0x3FFF_FFF0_u32);
        let mine = format!("kubeconfig-{}-1.yaml", std::process::id());
        for name in [gone.as_str(), mine.as_str(), "notes.txt"] {
            std::fs::write(run.join(name), "x").unwrap();
        }
        let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9")
            .with_runtime_dir(run.clone());
        assert_eq!(super::sweep_runtime_dir(&ctx), 1);
        assert!(!run.join(&gone).exists());
        assert!(run.join(&mine).exists() && run.join("notes.txt").exists());
        // A runtime dir that cannot be read is a warning, never an error: none removed.
        let unreadable = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9")
            .with_runtime_dir(run.join("notes.txt"));
        assert_eq!(super::sweep_runtime_dir(&unreadable), 0);
    }

    /// The rig over a store `prepare` made before the app started (D.4a T74).
    fn rig_with_store<T>(
        settings: Settings,
        auth: Arc<dyn Authenticator>,
        prepare: impl FnOnce(&std::path::Path) -> T,
    ) -> (Rig, T) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        std::fs::create_dir_all(&root).unwrap();
        let made = prepare(&root);
        (rig_at(dir, root, settings, auth), made)
    }

    fn locked_rig() -> (Rig, LockedTestStore) {
        rig_with_store(unlocked_at_start(), Arc::new(NoAuthenticator), |root| {
            locked_store(root, &[])
        })
    }

    fn secret(store: &LockedTestStore) -> Zeroizing<String> {
        Zeroizing::new(store.recovery_key().expose().to_string())
    }

    #[test]
    fn a_protected_store_starts_the_app_locked_and_its_secret_unlocks_it() {
        let (r, store) = locked_rig();
        assert!(r.shell.lock.state().locked && r.shell.lock.protected());
        let wrong = r
            .shell
            .unlock_with_password(Zeroizing::new("not it".into()))
            .unwrap_err();
        assert!(
            matches!(*wrong.error, DesktopError::AuthFailed { .. }),
            "{wrong:?}"
        );
        assert!(!r.shell.vault.holds(&store.store_id));
        let state = r.shell.unlock_with_password(secret(&store)).unwrap();
        assert!(!state.locked);
        assert!(r.shell.vault.holds(&store.store_id));
    }

    #[test]
    fn every_lock_and_the_quit_drop_the_key() {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        r.shell.lock_now();
        assert!(!r.shell.vault.holds(&store.store_id));
        r.shell.unlock_with_password(secret(&store)).unwrap();
        assert!(r.shell.begin_quit());
        assert!(!r.shell.vault.holds(&store.store_id));
    }

    #[test]
    fn the_os_opens_nothing_on_a_protected_store() {
        let (r, _store) =
            rig_with_store(unlocked_at_start(), fake(), |root| locked_store(root, &[]));
        let e = r.shell.unlock().unwrap_err();
        assert!(
            matches!(
                e,
                DesktopError::AuthUnavailable {
                    reason: UnavailableReason::UsePasswordField
                }
            ),
            "{e:?}"
        );
    }

    #[test]
    fn a_store_locked_under_the_app_locks_it_on_the_next_read() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        assert!(!r.shell.lock.state().locked);
        locked_store(r.shell.context.config_root(), &[]);
        let info = r.shell.app_info();
        assert!(info.secrets.protected);
        let state = r.shell.lock.state();
        assert!(
            state.locked && state.reason == Some(LockReason::SecretsLocked),
            "{state:?}"
        );
    }

    /// A secret read with no key for the store (the core asks the access) re-reads the store
    /// and locks the app, before the read is refused.
    #[test]
    fn a_read_that_finds_no_key_locks_the_app() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let store = locked_store(r.shell.context.config_root(), &[]);
        let req = VaultRequest {
            store_root: r.shell.context.config_root(),
            store_id: &store.store_id,
            slots: &[],
        };
        assert!(r.shell.context.vault_access().session(&req).is_err());
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::SecretsLocked));
    }

    #[test]
    fn a_store_back_in_files_drops_the_key_and_unpins() {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        let root = r.shell.context.config_root().to_path_buf();
        std::fs::remove_file(root.join(VAULT_FILE)).unwrap();
        std::fs::remove_file(root.join("store.yaml")).unwrap();
        let info = r.shell.app_info();
        assert!(!info.secrets.protected);
        assert!(!r.shell.vault.holds(&store.store_id) && !r.shell.lock.protected());
        assert!(!r.shell.lock.state().locked);
    }

    /// A lock flow of the app's own changes the store as it runs: the re-read only reports
    /// until its guard goes (the run takes it: Task 17).
    #[test]
    fn during_a_lock_flow_the_re_read_neither_locks_nor_forgets() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let flow = r.shell.flow();
        locked_store(r.shell.context.config_root(), &[]);
        assert!(r.shell.app_info().secrets.protected);
        assert!(!r.shell.lock.state().locked);
        drop(flow);
        r.shell.app_info();
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::SecretsLocked));
    }

    #[test]
    fn a_focus_re_reads_the_store_off_the_calling_thread() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        locked_store(r.shell.context.config_root(), &[]);
        r.shell.recheck_later();
        let deadline = Instant::now() + LONG;
        while !r.shell.lock.state().locked && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::SecretsLocked));
    }

    /// Critic B finding 19: a store locked from a terminal while the app was already locked
    /// (by the person, in files) is re-read by the unlock: the OS no longer opens it.
    #[test]
    fn an_unlock_re_reads_the_store_first() {
        let r = rig(unlocked_at_start(), fake());
        r.shell.lock_now();
        assert!(r.shell.lock.state().locked);
        locked_store(r.shell.context.config_root(), &[]);
        let e = r.shell.unlock().unwrap_err();
        assert!(
            matches!(
                e,
                DesktopError::AuthUnavailable {
                    reason: UnavailableReason::UsePasswordField
                }
            ),
            "{e:?}"
        );
        assert!(r.shell.lock.state().locked);
    }

    /// A store locked from a terminal under the unlocked app opens again in the app on every
    /// route the shell has (controller, d4a-g run 5): the OS's own prompt (Windows Hello,
    /// Touch ID, polkit), Linux's PAM field, and no system authentication at all. The app
    /// locks (`SecretsLocked`), the OS opens nothing, the system password opens nothing, and
    /// the store's secret, typed into the lock screen's field, does (D.4a T75).
    #[test]
    fn a_store_locked_from_a_terminal_opens_with_its_secret_on_every_route() {
        let routes: [(&str, Arc<dyn Authenticator>); 3] = [
            ("the OS's prompt", fake()),
            (
                "PAM's field",
                Arc::new(FakeAuthenticator::new().with_password("system password".to_string())),
            ),
            ("no system authentication", Arc::new(NoAuthenticator)),
        ];
        for (route, auth) in routes {
            let r = rig(unlocked_at_start(), auth);
            assert!(!r.shell.lock.state().locked, "{route}: unlocked at start");
            let store = locked_store(r.shell.context.config_root(), &[]);
            r.shell.app_info();
            let state = r.shell.lock.state();
            assert!(
                state.locked && state.reason == Some(LockReason::SecretsLocked),
                "{route}: {state:?}"
            );
            let e = r.shell.unlock().unwrap_err();
            assert!(
                matches!(
                    e,
                    DesktopError::AuthUnavailable {
                        reason: UnavailableReason::UsePasswordField
                    }
                ),
                "{route}: {e:?}"
            );
            let wrong = r
                .shell
                .unlock_with_password(Zeroizing::new("system password".into()))
                .unwrap_err();
            assert!(
                matches!(*wrong.error, DesktopError::AuthFailed { .. }),
                "{route}: {wrong:?}"
            );
            assert!(r.shell.lock.state().locked, "{route}: still locked");
            let state = r.shell.unlock_with_password(secret(&store)).unwrap();
            assert!(!state.locked, "{route}: unlocked");
            assert!(
                r.shell.vault.holds(&store.store_id),
                "{route}: the key held"
            );
        }
    }

    /// T-lazy-3, the desktop's half (e's Deviations 20): app_info on a locked store asks the
    /// vault's client nothing and reads no vault — its `vault` a directory here, which any read
    /// would fail on — and reports the store protected.
    #[test]
    fn app_info_on_a_locked_store_asks_the_vault_for_nothing() {
        let (r, store) = rig_with_store(unlocked_at_start(), Arc::new(NoAuthenticator), |root| {
            let store = locked_store(root, &[("prod", None)]);
            let vault = root.join(VAULT_FILE);
            std::fs::remove_file(&vault).unwrap();
            std::fs::create_dir(&vault).unwrap();
            store
        });
        let info = r.shell.app_info();
        assert!(info.secrets.protected);
        assert_eq!(r.shell.vault.asks.load(SeqCst), 0);
        // The control: each of the three asks counts — a doctor's open session, a secret's
        // read, a write's key (each refused here: no key is held).
        let req = VaultRequest {
            store_root: r.shell.context.config_root(),
            store_id: &store.store_id,
            slots: &[],
        };
        let access = r.shell.context.vault_access();
        let _ = access.open_session(&req);
        assert_eq!(r.shell.vault.asks.load(SeqCst), 1);
        assert!(access.session(&req).is_err());
        assert_eq!(r.shell.vault.asks.load(SeqCst), 2);
        assert!(access.write_key(&req).is_err());
        assert_eq!(r.shell.vault.asks.load(SeqCst), 3);
    }

    /// Critic B finding 19: a terminal's `lock off` (or `lock on`) under an unlocked app is
    /// followed by no secret read; the idle tick sees `store.yaml` change and re-reads.
    #[test]
    fn the_idle_tick_follows_a_store_changed_from_a_terminal() {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        let root = r.shell.context.config_root().to_path_buf();
        std::fs::remove_file(root.join(VAULT_FILE)).unwrap();
        std::fs::remove_file(root.join("store.yaml")).unwrap();
        super::idle_tick(&r.shell);
        assert!(!r.shell.vault.holds(&store.store_id) && !r.shell.lock.protected());
        // And the other way: locked from a terminal under the unlocked app.
        locked_store(&root, &[]);
        super::idle_tick(&r.shell);
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::SecretsLocked));
    }

    /// D.4b F16: a vault rotated externally (e.g. CLI `lock rekey` / `lock recovery`) keeps
    /// the same `store_id` in `store.yaml` while writing a new `vault_id` in `vault`; the
    /// idle tick / recheck must detect the rotated vault, drop the stale key, and lock.
    #[test]
    fn idle_tick_locks_and_drops_key_when_vault_rotates_under_same_store_id() {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        assert!(r.shell.vault.holds(&store.store_id));
        let root = r.shell.context.config_root().to_path_buf();
        let rotated_dir = tempfile::tempdir().unwrap();
        let locked_root = locked_store(rotated_dir.path(), &[]);
        assert_ne!(locked_root.vault_id, store.vault_id);
        std::fs::copy(rotated_dir.path().join(VAULT_FILE), root.join(VAULT_FILE)).unwrap();
        r.shell.recheck_if_changed();
        assert!(!r.shell.vault.holds(&store.store_id));
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::KeyChanged));
    }

    /// D.4a F17 (D-5's extra): a terminal's `lock off` under the locked app — the lock still in
    /// effect, so the app stays locked — reaches the page once, from the idle tick: its lock
    /// screen otherwise asked for a lock password that no longer exists. Later re-reads of the
    /// unchanged store, the page's own app_info included, tell it nothing more.
    #[test]
    fn a_terminal_lock_off_under_the_locked_app_tells_the_page_once() {
        let (r, _store) =
            rig_with_store(unlocked_at_start(), fake(), |root| locked_store(root, &[]));
        assert!(r.shell.lock.state().locked);
        let root = r.shell.context.config_root().to_path_buf();
        std::fs::remove_file(root.join(VAULT_FILE)).unwrap();
        std::fs::remove_file(root.join("store.yaml")).unwrap();
        r.shell.recheck_if_changed();
        assert!(r.shell.lock.state().locked, "the lock is still in effect");
        {
            let told = r.stores.lock().unwrap();
            assert_eq!(told.len(), 1, "{told:?}");
            assert_eq!(told[0].mode, SecretsMode::Files);
            assert!(!told[0].protected && told[0].problem.is_none());
        }
        r.shell.recheck_if_changed();
        r.shell.recheck();
        assert!(!r.shell.app_info().secrets.protected);
        assert_eq!(r.stores.lock().unwrap().len(), 1);
    }

    /// D.4a F17: re-reads of a store that did not change tell the page nothing — in files, and
    /// protected with the key held — whichever way they come.
    #[test]
    fn a_re_read_of_an_unchanged_store_tells_the_page_nothing() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        r.shell.app_info();
        r.shell.recheck();
        r.shell.recheck_if_changed();
        super::idle_tick(&r.shell);
        assert!(r.stores.lock().unwrap().is_empty());
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        r.shell.app_info();
        r.shell.recheck();
        super::idle_tick(&r.shell);
        assert!(r.stores.lock().unwrap().is_empty());
    }

    /// D.4a F17 (P-6, P-7): a store root others can change is noticed by the idle tick with no
    /// focus — its mode is part of the stamp — and the page is told the problem; the root made
    /// the account's alone again is told too.
    #[cfg(unix)]
    #[test]
    fn a_store_root_others_can_change_reaches_the_page_from_the_idle_tick() {
        use std::os::unix::fs::PermissionsExt;
        let (r, _store) =
            rig_with_store(unlocked_at_start(), fake(), |root| locked_store(root, &[]));
        let root = r.shell.context.config_root().to_path_buf();
        let mode = |m: u32| {
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o777);
        r.shell.recheck_if_changed();
        {
            let told = r.stores.lock().unwrap();
            assert_eq!(told.len(), 1, "{told:?}");
            let problem = told[0].problem.as_ref().expect("the problem is told");
            assert_eq!(
                problem.code.as_deref(),
                Some(apprafter_core::error::codes::STORE_NOT_PRIVATE),
                "{problem:?}"
            );
        }
        mode(0o700);
        r.shell.recheck_if_changed();
        let told = r.stores.lock().unwrap();
        assert_eq!(told.len(), 2, "{told:?}");
        assert!(told[1].problem.is_none() && told[1].protected);
    }

    /// T64 (the Rust verifier's finding 2): re-reads of an unchanged store — app_info, a
    /// re-read, the idle tick — move no epoch, in files or with the key held, so a Protect
    /// plan waiting for its confirm keeps its key at the end.
    #[test]
    fn a_re_read_of_an_unchanged_store_moves_no_epoch() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let before = r.shell.vault.epoch();
        r.shell.app_info();
        r.shell.recheck();
        super::idle_tick(&r.shell);
        assert_eq!(r.shell.vault.epoch(), before);
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        let before = r.shell.vault.epoch();
        r.shell.app_info();
        r.shell.recheck();
        assert_eq!(r.shell.vault.epoch(), before);
        assert!(r.shell.vault.holds(&store.store_id));
    }

    /// O4 between ticks (the Rust verifier's finding 4): the first secret read after a sleep
    /// the OS did not report finds the app locked and the key gone.
    #[test]
    fn the_first_read_after_an_unreported_sleep_is_refused() {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        let root = r.shell.context.config_root().to_path_buf();
        let req = VaultRequest {
            store_root: &root,
            store_id: &store.store_id,
            slots: &[],
        };
        let session = r.shell.context.vault_access().session(&req).unwrap();
        let vault = std::fs::read(root.join(VAULT_FILE)).unwrap();
        assert!(session.recipient(&vault).is_ok());
        r.clock.sleep(60_000);
        assert!(session.recipient(&vault).is_err());
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::OsSession));
        assert!(!r.shell.vault.holds(&store.store_id));
    }

    /// A lock flow's run that panics still re-reads as it ends (the Rust verifier's finding
    /// 11): its guard asks for it while the thread unwinds.
    #[test]
    fn a_flow_that_panics_still_re_reads() {
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let shell = r.shell.clone();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = shell.flow();
            let _ = locked_store(shell.context.config_root(), &[]);
            panic!("the run broke");
        }));
        assert!(ran.is_err());
        let deadline = Instant::now() + LONG;
        while !r.shell.lock.state().locked && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::SecretsLocked));
    }

    /// D.4b F16: when another process replaces the vault under the same `store_id` (a key
    /// change), `recheck()` drops the held key and locks with `LockReason::KeyChanged`.
    #[test]
    fn recheck_locks_with_key_changed_when_vault_id_rotates() {
        let dir_old = tempfile::tempdir().unwrap();
        let store_old = locked_store(dir_old.path(), &[]);
        let r = rig(unlocked_at_start(), Arc::new(NoAuthenticator));
        let root = r.shell.context.config_root();
        std::fs::create_dir_all(root).unwrap();
        std::fs::copy(
            dir_old.path().join(super::STORE_FILE),
            root.join(super::STORE_FILE),
        )
        .unwrap();
        std::fs::copy(dir_old.path().join(VAULT_FILE), root.join(VAULT_FILE)).unwrap();
        let opened = r
            .shell
            .vault
            .open_typed(root, &store_old.store_id, secret(&store_old).into())
            .unwrap();
        r.shell.vault.keep(store_old.store_id.clone(), opened);
        r.shell.recheck();
        assert!(!r.shell.lock.state().locked);
        assert!(r.shell.vault.holds(&store_old.store_id));

        // Write a different vault (new vault_id) while keeping the same store_id in store.yaml.
        let dir_new = tempfile::tempdir().unwrap();
        let _store_new = locked_store(dir_new.path(), &[]);
        std::fs::copy(dir_new.path().join(VAULT_FILE), root.join(VAULT_FILE)).unwrap();
        r.shell.recheck();
        assert!(r.shell.lock.state().locked);
        assert_eq!(r.shell.lock.state().reason, Some(LockReason::KeyChanged));
        assert!(!r.shell.vault.holds(&store_old.store_id));
    }

    /// The final verifier's finding 10: during a lock flow the re-read still follows
    /// protection — only the lock and the key's drop wait for the run — so after a Lock now
    /// during the run the OS cannot open the store the flow just protected.
    #[test]
    fn during_a_lock_flow_the_os_opens_no_store_it_protected() {
        let r = rig(unlocked_at_start(), fake());
        let flow = r.shell.flow();
        locked_store(r.shell.context.config_root(), &[]);
        r.shell.lock_now();
        let e = r.shell.unlock().unwrap_err();
        assert!(
            matches!(
                e,
                DesktopError::AuthUnavailable {
                    reason: UnavailableReason::UsePasswordField
                }
            ),
            "{e:?}"
        );
        assert!(r.shell.lock.state().locked && r.shell.lock.protected());
        drop(flow);
    }

    /// The final verifier's finding 12 (Tasks 10a, 13): a change that holds a key and waits
    /// for the store's lock goes on while the app is unlocked, and is abandoned once it locks.
    #[test]
    fn after_a_lock_a_change_waiting_for_the_store_is_abandoned() {
        let r = rig(unlocked_at_start(), fake());
        let access = r.shell.context.vault_access().clone();
        let root = r.shell.context.config_root().to_path_buf();
        assert!(access.store_wait_slice().is_some());
        assert!(access.keep_waiting(&root).is_ok());
        r.shell.lock_now();
        assert!(r.shell.lock.state().locked);
        let e = access.keep_waiting(&root).unwrap_err();
        assert!(matches!(e, cli_core::CliError::StoreLocked { .. }), "{e:?}");
    }

    /// D.4a T76: on a protected store with no OS authenticator a destructive plan takes the
    /// store's secret as its gesture (D.2 refused it there); with one, the OS's. A plan that
    /// only `requires_gesture` (an approval) keeps the OS's there (critic B finding 24).
    #[test]
    fn on_a_protected_store_without_an_os_authenticator_a_destructive_plan_takes_the_store_s_secret(
    ) {
        let (r, store) = locked_rig();
        r.shell.unlock_with_password(secret(&store)).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let exec: Executor = {
            let ran = ran.clone();
            Box::new(move |_, _| {
                ran.store(true, SeqCst);
                Ok(Outcome::Completed { result: json!(0) })
            })
        };
        let view = r.shell.register_plan(
            PlanParts::new(PlanClass::Destructive, "Remove target prod", "remove"),
            exec,
        );
        assert_eq!(view.gesture, apprafter_desktop_ipc::Gesture::StoreSecret);
        // Checked against the vault through the gate: a wrong secret and a mistyped recovery
        // key are refused, nothing runs, and the plan waits for the next try.
        let tries = Arc::new(Sink::default());
        let wrong = r
            .shell
            .execute_with(
                view.op_id,
                tries.clone(),
                Some(Zeroizing::new("not it".into())),
            )
            .unwrap_err();
        assert!(
            matches!(*wrong.error, DesktopError::AuthFailed { .. }),
            "{wrong:?}"
        );
        let shown = secret(&store);
        let mut chars: Vec<char> = shown.chars().collect();
        let at = shown.rfind('\n').map_or(0, |i| i + 3);
        chars[at] = if chars[at] == 'Q' { 'P' } else { 'Q' };
        let mistyped = Zeroizing::new(chars.into_iter().collect::<String>());
        let mistyped = r
            .shell
            .execute_with(view.op_id, tries, Some(mistyped))
            .unwrap_err();
        assert!(
            matches!(
                &*mistyped.error,
                DesktopError::Core(CoreError::RecoveryKeyInvalid { .. })
            ),
            "{mistyped:?}"
        );
        assert!(!ran.load(SeqCst));
        let sink = Arc::new(Sink::default());
        r.shell
            .execute_with(view.op_id, sink, Some(secret(&store)))
            .unwrap();
        let deadline = Instant::now() + LONG;
        while !ran.load(SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(ran.load(SeqCst));
        // target_ops's plans are registered through the shell too.
        let via_ops = crate::target_ops::register(
            &r.shell,
            apprafter_core::Plan {
                class: PlanClass::Destructive,
                title: "Remove target prod".into(),
                changes: Vec::new(),
                payload: (),
            },
            "prod".into(),
            "remove",
            |_, _, _, _| Ok(Outcome::Completed { result: 0 }),
        );
        assert_eq!(via_ops.gesture, apprafter_desktop_ipc::Gesture::StoreSecret);
        let mut approval = PlanParts::new(PlanClass::Bounded, "Approve the plan", "approve");
        approval.requires_gesture = true;
        let approval = r.shell.register_plan(
            approval,
            Box::new(|_, _| Ok(Outcome::Completed { result: json!(0) })),
        );
        assert_eq!(approval.gesture, apprafter_desktop_ipc::Gesture::Os);

        let (r, _store) =
            rig_with_store(unlocked_at_start(), fake(), |root| locked_store(root, &[]));
        let view = r.shell.register_plan(
            PlanParts::new(PlanClass::Destructive, "Remove target prod", "remove"),
            Box::new(|_, _| Ok(Outcome::Completed { result: json!(0) })),
        );
        assert_eq!(view.gesture, apprafter_desktop_ipc::Gesture::Os);
    }

    /// D.4a T72, T73: the app's facts reach the limit rows as given; its window is `App` only
    /// while it holds the protected store's key.
    #[test]
    fn the_limit_client_carries_the_app_s_facts_and_the_window_follows_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(T0));
        let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9")
            .with_home_dir(Some(dir.path().to_path_buf()));
        let shell = Shell::new_with(
            SettingsStore::load(dir.path(), &*clock),
            Arc::new(NoAuthenticator),
            clock,
            ctx,
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            super::ShellExtras {
                display: DisplayKind::X11,
                ssh_agent: Some("/tmp/agent.sock".into()),
                ..super::ShellExtras::default()
            },
            |_| {},
        );
        let LimitClient::Desktop { display, ssh, .. } = shell.limit_client_later()() else {
            panic!("not the desktop's client")
        };
        assert_eq!(display, DisplayKind::X11);
        assert_eq!(ssh.key, Some(dir.path().join(".ssh").join("id_ed25519")));
        assert_eq!(ssh.agent, Some(std::path::PathBuf::from("/tmp/agent.sock")));
        let now = shell.recheck();
        assert_eq!(shell.window(&now), UnlockWindow::Closed);
    }

    /// D.4a O12: a lock clears the recovery key from the clipboard before its 60 s.
    #[test]
    fn a_lock_clears_the_recovery_key_from_the_clipboard() {
        let board = Arc::new(Mutex::new(None::<String>));
        struct Board(Arc<Mutex<Option<String>>>);
        impl crate::secret_clip::ClipboardBackend for Board {
            fn set_concealed(&mut self, text: &str) -> Result<(), String> {
                *self.0.lock().unwrap() = Some(text.into());
                Ok(())
            }
            fn text(&mut self) -> Result<Option<Zeroizing<String>>, String> {
                Ok(self.0.lock().unwrap().clone().map(Zeroizing::new))
            }
            fn clear(&mut self) -> Result<(), String> {
                *self.0.lock().unwrap() = None;
                Ok(())
            }
        }
        let maker: crate::secret_clip::ClipboardMaker = {
            let board = board.clone();
            Arc::new(move || {
                Ok(Box::new(Board(board.clone())) as Box<dyn crate::secret_clip::ClipboardBackend>)
            })
        };
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store.set(unlocked_at_start()).unwrap();
        let shell = Shell::new_with(
            store,
            Arc::new(FakeAuthenticator::new()),
            clock,
            Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            super::ShellExtras {
                clipboard: Some(maker),
                ..super::ShellExtras::default()
            },
            |_| {},
        );
        assert!(shell.auth.settled(LONG));
        shell
            .clipboard
            .copy(&SecretString::new("APPRAFTER-RECOVERY-KEY-1\nQQQSY"))
            .unwrap();
        assert!(board.lock().unwrap().is_some());
        assert!(shell.lock_now().locked);
        let deadline = Instant::now() + LONG;
        while board.lock().unwrap().is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            *board.lock().unwrap(),
            None,
            "the lock left the key on the clipboard"
        );
    }

    /// A shell born locked (a protected store: `LockReason::Startup` is in effect from
    /// `new_protected` on, no transition fires) closes the native reads' admission at
    /// once — no read, no secret, no kubeconfig for a shell that starts locked — and
    /// the unlock reopens it. A manual lock on a shell born unlocked closes it the
    /// same way (the hook's pause).
    #[test]
    fn a_shell_born_locked_closes_read_admission_and_an_unlock_reopens_it() {
        let (r, store) = locked_rig();
        assert!(
            r.shell.lock.state().locked,
            "the protected store locks the shell at birth"
        );
        assert!(
            !r.shell.reads.admission_open(),
            "no read starts for a shell born locked"
        );
        r.shell.unlock_with_password(secret(&store)).unwrap();
        assert!(
            r.shell.reads.admission_open(),
            "the unlock reopens admission"
        );
        r.shell.lock_now();
        assert!(
            !r.shell.reads.admission_open(),
            "a manual lock closes admission"
        );
    }

    /// WI-806, the actual Shell's class-aware seam, asked only through the
    /// side-effect-free admission query (a join of a real dispatcher would ADMIT a
    /// junk read that probes the store — supervisor NOTE-1312, R5): a files-store
    /// lock shuts the foreground class and keeps the notifier's admitted (O-d1); a
    /// protected flip heard while already locked — an update, no transition, no
    /// change of reason or idle time — shuts both; the quit is terminal.
    #[test]
    fn d5_read_lifecycle_files_lock_keeps_the_notifier_class_and_a_protected_flip_closes_both() {
        let r = rig(unlocked_at_start(), fake());
        r.shell.lock_now();
        assert!(
            !r.shell.reads.admission_open_for(InterestClass::Foreground),
            "the files lock shuts the foreground class"
        );
        assert!(
            r.shell.reads.admission_open_for(InterestClass::Notifier),
            "the notifier class stays admitted across a files lock"
        );
        // The store turns protected while the app stays locked: the hook hears it as
        // an update (numbered only if the reported idle time changed — either way it
        // lands) and applies the classes' admission.
        r.shell.lock.set_protected(true);
        assert!(
            !r.shell.reads.admission_open_for(InterestClass::Notifier),
            "the protected flip shuts the notifier class too"
        );
        assert!(!r.shell.reads.admission_open_for(InterestClass::Foreground));
        // The quit closes both for good: terminal — nothing reopens after it.
        assert!(r.shell.begin_quit());
        assert!(!r.shell.reads.admission_open_for(InterestClass::Notifier));
    }

    /// WI-806: a shell born locked on a protected store starts with BOTH classes
    /// shut — the startup's own close, no transition having fired (the foreground
    /// half is the WI-796 test's; the notifier class is WI-806's).
    #[test]
    fn d5_read_lifecycle_a_shell_born_locked_on_a_protected_store_starts_both_classes_shut() {
        let (r, _store) = locked_rig();
        assert!(r.shell.lock.state().locked);
        assert!(!r.shell.reads.admission_open_for(InterestClass::Foreground));
        assert!(!r.shell.reads.admission_open_for(InterestClass::Notifier));
    }

    #[test]
    fn d5_read_lifecycle_a_shell_born_locked_on_files_keeps_notifier_admission() {
        let r = rig(Settings::default(), fake());
        assert!(r.shell.lock.state().locked);
        assert!(!r.shell.reads.admission_open_for(InterestClass::Foreground));
        assert!(r.shell.reads.admission_open_for(InterestClass::Notifier));
    }

    /// WI-808's counting fixture dispatcher: records each dispatch, answers at once
    /// with Core's typed empty-node answer. Enough to prove an allowed registry runs
    /// its scripted read — and a refused one never reaches it at all.
    struct Counting(Arc<AtomicUsize>);

    impl crate::reads::Dispatcher for Counting {
        fn read(
            &self,
            _target: &str,
            _kind: crate::reads::ReadKind,
            _cancel: &CancellationToken,
        ) -> Result<crate::reads::ReadAnswer, Arc<CoreError>> {
            self.0.fetch_add(1, SeqCst);
            Ok(crate::reads::ReadAnswer::Top(
                apprafter_core::top::TopRead::NoNodes,
            ))
        }
    }

    /// WI-808 (B77), the guarded registry itself: a refused registry refuses a live
    /// join of BOTH classes before any dispatch (the counter stays at zero), hands
    /// back the exact typed refusal — never a rebuilt error — keeps it through a lock
    /// and its unlock, answers it again at [`Registry::live_read_permission`] (the
    /// native node's and notifier's future gate), and an allowed registry runs its
    /// scripted read once.
    #[test]
    fn d5_live_fence_a_refused_registry_refuses_both_classes_and_an_allowed_one_reads() {
        let expected =
            crate::env::native_fence::gate(true, std::path::Path::new("/never/probed"), None)
                .expect_err("an unset sandbox refuses");
        let zero = Arc::new(AtomicUsize::new(0));
        let refused = Registry::with_live_read_permission(
            Err(expected.clone()),
            Arc::new(Counting(Arc::clone(&zero))),
        );
        for class in [InterestClass::Foreground, InterestClass::Notifier] {
            match refused.join_class(class, "prod", crate::reads::ReadKind::Status) {
                Err(JoinError::Refused(got)) => assert_eq!(got, expected),
                Err(other) => panic!("class {class:?} refused with {other:?}, not the fence"),
                Ok(_) => panic!("class {class:?} admitted a live read"),
            }
        }
        assert_eq!(
            refused.live_read_permission(),
            Err(expected.clone()),
            "the startup gate reads the same typed verdict"
        );
        // The lifecycle query stays lifecycle-only: open, and having started nothing.
        assert!(refused.admission_open());
        assert_eq!(zero.load(SeqCst), 0, "a refusal precedes every dispatch");
        // A lock and its unlock clear no refusal.
        refused.close_foreground();
        refused.resume_foreground();
        match refused.join("prod", crate::reads::ReadKind::Status) {
            Err(JoinError::Refused(got)) => assert_eq!(got, expected),
            Err(other) => panic!("the unlock answered {other:?}, not the fence"),
            Ok(_) => panic!("the unlock rehabilitated a refused store"),
        }

        let counted = Arc::new(AtomicUsize::new(0));
        let allowed =
            Registry::with_live_read_permission(Ok(()), Arc::new(Counting(Arc::clone(&counted))));
        let interest = allowed
            .join("prod", crate::reads::ReadKind::Top)
            .expect("an allowed registry admits");
        assert!(matches!(
            interest.wait(),
            crate::read_runtime::Answer::Made(crate::read_runtime::Outcome::Made(Ok(
                crate::reads::ReadAnswer::Top(apprafter_core::top::TopRead::NoNodes)
            )))
        ));
        assert_eq!(counted.load(SeqCst), 1, "exactly one scripted read");
    }

    /// WI-808 (B77), the actual Shell: a development build's fixture constructor
    /// (`None` in the extras — never an implicit bypass) fails closed against the
    /// shell's own store, refuses a live join of BOTH classes before any run, and
    /// keeps the typed refusal through a lock and its unlock — while the general
    /// shell stays fully usable: its settings, its store answer and its admission
    /// queries all work as always.
    #[test]
    fn d5_live_fence_a_refused_shell_refuses_joins_and_stays_usable() {
        let r = rig(unlocked_at_start(), fake());
        let expected = crate::env::native_fence::gate(true, r.shell.context.config_root(), None)
            .expect_err("this test build is enforced and no sandbox is set");
        assert_eq!(
            r.shell.reads.live_read_permission(),
            Err(expected.clone()),
            "the shell carries the fence's exact refusal"
        );
        for class in [InterestClass::Foreground, InterestClass::Notifier] {
            match r
                .shell
                .reads
                .join_class(class, "prod", crate::reads::ReadKind::Status)
            {
                Err(JoinError::Refused(got)) => assert_eq!(got, expected),
                Err(other) => panic!("class {class:?} refused with {other:?}, not the fence"),
                Ok(_) => panic!("class {class:?} admitted a live read"),
            }
        }
        // A lock and its unlock clear no refusal: the fence is static, above the
        // lock lifecycle.
        r.shell.reads.close_foreground();
        r.shell.reads.resume_foreground();
        match r.shell.reads.join("prod", crate::reads::ReadKind::Status) {
            Err(JoinError::Refused(got)) => assert_eq!(got, expected),
            Err(other) => panic!("the unlock answered {other:?}, not the fence"),
            Ok(_) => panic!("the unlock rehabilitated a refused store"),
        }
        // The general shell is untouched: its settings and its own store answer.
        assert!(!r.shell.settings.get().lock_on_start);
        let _now = r.shell.recheck();
    }

    /// WI-808: an explicitly allowed permission installed through the extras reaches
    /// the shell's registry — the native node's and notifier's future gate reads the
    /// same typed verdict — and the lifecycle query stays what it was: open, and free
    /// of any started work (this shell keeps Core's own dispatcher, so nothing ever
    /// joins it here).
    #[test]
    fn d5_live_fence_an_explicitly_allowed_permission_reaches_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store.set(unlocked_at_start()).unwrap();
        let shell = Shell::new_with(
            store,
            fake(),
            clock,
            Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            super::ShellExtras {
                live_read_permission: Some(Ok(())),
                ..super::ShellExtras::default()
            },
            |_| {},
        );
        assert!(shell.auth.settled(LONG));
        assert!(
            shell.reads.live_read_permission().is_ok(),
            "the allowed permission is installed"
        );
        assert!(shell.reads.admission_open(), "lifecycle admission is open");
    }

    // -----------------------------------------------------------------
    // WI-954: the MAIN close interception, its receipts and its
    // missing-shell handshake.
    // -----------------------------------------------------------------

    use crate::tray::close_core::policy::runtime::AskReceipt;

    /// The receipt→quit mapping: exactly the documented truth table — a
    /// submitted ask and an already-consumed grant are the only
    /// non-quit receipts.
    #[test]
    fn main_close_receipts_map_to_quit_exactly_as_documented() {
        assert!(!super::close_ask_needs_quit(AskReceipt::Submitted));
        assert!(!super::close_ask_needs_quit(AskReceipt::Quit));
        assert!(super::close_ask_needs_quit(AskReceipt::Dead));
        assert!(super::close_ask_needs_quit(AskReceipt::NotRunning));
        assert!(super::close_ask_needs_quit(AskReceipt::Lost));
    }

    struct FindCloseArm {
        prevent_line: Option<usize>,
        prevent_count: usize,
        handler_line: Option<usize>,
        main_line: Option<usize>,
    }

    impl syn::visit::Visit<'_> for FindCloseArm {
        fn visit_expr_method_call(&mut self, m: &syn::ExprMethodCall) {
            match m.method.to_string().as_str() {
                "prevent_close" => {
                    self.prevent_count += 1;
                    if self.prevent_line.is_none() {
                        self.prevent_line = Some(m.method.span().start().line);
                    }
                }
                "main_window_close_event" if self.handler_line.is_none() => {
                    self.handler_line = Some(m.method.span().start().line);
                }
                _ => {}
            }
            syn::visit::visit_expr_method_call(self, m);
        }

        fn visit_path(&mut self, path: &syn::Path) {
            let last = path.segments.last();
            if let Some(segment) = last {
                match segment.ident.to_string().as_str() {
                    "MAIN" if self.main_line.is_none() => {
                        self.main_line = Some(path.segments[0].ident.span().start().line);
                    }
                    // The handler is a plain crate call, not a method.
                    "main_window_close_event" if self.handler_line.is_none() => {
                        self.handler_line = Some(path.segments[0].ident.span().start().line);
                    }
                    _ => {}
                }
            }
            syn::visit::visit_path(self, path);
        }
    }

    /// The builder's `on_window_event` arm: the CloseRequested
    /// interception — destruction is prevented in exactly ONE
    /// unconditional place (the closure handed to the handler), only
    /// the MAIN window is intercepted, and the handler is the real
    /// entry. Syntax trees, not text: comments and strings cannot fake
    /// it.
    #[test]
    fn main_close_builder_arm_prevents_before_it_asks() {
        let file = syn::parse_file(include_str!("app.rs")).expect("app.rs parses");
        let mut scanner = FindCloseArm {
            prevent_line: None,
            prevent_count: 0,
            handler_line: None,
            main_line: None,
        };
        syn::visit::visit_file(&mut scanner, &file);
        // EXACTLY ONE destruction-prevention call site in the whole
        // crate: the arm's closure handed to the handler — construction
        // is unconditional, so no code path can close MAIN without
        // preventing destruction (the handler prevents FIRST; the
        // missing-shell fixtures prove the no-shell branch prevents
        // too).
        assert_eq!(
            scanner.prevent_count, 1,
            "destruction is prevented in exactly one unconditional place"
        );
        let prevent_line = scanner
            .prevent_line
            .expect("the arm prevents destruction synchronously");
        let handler_line = scanner
            .handler_line
            .expect("the arm routes through the real handler");
        assert!(
            prevent_line.abs_diff(handler_line) <= 2,
            "the prevent closure ({prevent_line}) is the handler call's own argument \
             ({handler_line})"
        );
        let main_line = scanner
            .main_line
            .expect("only the MAIN window is intercepted");
        assert!(
            main_line <= handler_line && handler_line - main_line <= 6,
            "the MAIN guard (line {main_line}) guards this handler (line {handler_line})"
        );
    }

    /// The missing-shell handshake, deterministically. Event before
    /// publication: the first event stores the intent against an empty
    /// cell; the publication then lands; and the second event — the
    /// exact consumption code the store/recheck arm runs when it finds
    /// the publication — consumes the intent and handles the close.
    /// Install order: the stored intent survives until the REAL
    /// `install`, which consumes it and schedules the one quit task.
    /// Both retire the shared leaf synchronously, before the held task
    /// runs; the atomic take plus the Shell-lifetime reservation make
    /// any interleaving of the two sides exactly-once.
    #[test]
    fn main_close_pending_fact_is_taken_exactly_once_across_the_event_install_race() {
        let dir = tempfile::tempdir().expect("the fixture dir");
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ops::test_clock::ManualClock::at(1_700_000_000_000));
        let build_shell = || {
            let store = crate::settings::SettingsStore::load(dir.path(), &*clock);
            Shell::new(
                store,
                Arc::new(crate::auth::FakeAuthenticator::new()),
                Arc::clone(&clock),
                Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
                crate::env::ToolSearchPath::known(Default::default(), PathSource::Explicit),
                false,
                |_| {},
            )
        };
        let build_app = |cell: &super::ShellCell| {
            super::builder(tauri::test::mock_builder(), cell.clone())
                .build(tauri::generate_context!(test = true))
                .expect("the mock app builds")
        };

        // Event-before-publication, deterministically: the first event
        // stores the intent against an empty cell (nothing consumes it
        // — there is nothing to recheck yet); the publication then
        // lands (install's set, through the test accessor); and the
        // SECOND event — the exact code the recheck arm runs when it
        // finds the publication — consumes the stored intent and
        // handles the close. Both consumption sides are the real
        // entry; the publication landing strictly between the store
        // and the recheck is the same two lines with the fact as the
        // only arbiter.
        let cell = super::ShellCell::default();
        let shell = build_shell();
        shell.hold_close_quit_tasks(true);
        let app = build_app(&cell);
        super::main_window_close_event(app.handle(), &cell, || {});
        assert!(
            cell.pending_close_quit_is_set(),
            "with no publication the intent stays stored"
        );
        assert!(shell.take_held_close_quit_task().is_none());
        assert!(
            cell.set_shell_for_test(Arc::clone(&shell)),
            "the publication lands once"
        );
        super::main_window_close_event(app.handle(), &cell, || {});
        assert!(
            !cell.pending_close_quit_is_set(),
            "the event with the shell present consumed the stored intent"
        );
        assert!(
            shell.take_held_close_quit_task().is_some(),
            "exactly one quit task was scheduled through the reservation"
        );
        assert!(
            !shell.close_leaf().consumer_ready(),
            "the shared leaf retired synchronously, before the task runs"
        );
        assert!(!shell.quitting(), "the held task has not run yet");

        // Install order: the stored intent survives until `install`.
        let cell = super::ShellCell::default();
        let shell = build_shell();
        shell.hold_close_quit_tasks(true);
        let app = build_app(&cell);
        super::main_window_close_event(app.handle(), &cell, || {});
        assert!(
            cell.pending_close_quit_is_set(),
            "with no publication the intent stays stored for the install"
        );
        assert!(shell.take_held_close_quit_task().is_none());
        super::install(&app, &cell, Arc::clone(&shell)).expect("the shell installs once");
        assert!(
            !cell.pending_close_quit_is_set(),
            "the install consumed the stored intent"
        );
        assert!(
            shell.take_held_close_quit_task().is_some(),
            "the install scheduled the one quit task through the reservation"
        );
        assert!(
            !shell.close_leaf().consumer_ready(),
            "the leaf retired before the held task runs"
        );
        assert!(!shell.quitting());
    }
}

#[cfg(test)]
#[path = "shell_tray_tests.rs"]
mod shell_tray_tests;
