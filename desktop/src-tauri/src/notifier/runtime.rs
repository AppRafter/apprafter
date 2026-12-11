// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native notifier's runtime (WI-812): the one concrete handle the shell
//! owns, constructed PURELY — no IO, no thread, no store — and the one named
//! thread [`start`](NotifierRuntime::start) launches (lib.rs, only after the
//! shell is installed), which derives the store key from the canonical CONFIG
//! root, opens the exclusive durable service on the prepared app-data root,
//! attaches the accepted cycle over the shared registry, and runs its cycles
//! sequentially — the cycle's own `max(start+60s, end+15s)` deadline — until
//! a terminal quit.
//!
//! Honesty: until the first real answer, [`info`](NotifierRuntime::info) and
//! the service access answer a safe existing-code error. A busy writer lock
//! means the second instance: `SecondInstance`, the thread ends, no read, no
//! lock stolen. Missing identity, an unusable notifier child or a failed open
//! is an explicit `StoreRefused` — never fatal to the shell — retried on a
//! store-change wake or on the spacing. The live-read fence is asked BEFORE
//! any establish IO, carried exactly, terminal.
//!
//! Lifecycle: the hook (and a born-locked start) applies each lock fact to
//! the control right after the registry (B85); the facts are retained until
//! the cycle attaches and replayed in order. Publication, the hook and the
//! quit share the control's ONE guard — a pause-verdict mismatch is stale in
//! either direction, nothing new publishes after a quit, the service releases
//! with its last owner, and a panicking cycle is never silently reused.
//!
//! Events: `pulse-changed` and `inbox-changed` go payloadless through the
//! caller's sink, outside every guard, only on an actual change.

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;

#[path = "runtime_control.rs"]
mod control;

#[path = "runtime_toggle.rs"]
mod toggle;

#[path = "runtime_lifetime.rs"]
mod lifetime;

/// WI-980's native approval-notice dispatch leaf: the after-publication
/// hook's seam and the one gate that runs outside every lock.
#[path = "runtime_notice.rs"]
mod notice;

pub use notice::{NoticeHook, NoticeOutcome, NoticePreference, NoticeTransport};

#[cfg(test)]
#[path = "runtime_lifetime_tests.rs"]
mod lifetime_tests;

pub(crate) use toggle::toggle_verdict;

pub use lifetime::{
    AlreadyBound, DeliveryObservation, NotifierTrayOwner, OwnerUnavailable, TerminalHook,
};

use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::{Context, UiError};
use apprafter_desktop_ipc::errors as codes;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState};

use crate::env;
use crate::ops::{Clock, Stamp};
use crate::read_registry::Registry;

use super::cycle::freshness::{Freshness, NotifierSnapshot};
use super::cycle::{CycleRefusal, NotifierCycle};
use super::inbox::{InboxError, StoreKey};
use super::instance_lock::LockError;
use super::service::{NotifierService, ServiceError};
use super::words::ApprovalNotice;

use control::RuntimeControl;

const THREAD_NAME: &str = "notifier-runtime";
/// The refusal retry's own cadence: the cycle's ordinary 60 s spacing.
const RETRY_CADENCE_MS: u64 = 60_000;
/// The refusal retry's catch-up floor: the cycle's ordinary 15 s.
const RETRY_FLOOR_MS: u64 = 15_000;
/// The safe existing-code error until a real answer exists.
const STARTING_MESSAGE: &str = "the notifier has not answered yet";
/// The explicit refusal when the CONFIG store's identity cannot be derived.
const IDENTITY_REFUSAL: &str = "the target store's identity is not readable";
/// The generic refusal when the exclusive service cannot open.
const OPEN_REFUSAL: &str = "the notifier store could not be opened";
/// The distinct actionable category (WI-968) for a privacy refusal: a
/// link, a wrong type, a wide or foreign object stood in the way. It names
/// the category, the account's own remedy and the honesty that the app
/// changed nothing — never a path and never any stored content.
const OPEN_REFUSED_PRIVATE: &str = "the notifier store was refused: something in the \
app's data directory is not private to this account (a link, a wrong type, or access \
open to other accounts) — nothing was changed; make the notifier folder and its files \
owned by this account and closed to every other account, then restart";
/// The distinct actionable category (WI-968) for a denied access: the OS
/// answered permission-denied on a path the store must open. No path, no
/// content — the category and the remedy only.
const OPEN_REFUSED_ACCESS: &str = "the notifier store was refused: the system denied an \
access needed to open it — nothing was changed; check the app data directory's ownership \
and permissions, then restart";
/// The honest terminal state when the scheduler itself failed.
const CYCLE_FAILED: &str = "the notifier's scheduler failed";

/// What the runtime asks the app to emit, payloadless — the page re-reads.
/// `Pulse` is `pulse-changed` (the published info changed), `Inbox` is
/// `inbox-changed` (the durable snapshot changed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkEvent {
    Pulse,
    Inbox,
}

