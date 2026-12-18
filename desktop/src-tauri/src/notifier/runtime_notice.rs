// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native approval-notice dispatch leaf (WI-980): the runtime's one
//! seam between WI-977's carried notices and the app-injected native
//! transport. The hook fires on the one scheduler thread, AFTER an accepted
//! runtime publication, holding no guard of its own — never by re-reading
//! the Inbox and never from the tray counter — and gates on the facts of
//! NOW, outside every lock: the publication's own acceptance (a stale
//! toggle or pause verdict delivers nothing), the quit, a standing
//! protected pause, the app's `osNotify` preference, and the transport's
//! presence. One carried notice is one delivery attempt: the cycle hands
//! at most one notice per target, and nothing here re-reads, re-renders or
//! persists — the words are already generic target/count-only (B100), and
//! the durability of the Inbox was the commit's own concern (WI-977).
//!
//! The transport is injected once by the shell (`lib.rs`): on Linux it is
//! the app-owned plugin adapter (`crate::os_notices`), everywhere else the
//! explicit unavailable capability. No bus, no display and no plugin is
//! touched by this leaf itself, so the unit fixtures drive it with
//! synthetic transports; the owned-private-bus delivery proof runs in the
//! integration gate (`tests/notifier_native_bus.rs`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::super::words::ApprovalNotice;

/// What one native show answered, as typed units — the caller only logs
/// them, and the words never become a wire or stored type. `show()` only
/// QUEUES the payload (the plugin dispatches it on a background task);
/// the actual bus arrival is the delivery, and it is proven — never
/// assumed — by the owned-private-bus gate
/// (`tests/notifier_native_bus.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeOutcome {
    /// The OS accepted the queued show; the plugin's local identifier of
    /// the notice (its id stays trackable in the plugin's own tracker:
    /// the adapter registered action handling before any show, and keeps
    /// no history of its own).
    Queued { id: i32 },
    /// The native route or permission is explicitly absent this session;
    /// the fixed word says why. Nothing was queued.
    Unavailable(&'static str),
    /// The OS refused this one show; the reason is the adapter's own
    /// words, logged only — never a path or stored content.
    Refused(String),
}

/// The app-injected native transport: the ACTUAL adapter over the
/// app-owned plugin. One carried notice in, one typed outcome out — the
/// adapter alone owns the plugin, its bus and its permission; this leaf
/// owns none of them.
pub type NoticeTransport = Arc<dyn Fn(&ApprovalNotice) -> NoticeOutcome + Send + Sync>;

/// The `osNotify` preference projection, read FRESH at dispatch time —
/// outside every lock, so a mid-flight preference change is honored the
/// way the tray's packed projection is.
pub type NoticePreference = Arc<dyn Fn() -> bool + Send + Sync>;

/// What the shell injects once, before the runtime starts.
#[derive(Clone)]
pub struct NoticeHook {
    /// The actual native transport; `None` is the explicit unavailable
    /// capability, and [`NoticeHook::reason`] says why.
    pub transport: Option<NoticeTransport>,
    /// The preference gate, decided at dispatch time (never cached).
    pub os_notify: NoticePreference,
    /// The honest capability word when `transport` is `None`.
    pub reason: &'static str,
    /// The once-per-start latch for the unavailable word's log line.
    once: Arc<AtomicBool>,
}

impl NoticeHook {
    /// The explicit unavailable capability (WI-980): a start with no
    /// native route wired — not Linux, or the adapter refused — carries
    /// this hook, so the word and its one log line say so instead of a
    /// silent drop.
    pub fn unavailable(reason: &'static str) -> Self {
        Self {
            transport: None,
            os_notify: Arc::new(|| true),
            reason,
            once: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The capability word this start answers: `available` with a real
    /// transport, otherwise the fixed reason.
    pub fn capability(&self) -> &'static str {
        match self.transport {
            Some(_) => "available",
            None => self.reason,
        }
    }
}

impl Default for NoticeHook {
    /// The default is the honest unavailable capability, never a transport.
    fn default() -> Self {
        Self::unavailable("no native notice route was wired this start")
    }
}

impl std::fmt::Debug for NoticeHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoticeHook")
            .field("capability", &self.capability())
            .finish()
    }
}

impl NoticeHook {
    /// The live hook: the actual adapter transport and the fresh
    /// preference reader — the shape the shell builds on a supported
    /// start. `reason` stays empty: the capability word is `available`.
    pub fn live(transport: NoticeTransport, os_notify: NoticePreference) -> Self {
        Self {
            transport: Some(transport),
            os_notify,
            reason: "",
            once: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Said once per start: whether the unavailable word's one log line
    /// still owes its emission. The first caller takes it, every later
    /// cycle stays silent — one standing unavailability, one line.
    pub(crate) fn take_unavailable_line(&self) -> bool {
        !self.once.swap(true, Ordering::SeqCst)
    }
}