/// The app's emit sink, given once at [`start`](NotifierRuntime::start);
/// called outside every guard, free to re-enter `info`.
pub type NotifierSink = Box<dyn Fn(SinkEvent) + Send + Sync>;

/// Everything the started thread needs, supplied once by lib.rs: the actual
/// vault-bearing context, the shared registry, the prepared app-data root,
/// the app's clock and the emit sink — carried, never read or opened. The
/// native approval-notice hook (WI-980) is injected beside it, once, by
/// [`NotifierRuntime::set_notice_hook`] before this start.
pub struct RuntimeStart {
    pub context: Context,
    pub registry: Arc<Registry>,
    pub app_data_root: PathBuf,
    pub clock: Arc<dyn Clock>,
    pub sink: NotifierSink,
}

enum Established {
    Ready(Arc<NotifierService>),
    SecondInstance,
    Refused(&'static str),
}

/// The runtime's authoritative establishment fact (WI-917): what the actual
/// exclusive-service lifecycle says about THIS runtime's ownership of the
/// notifier — the tray startup's gate truth, never a presentation label and
/// never inferred from a published word alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Establishment {
    /// No exclusive fact yet: the pure handle before any start, an
    /// establish attempt under way, a refused open being retried at the
    /// spacing, or a thread already ended by a pre-open refusal. Never
    /// permission.
    Pending,
    /// The exclusive service is retained by this runtime: the process owns
    /// the notifier. A post-establishment refusal — a cycle or contact
    /// refusal published while the service stays retained — is presentation
    /// and does not revoke this.
    Primary,
    /// The establish loop met the typed busy lock (`LockError::Busy`) and
    /// stood down: another instance owns the notifier; this one never
    /// does.
    SecondInstance,
    /// Terminal: quit was asked, or the scheduler failed and wound down.
    /// The runtime admits no new work from the fact's own instant — even
    /// while its cleanup still retains the service — and never owns again.
    Ended,
}

pub struct NotifierRuntime {
    control: RuntimeControl,
    /// The ONE terminal signal (WI-933), minted exactly once in `new`: the
    /// quit and wind-down producers' admission/delivery pair and the owner
    /// lease's pairing anchor — one Arc for the whole runtime's life.
    terminal: Arc<lifetime::EndSignal>,
    inner: Mutex<RuntimeInner>,
}

struct RuntimeInner {
    /// Set while the one thread lives; a second `start` is an explicit error.
    started: bool,
    service: Option<Arc<NotifierService>>,
    /// The scheduler's terminal failure (a caught panic's wind-down),
    /// retained BEFORE any handle goes: the ownership read refuses new work
    /// from the failure's own instant, even while the cleanup below still
    /// retains the service. Monotone — the thread never runs again.
    scheduler_failed: bool,
    /// The start's app clock, kept so an op executor can stamp a read's
    /// contact without reading a clock of its own (WI-817).
    clock: Option<Arc<dyn Clock>>,
    /// The start's emit sink, shared with the thread: a contact record's
    /// pulse hint goes through the actual sink, outside every guard.
    sink: Option<Arc<dyn Fn(SinkEvent) + Send + Sync>>,
    /// The start's native approval-notice hook (WI-980): carried to the
    /// thread, whose dispatches run outside every guard.
    notice: Option<notice::NoticeHook>,
}

/// The honest fixed refusal when the thread itself could not be started.
const START_FAILED: &str = "the notifier's thread could not be started";
/// The contact-only commits' restore gate: the cycle's own positive
/// spacing — the declared cadence is the caller's number, never history.
const CONTACT_CADENCE_MS: u64 = 60_000;
/// The one refusal when the store would not record a contact.
const CONTACT_REFUSED: &str = "the notifier store refused this contact";
/// The one refusal when no app clock exists to stamp a read's contact:
/// the pure handle before `start` — never a system-clock stamp.
const CONTACT_UNSTAMPED: &str = "the read's contact has no app clock to stamp it";
/// The one refusal when the app is quitting: no store write while the
/// runtime retains the service.
const CONTACT_QUITTING: &str = "the app is quitting; no contact is recorded";

fn ui_error(message: &str) -> UiError {
    UiError {
        code: Some(codes::INTERNAL.to_string()),
        message: message.to_string(),
        help: None,
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}

/// The refusal spacing's own deadline: the cycle's rule around the attempt.
fn refusal_deadline(began_ms: u64, ended_ms: u64) -> u64 {
    began_ms
        .saturating_add(RETRY_CADENCE_MS)
        .max(ended_ms.saturating_add(RETRY_FLOOR_MS))
}

/// The open refusal's actionable safe category (WI-968): the coded store
/// units keep their own distinct names — the identity refusal and the typed
/// busy verdict never reach this — and the open's privacy and access
/// failures each answer their own fixed line, so the page's one diagnostic
/// names the category and the account's remedy without ever exposing a
/// path or any stored content. A privacy refusal (`NotConfidential`: a
/// link, a wrong type, a wide or foreign object) and a denied access
/// (the OS's `PermissionDenied`) are distinct; every other coded failure —
/// the remaining IO kinds and the defensive generic arm — keeps the
/// honest generic line. Pure: nothing is probed, read or changed.
fn open_refusal(error: &ServiceError) -> &'static str {
    match error {
        ServiceError::Lock(LockError::Refused(InboxError::NotConfidential))
        | ServiceError::Store(InboxError::NotConfidential) => OPEN_REFUSED_PRIVATE,
        ServiceError::Lock(LockError::Refused(InboxError::Io(ErrorKind::PermissionDenied)))
        | ServiceError::Store(InboxError::Io(ErrorKind::PermissionDenied)) => OPEN_REFUSED_ACCESS,
        _ => OPEN_REFUSAL,
    }
}

impl Default for NotifierRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl NotifierRuntime {
    /// The shell's pure handle: nothing opens, nothing spawns, nothing
    /// enumerates. The thread is [`start`](Self::start)'s alone.
    pub fn new() -> Self {
        Self {
            control: RuntimeControl::new(),
            // The private Arc<EndSignal>, minted here exactly once (WI-933):
            // never re-minted, never fabricated anywhere else.
            terminal: Arc::new(lifetime::EndSignal::new()),
            inner: Mutex::new(RuntimeInner {
                started: false,
                service: None,
                scheduler_failed: false,
                clock: None,
                sink: None,
                notice: None,
            }),
        }
    }

    fn hold(&self) -> MutexGuard<'_, RuntimeInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current info, or the honest starting error — never an invented
    /// healthy state. Starts no read and samples no clock.
    pub fn info(&self) -> Result<NotifierInfo, UiError> {
        self.control
            .info()
            .ok_or_else(|| ui_error(STARTING_MESSAGE))
    }

    /// The tray's atomic native snapshot (WI-902): the published info and
    /// its fresh target names from ONE authoritative published generation —
    /// both answered under the control's single guard — judged at the
    /// caller's explicit `now_ms`. No IO, no registry read, no new poll, no
    /// thread and no clock read of its own; before any answer, the honest
    /// starting error. The fresh set applies the generation's own rule: a
    /// paused, refused, unreadable or pause-overtaken generation has none,
    /// and a disabled target is never in it.
    pub fn tray_snapshot(&self, now_ms: u64) -> Result<NotifierSnapshot, UiError> {
        let (info, freshness) = self.control.published();
        let info = info.ok_or_else(|| ui_error(STARTING_MESSAGE))?;
        Ok(NotifierSnapshot {
            fresh_targets: freshness.fresh_targets(&info, now_ms),
            info,
        })
    }

    /// The exclusive service once it is open — the inbox handlers' access.
    /// With no service, an honestly published refusal is the answer (never
    /// "starting" forever); before any answer, the starting error is.
    pub fn service(&self) -> Result<Arc<NotifierService>, UiError> {
        if let Some(service) = self.hold().service.clone() {
            return Ok(service);
        }
        match self.control.info() {
            Some(NotifierInfo {
                state: NotifierState::StoreRefused { reason },
                ..
            }) => Err(reason),
            _ => Err(ui_error(STARTING_MESSAGE)),
        }
    }

    /// The tray startup's authoritative establishment fact (WI-917): the
    /// runtime's OWN exclusive-service lifecycle, not a presentation label.
    /// [`Primary`](Establishment::Primary) rests on the retained service
    /// handle alone — the newest published word is presentation, and a
    /// post-establishment refusal (`StoreRefused` published while the cycle
    /// still runs, or a contact refusal) never revokes it. Nothing else
    /// ever grants it: constructing, establishing, a refused or retried
    /// open answer `Pending`; the typed busy verdict answers
    /// `SecondInstance`; a quit — or the scheduler's terminal failure —
    /// answers `Ended` from the fact's own instant, even while the
    /// wind-down still retains the service. A stale published `Running`
    /// proves nothing here.
    ///
    /// Linearization: one read samples the inner facts (the retained
    /// service, the failure flag) under the inner guard, DROPS it, then
    /// reads the control's quit fact and, if needed, its published word —
    /// the existing `service()` discipline, inner → control, with no
    /// nested guards. An observed quit or failure answers `Ended`.
    /// Otherwise `Primary` linearizes at the INNER sample: the service
    /// was retained and the failure flag was false then; a later false
    /// quit sample also excludes an earlier quit because quit is
    /// monotone. A failure between those samples may already have taken
    /// the service, so this read does not promise continuous retention
    /// through its return. The failure flag and take share one inner
    /// critical section; a later reader observes `Ended`. No IO, no store
    /// or bus open, no native
    /// startup, and no second lock: the existing guards, in the existing
    /// order.
    pub fn establishment(&self) -> Establishment {
        let (retained, failed) = {
            let inner = self.hold();
            (inner.service.is_some(), inner.scheduler_failed)
        };
        if failed || self.control.quitting() {
            return Establishment::Ended;
        }
        if retained {
            return Establishment::Primary;
        }
        if matches!(
            self.control.info(),
            Some(NotifierInfo {
                state: NotifierState::SecondInstance,
                ..
            })
        ) {
            return Establishment::SecondInstance;
        }
        Establishment::Pending
    }

    /// The terminal hook's once-only registration (WI-933): the shell's
    /// teardown entry, bound before `start` in the production order.
    /// Binding delivers nothing on its own authority — it answers the
    /// current fact: `Pending` before any producer's release, the delivered
    /// outcome when a release already landed, `AlreadyBound` on a second
    /// bind. The hook stays a pure Rust-native registration here; what the
    /// shell's wiring will call it for belongs to separately agreed
    /// interfaces, never this slice — no tray installation, no hide
    /// interception, no IPC event.
    pub fn bind_terminal(&self, hook: TerminalHook) -> Result<DeliveryObservation, AlreadyBound> {
        self.terminal.bind(hook)
    }

    /// The tray startup's OWNED service lease (WI-933) — off-main startup
    /// access only. Clones the REAL exclusive service first, under the same
    /// inner hold as `service()`, then inspects the terminal admission and
    /// the establishment fact, so a successful return pairs the actual
    /// service with the ONE signal minted at construction. The typed
    /// refusals stay exact: no exclusive fact yet answers `Pending` —
    /// including a missing service beside a later primary sample, because
    /// the acquisition linearizes at the clone and the bounded installer
    /// may retry; the typed busy verdict answers `SecondInstance`, never a
    /// parsed reason; quit or a failed scheduler answers `Ended` from the
    /// terminal's own instant, even while cleanup retains the service. A
    /// post-establishment `StoreRefused` closes nothing: the retained
    /// service stays primary and the lease answers. The pairing holds the
    /// writer lock through the lease's own life but promises no future
    /// lifecycle: a terminal after acquisition only turns `live` false.
    pub fn tray_owner(&self) -> Result<NotifierTrayOwner, OwnerUnavailable> {
        let service = self.hold().service.clone();
        if self.terminal.is_closed() {
            return Err(OwnerUnavailable::Ended);
        }
        match self.establishment() {
            Establishment::Ended => Err(OwnerUnavailable::Ended),
            Establishment::SecondInstance => Err(OwnerUnavailable::SecondInstance),
            Establishment::Pending => Err(OwnerUnavailable::Pending),
            Establishment::Primary => match service {
                Some(service) => Ok(NotifierTrayOwner::pair(service, Arc::clone(&self.terminal))),
                None => Err(OwnerUnavailable::Pending),
            },
        }
    }

    /// The foreground read's contact record (B24): the caller's explicit
    /// app-clock stamp (a status' genuine checked_at or the receipt), the
    /// one exclusive service, and — when the presented pulse changes — the
    /// payloadless pulse event through the ACTUAL sink, outside every
    /// guard. Terminal quit writes nothing; the durable stamp is monotone;
    /// a refused record is the runtime's own observable refusal (one
    /// published hint, one warn) and never hides behind the caller's
    /// genuine Core result.
    pub fn record_contact(&self, target: &str, at_ms: u64) -> Result<bool, UiError> {
        // Admission/quit linearization (sequential admission evidence): the
        // quit verdict is sampled FIRST, so a refused call makes no lookup
        // and no IO at all; a call admitted before the quit may finish its
        // atomic commit whole — no publication and no newly admitted write
        // happen after quit (evidence:
        // d5_notifier_runtime_b24_sequential_quit_admission_evidence_for_the_contact_write).
        if self.control.quitting() {
            return Err(ui_error(CONTACT_QUITTING));
        }
        let service = self.service()?;
        let contact = match service.record_contact(target, CONTACT_CADENCE_MS, at_ms) {
            Ok(contact) => contact,
            Err(error) => {
                tracing::warn!(?error, "the notifier store refused a contact record");
                let reason = ui_error(CONTACT_REFUSED);
                let info = self.state_info(NotifierState::StoreRefused {
                    reason: reason.clone(),
                });
                // A refusal is not numeric-current: the freshness goes with
                // it (WI-902).
                let publication =
                    self.control
                        .commit(Some(info), Freshness::Unknown, None, None, None);
                for event in publication.events {
                    self.emit(event);
                }
                return Err(reason);
            }
        };
        let events = self.control.present_contact(target, contact);
        let presented = !events.is_empty();
        for event in events {
            self.emit(event);
        }
        Ok(presented)
    }

    /// The one sink emission, after every guard has dropped: the
    /// start-retained sink, the very one the cycle's publications use.
    fn emit(&self, event: SinkEvent) {
        // The Arc leaves the guard in its own scoped statement: the sink
        // runs OUTSIDE every guard and may re-enter the runtime freely.
        let sink = self.hold().sink.clone();
        if let Some(sink) = sink {
            sink(event);
        }
    }

    /// The op-executor's contact record (B24, the node reads): the stamp is
    /// the runtime's own start-supplied app clock — no executor reads a
    /// clock of its own — and an absent clock (the pure handle before
    /// `start`) refuses honestly instead of stamping a system clock.
    pub fn record_read_contact(&self, target: &str) -> Result<bool, UiError> {
        let clock = self
            .hold()
            .clock
            .clone()
            .ok_or_else(|| ui_error(CONTACT_UNSTAMPED))?;
        self.record_contact(target, clock.now_ms())
    }

    /// The lock hook's fact (and a born-locked start's): pure memory through
    /// the control, woken only on a real change.
    pub fn apply_lock_state(&self, locked: bool, protected: bool, at_ms: u64) {
        self.control.apply_lock_state(locked, protected, at_ms);
    }

    /// A store change (or any actual work outside the lock hook): wake the
    /// scheduler — a refused start retries, a due cycle runs at once.
    pub fn wake(&self) {
        self.control.signal();
    }

    /// The terminal quit (WI-933): the producer's exact phase order —
    /// admission marked first (state only), then the control's own
    /// terminal transition, THEN the delivery after `control.quit`
    /// returns, holding no guard across the hook: fired exactly once.
    pub fn quit(&self) {
        self.terminal.mark_closed();
        self.control.quit();
        self.terminal.release_delivery();
    }

    /// Start the one named thread. An already-started (or quit) runtime is
    /// an explicit error, as is a spawn failure — which resets the flag and
    /// publishes the honest fixed refusal (see `fail_start`).
    pub fn start(self: &Arc<Self>, input: RuntimeStart) -> io::Result<()> {
        // The sink moves into ONE Arc the thread and the handle share, so a
        // contact record's hint goes through the actual sink (WI-817).
        let RuntimeStart {
            context,
            registry,
            app_data_root,
            clock,
            sink,
        } = input;
        let sink: Arc<dyn Fn(SinkEvent) + Send + Sync> = Arc::from(sink);
        {
            let mut inner = self.hold();
            if inner.started {
                return Err(io::Error::other("the notifier runtime is already started"));
            }
            if self.control.quitting() {
                return Err(io::Error::other("the notifier runtime was quit for good"));
            }
            inner.started = true;
            inner.clock = Some(Arc::clone(&clock));
            inner.sink = Some(Arc::clone(&sink));
        }
        let spawned = std::thread::Builder::new().name(THREAD_NAME.into()).spawn({
            let runtime = Arc::clone(self);
            move || runtime.serve(context, registry, app_data_root, clock, sink)
        });
        spawned.map(|_| ()).map_err(|_| self.fail_start())
    }

    /// The start's failure path: the flag resets, the fixed refusal
    /// publishes under the boundary; returns the caller's error.
    fn fail_start(&self) -> io::Error {
        self.hold().started = false;
        let publication = self.control.commit(
            Some(self.state_info(NotifierState::StoreRefused {
                reason: ui_error(START_FAILED),
            })),
            Freshness::Unknown,
            None,
            None,
            None,
        );
        for event in publication.events {
            self.emit(event);
        }
        io::Error::other(START_FAILED)
    }

    /// The test-only launcher of the very same failure path, with no spawn
    /// attempted: the flag goes up as a real start would, then fails.
    #[cfg(test)]
    fn simulated_spawn_failure(&self) -> io::Error {
        self.hold().started = true;
        self.fail_start()
    }

    /// The shell's one-time notice-hook injection (WI-980): the native
    /// approval-notice transport and the fresh `osNotify` preference
    /// reader, wired BEFORE [`Self::start`] in the production order — on
    /// Linux the app-owned plugin adapter (`native_notice`), everywhere
    /// else the explicit unavailable capability. A start without it runs
    /// with the honest unavailable word. Answers whether the hook is
    /// wired: a quit runtime refuses a late injection (false), never
    /// resurrecting dispatch after the end.
    pub fn set_notice_hook(&self, hook: NoticeHook) -> bool {
        if self.control.quitting() {
            return false;
        }
        self.hold().notice = Some(hook);
        true
    }

    /// The tests' stand-in for the thread's own service handle, so the
    /// wind-down's cleanup can be exercised without a live scheduler. Also
    /// the command handlers' seam (WI-813 A2): a real exclusive service on
    /// an owned root, retained so `service()` hands it to the handlers —
    /// the very access the started thread grants.
    #[cfg(test)]
    pub(crate) fn retain_service_for_test(&self, service: Arc<NotifierService>) {
        self.hold().service = Some(service);
    }

    /// The retained test handle goes: the exclusive lock releases with the
    /// last owner, so a test can reopen the same root/key and prove the
    /// durable read-state survived (WI-813 correction pass). Test-only.
    #[cfg(test)]
    pub(crate) fn release_service_for_test(&self) {
        let service = self.hold().service.take();
        drop(service);
    }

    /// A failed scheduler's wind-down: the terminal failure is retained
    /// under ONE hold before any handle goes — from that instant the
    /// ownership read refuses new work, though the cleanup below may still
    /// retain the service for a while — then every retained handle goes
    /// (the exclusive lock releases with them, the control detaches) and
    /// one safe fixed refusal publishes — the panic payload never logged.
    fn wind_down_failed(
        &self,
        clock: &Arc<dyn Clock>,
        sink: &Arc<dyn Fn(SinkEvent) + Send + Sync>,
    ) {
        let service = {
            let mut inner = self.hold();
            inner.scheduler_failed = true;
            // Admission in the SAME existing hold (WI-933): state only, no
            // callback ever under the guard.
            self.terminal.mark_closed();
            inner.service.take()
        };
        // The hold is RELEASED: delivery precedes the local service's drop
        // and the slower cleanup/publication, exactly the corrected
        // contract's order, guard-free.
        self.terminal.release_delivery();
        drop(service);
        self.control.detach();
        tracing::error!("the notifier's scheduler panicked; it will not run again this start");
        self.publish(
            clock,
            None,
            Some(self.state_info(NotifierState::StoreRefused {
                reason: ui_error(CYCLE_FAILED),
            })),
            Some(Freshness::Unknown),
            None,
            None,
            sink,
        );
    }

    /// The scheduler's whole life: a panic anywhere in it is never caught
    /// into a reused half-completed cycle — it winds down once.
    fn serve(
        self: Arc<Self>,
        context: Context,
        registry: Arc<Registry>,
        app_data_root: PathBuf,
        clock: Arc<dyn Clock>,
        sink: Arc<dyn Fn(SinkEvent) + Send + Sync>,
    ) {
        let driven = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.drive(context, registry, app_data_root, &clock, &sink);
        }));
        if driven.is_err() {
            self.wind_down_failed(&clock, &sink);
        }
    }

    fn drive(
        &self,
        context: Context,
        registry: Arc<Registry>,
        app_data_root: PathBuf,
        clock: &Arc<dyn Clock>,
        sink: &Arc<dyn Fn(SinkEvent) + Send + Sync>,
    ) {
        let cycle_clock = {
            let clock = Arc::clone(clock);
            move || clock.now_ms()
        };
        // The startup's live-read verdict is asked BEFORE any establish IO:
        // the exact typed refusal, terminal — no store opened, no read runs.
        if let Err(refused) = registry.live_read_permission() {
            let info = self.state_info(NotifierState::StoreRefused { reason: refused });
            self.publish(
                clock,
                None,
                Some(info),
                Some(Freshness::Unknown),
                None,
                None,
                sink,
            );
            return;
        }
        let (service, cycle) = loop {
            if self.control.quitting() {
                return;
            }
            // The wake generation and the attempt's begin are sampled BEFORE
            // the attempt: no wake during it is swallowed, and the spacing
            // measures the whole attempt.
            let seen = self.control.generation();
            let began = (Stamp::now(&**clock), clock.with_sleep_ms());
            match self.establish(&context, &app_data_root) {
                Established::Ready(service) => {
                    if self.control.quitting() {
                        // Never a half-initialized service after a quit.
                        drop(service);
                        return;
                    }
                    let cycle = Arc::new(NotifierCycle::new(
                        context,
                        registry,
                        Arc::clone(&service),
                        Box::new(cycle_clock),
                    ));
                    self.hold().service = Some(Arc::clone(&service));
                    self.control.attach(&cycle);
                    break (service, cycle);
                }
                Established::SecondInstance => {
                    // The first instance owns the notifier: this thread ends
                    // with the honest state and runs no read.
                    self.publish(
                        clock,
                        None,
                        Some(self.state_info(NotifierState::SecondInstance)),
                        Some(Freshness::Unknown),
                        None,
                        None,
                        sink,
                    );
                    return;
                }
                Established::Refused(message) => {
                    self.publish(
                        clock,
                        None,
                        Some(self.state_info(NotifierState::StoreRefused {
                            reason: ui_error(message),
                        })),
                        Some(Freshness::Unknown),
                        None,
                        None,
                        sink,
                    );
                    // The attempt's span: began before the identity/open
                    // above, ended here — max(start+60s, end+15s).
                    let ended = clock.now_ms();
                    if self.wait_until(clock, seen, refusal_deadline(began.0.wall_ms, ended), began)
                    {
                        return;
                    }
                }
            }
        };
        loop {
            if self.control.quitting() {
                break;
            }
            // Sampled before the cycle (see the establish loop): never lost.
            let seen = self.control.generation();
            let began = (Stamp::now(&**clock), clock.with_sleep_ms());
            // The toggle verdict the cycle is about to compute from (WI-819):
            // sampled immediately BEFORE `run_cycle`, so a write committed
            // while it ran refuses this whole report at its publication. The
            // protected-pause epoch is sampled the same way (WI-902): a
            // pause entered while the cycle ran demotes its freshness at
            // the publication, however the lock facts moved meanwhile.
            let toggles_epoch = self.control.toggle_epoch();
            let fresh_epoch = self.control.pause_epoch();
            let deadline = match cycle.run_cycle() {
                Ok(report) => {
                    let accepted = self.publish(
                        clock,
                        Some(&service),
                        Some(report.info),
                        Some(report.freshness),
                        Some(toggles_epoch),
                        Some(fresh_epoch),
                        sink,
                    );
                    // WI-980: the carried notices go to the native adapter
                    // only after an ACCEPTED publication, outside every
                    // guard, each target admitted immediately before its
                    // own transport against the epochs this report
                    // originated under and the facts of now — never from
                    // a refused report and never by re-reading the Inbox.
                    self.dispatch_approval_notices(
                        accepted,
                        toggles_epoch,
                        fresh_epoch,
                        &report.approval_notices,
                    );
                    report.deadline_ms
                }
                Err(refusal) => {
                    let reason = match refusal {
                        CycleRefusal::Fence(error) => *error,
                        CycleRefusal::Core(error) => UiError::from(&*error),
                    };
                    let info = self.state_info(NotifierState::StoreRefused { reason });
                    self.publish(
                        clock,
                        Some(&service),
                        Some(info),
                        Some(Freshness::Unknown),
                        Some(toggles_epoch),
                        None,
                        sink,
                    );
                    refusal_deadline(began.0.wall_ms, clock.now_ms())
                }
            };
            if self.control.quitting() || self.wait_until(clock, seen, deadline, began) {
                break;
            }
        }
        // Terminal: the thread is the service's last owner once its handle
        // and the cycle go; the lock releases with them, nothing reopens.
        let retained = self.hold().service.take();
        drop(retained);
        drop(cycle);
        drop(service);
    }

    /// One establish attempt: the CONFIG root's canonical identity (never
    /// the app-data one), then the exclusive open.
    fn establish(&self, context: &Context, root: &Path) -> Established {
        let key = match env::config_store_identifier(context.config_root()) {
            Ok(bytes) => match StoreKey::from_bytes(&bytes) {
                Ok(key) => key,
                Err(_) => return Established::Refused(IDENTITY_REFUSAL),
            },
            Err(_) => return Established::Refused(IDENTITY_REFUSAL),
        };
        match NotifierService::open(root, key) {
            Ok(service) => Established::Ready(Arc::new(service)),
            Err(ServiceError::Lock(LockError::Busy)) => Established::SecondInstance,
            Err(error) => Established::Refused(open_refusal(&error)),
        }
    }

    fn state_info(&self, state: NotifierState) -> NotifierInfo {
        let targets = self
            .control
            .info()
            .map(|info| info.targets.clone())
            .unwrap_or_default();
        NotifierInfo { state, targets }
    }

    /// Anchor the cycle's deadline before work. A backward wall step cannot
    /// extend its budget; forward steps and suspend count as elapsed time.
    fn wait_until(
        &self,
        clock: &Arc<dyn Clock>,
        seen: u64,
        deadline_ms: u64,
        (started, sleep_ms): (Stamp, u64),
    ) -> bool {
        let budget = deadline_ms.saturating_sub(started.wall_ms);
        matches!(
            self.control.wait_until(seen, budget, || {
                started
                    .elapsed_ms(&**clock)
                    .max(clock.with_sleep_ms().saturating_sub(sleep_ms))
            }),
            control::Wait::Quit
        )
    }

    /// Publish one runtime answer. The stale/quit verdict, the info and
    /// its freshness are ONE atomic step under the control's guard — the
    /// hook's and the quit's own — for both the pulse and Inbox. The sink
    /// runs outside every guard, delivering only hints committed before
    /// the quit. A cycle report's `epoch` is the toggle verdict it was
    /// computed under; every other publisher passes `None` (always
    /// current). `freshness` is the report's own presentation metadata
    /// (WI-902), `fresh_epoch` the protected-pause epoch it was sampled
    /// under — `None` for every non-report publisher, whose answer is
    /// never numeric-current. Answers whether the answer was ACCEPTED
    /// (WI-980): a quit, a stale toggle verdict or a stale pause verdict
    /// refuses the info arm, and only an accepted answer's own caller
    /// hook may run.
    #[allow(clippy::too_many_arguments)]
    fn publish(
        &self,
        clock: &Arc<dyn Clock>,
        service: Option<&NotifierService>,
        info: Option<NotifierInfo>,
        freshness: Option<Freshness>,
        epoch: Option<u64>,
        fresh_epoch: Option<u64>,
        sink: &Arc<dyn Fn(SinkEvent) + Send + Sync>,
    ) -> bool {
        // The durable snapshot first, under no runtime guard.
        let snapshot = service.and_then(|service| service.snapshot(clock.now_ms()).ok());
        let publication = self.control.commit(
            info,
            freshness.unwrap_or(Freshness::Unknown),
            snapshot,
            epoch,
            fresh_epoch,
        );
        for event in publication.events {
            sink(event);
        }
        publication.accepted
    }

    /// WI-980's after-publication dispatch, on the one scheduler thread,
    /// holding no guard: the carried notices of one accepted report go to
    /// the injected native transport, one attempt per notice (the cycle
    /// carries at most one per target), each outcome logged as its typed
    /// unit. The publication's own acceptance admits the BATCH; each
    /// target's admission is then decided immediately before its own
    /// transport call, against the epochs its report ORIGINATED under and
    /// the facts of NOW — a toggle write, a protected-pause entry (even
    /// one already lifted), a standing pause, the quit, a disabled target
    /// or an `osNotify` preference reading off since the sample sends
    /// nothing. No transport is the explicit unavailable capability: the
    /// word is said once per start, and nothing is invented in its place.
    /// No re-read of the Inbox, no persistence, no re-render: the words
    /// are WI-977's generic target/count-only B100, and a show is a QUEUE,
    /// never a confirmed delivery — the bus arrival is the confirmation,
    /// proven (never assumed) by the owned-private-bus gate.
    fn dispatch_approval_notices(
        &self,
        accepted: bool,
        toggles_epoch: u64,
        pause_epoch: u64,
        notices: &[ApprovalNotice],
    ) {
        if notices.is_empty() || !accepted {
            return;
        }
        let hook = match self.hold().notice.clone() {
            Some(hook) => hook,
            None => return,
        };
        if !(hook.os_notify)() {
            return;
        }
        let Some(transport) = hook.transport.clone() else {
            if hook.take_unavailable_line() {
                tracing::info!(
                    capability = hook.capability(),
                    "the native approval-notice route is unavailable; carried approval \
                     notices are logged only"
                );
            }
            return;
        };
        for notice in notices {
            if !self.notice_admitted(toggles_epoch, pause_epoch, &notice.target, &hook) {
                tracing::info!(
                    target = %notice.target,
                    "the approval notice's per-target admission refused"
                );
                continue;
            }
            match transport(notice) {
                NoticeOutcome::Queued { id } => {
                    tracing::info!(
                        target = %notice.target,
                        id,
                        "the approval notice was queued for native delivery; the bus \
                         arrival is the confirmation"
                    );
                }
                NoticeOutcome::Unavailable(reason) => {
                    tracing::warn!(
                        target = %notice.target,
                        reason,
                        "the native approval-notice route answered unavailable"
                    );
                }
                NoticeOutcome::Refused(why) => {
                    tracing::warn!(
                        target = %notice.target,
                        why,
                        "the native approval notice was refused"
                    );
                }
            }
        }
    }

    /// One target's admission, decided NOW — the very call before the
    /// transport, holding no guard. `toggles_epoch` is the toggle verdict
    /// epoch the report was computed under, `pause_epoch` the
    /// protected-pause epoch its freshness was sampled under: either no
    /// longer matching the control's CURRENT epoch means the world moved
    /// since — a toggle write, or a protected-pause entry (one already
    /// lifted again still moved its epoch) — and this report's notice is
    /// a stale generation that sends nothing. A standing protected pause,
    /// the quit, a target absent from or disabled in the published word,
    /// and an `osNotify` preference reading off each refuse too. No
    /// re-read of the Inbox, no store lock, no second admission record.
    fn notice_admitted(
        &self,
        toggles_epoch: u64,
        pause_epoch: u64,
        target: &str,
        hook: &NoticeHook,
    ) -> bool {
        if self.control.quitting()
            || self.control.toggle_epoch() != toggles_epoch
            || self.control.pause_epoch() != pause_epoch
            || self.control.protected_paused()
        {
            return false;
        }
        let admitted_target = self
            .control
            .info()
            .and_then(|info| info.targets.into_iter().find(|row| row.target == target))
            .is_some_and(|row| row.enabled);
        if !admitted_target {
            return false;
        }
        (hook.os_notify)()
    }
}
