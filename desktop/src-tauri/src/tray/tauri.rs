// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The macOS and Windows tray controller (WI-982, ADR 0073): the Tauri
//! `tray-icon` backend the ADR plans for macOS and Windows, hung off the
//! same accepted contracts the KSNI controller serves — the pure
//! [`Presentation`], the Shell-facing [`NativeSeam`] and the portable
//! capability [`Policy`]. The controller is portable by construction:
//! every native ask crosses the injected [`NativeExec`] face as typed
//! specs ([`TrayApply`], [`NativeProbe`]) — the production executor
//! ([`native::TauriNative`]) hops each ask to the main thread through
//! Tauri's own tray and menu APIs, while the fixtures drive a recording
//! stand-in. No KSNI, no bus, no Linux probe here, and no mock anywhere
//! on a production path.
//!
//! Honesty follows the accepted policy verbatim: construction is PURE;
//! [`TauriTrayController::start_oneshot`] is the one-shot activation
//! whose [`NativeExec::attempt`] is the single spawn attempt the policy
//! spends — [`TrayCapability::Available`] only after that attempt really
//! proved the icon registered, an error is the honest typed refusal and
//! never respawns, and every close permit is delivered only by a fresh
//! close check whose bounded native probe ([`NativeExec::probe`]) proved
//! the item still there. Ownership is injected — the installer hands the
//! controller the actual retained primary lease or nothing starts; a
//! `SecondInstance` never builds an icon. Menu words, the tooltip and
//! the Lock item's truth come verbatim from the accepted view
//! ([`compose`]); Open/Lock/Quit ride the same guarded [`ActionSink`]
//! every other backend uses. A lost live tray demands the window's
//! reveal through the injected reveal sink, exactly once per loss,
//! never one-shot.
//!
//! One deliberate deviation, stated for the reviewer: the production
//! executor retains a clone of the runtime's `AppHandle`, because the
//! Tauri tray and menu constructors are `Manager`-bound and there is no
//! handle-free way to build them. The executor never reaches the root,
//! the shell or any store, so no cycle exists; the delivery stops the
//! controller on every terminal path and drops the executor with it.
//! The KSNI controller needs no runtime handle; the Linux path keeps
//! that property unchanged.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apprafter_desktop_ipc::TrayCapability;

use crate::tray::contract::{LockMenu, LossSink, Presentation, TrayAction};
use crate::tray::policy::{NativeSeam, Ownership, Permit, Policy, PreflightFact, ProofFact};
use crate::tray::policy_seam::{CheckOrigin, CloseCheck};

/// The tray icon's muda menu id for the Open action, fixed so the menu
/// event's id routes without state.
pub const MENU_ID_OPEN: &str = "apprafter-tray-open";
/// The tray icon's muda menu id for the Lock action.
pub const MENU_ID_LOCK: &str = "apprafter-tray-lock";
/// The tray icon's muda menu id for the Quit action.
pub const MENU_ID_QUIT: &str = "apprafter-tray-quit";

/// The fixed honest words the controller publishes for its own negative
/// answers — sentences about the tray, never a raw error, path or datum
/// (the WI-898 wire contract for reasons).
const WORDS_INELIGIBLE: &str = "the tray is not available to prove a close";

/// Why one native attempt or probe says nothing: the executor's own
/// fixed safe words travel with the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeUnknown {
    /// The executor's safe words for the inability to say.
    pub reason: &'static str,
}

/// What the close check's native probe observed about this process's own
/// tray item: the portable proof the controller folds into its policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeProbe {
    /// The item is still registered with the platform tray.
    Registered,
    /// The item is gone from the platform tray.
    ItemMissing,
    /// Neither proof nor absence may be claimed.
    Unknown(NativeUnknown),
}

impl From<NativeProbe> for ProofFact {
    fn from(probe: NativeProbe) -> Self {
        match probe {
            NativeProbe::Registered => ProofFact::Proved,
            NativeProbe::ItemMissing => ProofFact::ItemMissing,
            NativeProbe::Unknown(unknown) => ProofFact::Unknown {
                reason: unknown.reason,
            },
        }
    }
}

/// One menu item's spec: the accepted words, the enabled truth and the
/// action its fixed id routes to (`None` for the disabled header).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemSpec {
    /// The item's fixed muda id (empty for the disabled header).
    pub id: &'static str,
    /// The label, access-key-escaped for the platform menu.
    pub label: String,
    /// Whether the item may dispatch.
    pub enabled: bool,
    /// The action the id routes to; `None` sends nothing (the header).
    pub action: Option<TrayAction>,
}

/// One accepted presentation's whole native face, composed by
/// [`compose`] and applied through [`NativeExec`]: the tooltip words,
/// the badge text as the platform title, the best icon bytes and the
/// menu. Pure data — no Tauri type, no platform here. The title is the
/// real shared [`Badge::text`] answer (`1?`, `?`, `9+?`, `9+`, or the
/// digit) — the same call the KSNI face renders — so the macOS menu-bar
/// title and the Dock's string label follow the accepted view verbatim;
/// a hidden or paused badge (the model's cleared view) composes `None`,
/// and the executor clears both labels on it. On Windows the title is
/// unsupported by the tray backend and no taskbar overlay exists: the
/// count stays in the icon and the tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayApply {
    /// The tooltip: the view's title line and its body joined.
    pub tooltip: Option<String>,
    /// The badge text as the platform title, straight from
    /// [`Badge::text`] — `None` clears it.
    pub title: Option<String>,
    /// The icon bytes to show: the accepted render closest to the
    /// platform's nominal size, or `None` before any accepted render.
    pub icon: Option<TrayIconBmp>,
    /// The menu: the disabled status header, Open, the Lock item in its
    /// current truth and Quit, in that order.
    pub menu: Vec<MenuItemSpec>,
}

/// The icon bytes one apply shows: the accepted render, copied once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIconBmp {
    /// The bitmap's width in pixels.
    pub width: u32,
    /// The bitmap's height in pixels.
    pub height: u32,
    /// The RGBA bytes, exactly width × height × 4.
    pub rgba: Vec<u8>,
}

/// The icon size the platform tray prefers; the compose picks the
/// accepted render closest to it (the KSNI renders are fixed sizes).
const PREFERRED_ICON_SIZE: u32 = 32;

/// A label for the platform's menus: a literal `&` doubles, or the menu
/// eats it as an access key (muda's accelerator prefix).
fn mnemonic(text: &str) -> String {
    text.replace('&', "&&")
}

/// The menu's action items, without the presentation header: Open, a
/// honestly disabled Lock (no view yet to prove eligibility from) and
/// Quit.
fn action_menu() -> Vec<MenuItemSpec> {
    vec![
        MenuItemSpec {
            id: MENU_ID_OPEN,
            label: mnemonic(&format!("Open {}", crate::PRODUCT_NAME)),
            enabled: true,
            action: Some(TrayAction::Open),
        },
        MenuItemSpec {
            id: MENU_ID_LOCK,
            label: "Lock".to_string(),
            enabled: false,
            action: Some(TrayAction::Lock),
        },
        MenuItemSpec {
            id: MENU_ID_QUIT,
            label: "Quit".to_string(),
            enabled: true,
            action: Some(TrayAction::Quit),
        },
    ]
}

/// Composes the accepted presentation into the native face: the same
/// words the KSNI adapter renders, this time as tooltip and menu specs —
/// the title and body lines as the tooltip, the status line as the
/// disabled header, Open/Lock/Quit with the Lock item's current truth.
/// The disabled Lock shows its honest reason; nothing here decides
/// policy, renders icons or talks to any platform.
pub fn compose(presentation: &Presentation) -> TrayApply {
    let view = presentation.view();
    let tooltip = {
        let mut lines = Vec::with_capacity(1 + view.tooltip_body.len());
        lines.push(view.title.clone());
        lines.extend(view.tooltip_body.iter().cloned());
        Some(lines.join("\n"))
    };
    // B101: the badge's text is the shared model's own answer, carried
    // verbatim — `1?`, `?`, `9+?`, `9+`, the digit, or `None` for the
    // cleared (hidden or paused) badge. No face re-derives it.
    let title = view.badge.text();
    let icon = presentation
        .icons()
        .iter()
        .min_by_key(|bitmap| bitmap.size().abs_diff(PREFERRED_ICON_SIZE))
        .map(|bitmap| TrayIconBmp {
            width: bitmap.size(),
            height: bitmap.size(),
            rgba: bitmap.rgba().to_vec(),
        });
    let mut menu = vec![MenuItemSpec {
        id: "",
        label: mnemonic(&view.status_line),
        enabled: false,
        action: None,
    }];
    menu.extend(action_menu());
    // The Lock item's truth rides the accepted presentation, never a
    // guess: eligible dispatches, ineligible shows disabled with its
    // own reason.
    let lock_label = match presentation.lock() {
        LockMenu::Eligible => "Lock".to_string(),
        LockMenu::Ineligible { reason } => format!("Lock: {}", mnemonic(reason)),
    };
    let lock = menu
        .iter_mut()
        .find(|item| item.id == MENU_ID_LOCK)
        .expect("the action menu carries the Lock item");
    lock.label = lock_label;
    lock.enabled = matches!(presentation.lock(), LockMenu::Eligible);
    TrayApply {
        tooltip,
        title,
        icon,
        menu,
    }
}

/// The one action a menu event's fixed id routes to, or `None` for an
/// unknown id — the executor routes, the sink decides.
pub fn action_of(id: &str) -> Option<TrayAction> {
    match id {
        MENU_ID_OPEN => Some(TrayAction::Open),
        MENU_ID_LOCK => Some(TrayAction::Lock),
        MENU_ID_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

/// The platform face every native ask crosses: typed specs in, typed
/// outcomes out — no Tauri type, no platform in the contract, so the
/// controller above it stays portable and the fixtures can drive a
/// recording stand-in. The production executor hops every ask to the
/// main thread; a refused hop is that ask's honest typed refusal.
pub trait NativeExec: Send + Sync {
    /// The ONE construction attempt: builds the tray icon over the
    /// accepted face and registers it with the platform tray. `Ok` is
    /// the platform's own registration proof; `Err` carries the fixed
    /// safe words for the honest refusal. Never retried by the caller —
    /// the policy's single spawn attempt is spent by any answer.
    fn attempt(&self, apply: &TrayApply) -> Result<(), NativeUnknown>;

    /// The coalesced refresh: applies the latest accepted face. Best
    /// effort — a refused or failed apply is logged by the executor and
    /// changes nothing the next accepted face would not repaint.
    fn apply(&self, apply: &TrayApply);

    /// The close check's native observation, bounded by the deadline:
    /// the executor waits no longer than it — a wedged or busy loop
    /// answers the honest unknown words within the caller's budget, and
    /// no probe thread exists to hang (the timeout only outlives one
    /// queued main-thread job, whose late answer lands unread).
    fn probe(&self, deadline: Instant) -> NativeProbe;

    /// The stop's native cleanup: removes the tray icon if one is
    /// live. Best effort, never certified.
    fn remove(&self);
}

/// The live tray's suppression bit (d6b2052f): the tray's menu and
/// click callbacks capture it when the tray is built; the removal
/// flips it BEFORE any cleanup, so a stale event routed after the tray
/// is gone drops instead of dispatching to the guarded sink. Portable
/// by construction: the production executor's event closures capture
/// the same bit, and the owned fixtures drive the same contract
/// against a recording stand-in — a removed tray routes nothing.
#[derive(Clone)]
pub struct TrayLive(Arc<AtomicBool>);

impl TrayLive {
    /// A live bit: events route until [`TrayLive::suppress`].
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }

    /// Whether events may still route.
    pub fn is_live(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// The removal's first act: every later event drops.
    pub fn suppress(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Default for TrayLive {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for TrayLive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_live() {
            "TrayLive(live)"
        } else {
            "TrayLive(suppressed)"
        })
    }
}

/// The controller's guarded state: the policy, the latest accepted
/// presentation and the sinks, one lock at a time, never external code
/// under a held lock.
struct Core {
    policy: Mutex<Policy>,
    presentation: Mutex<Faces>,
    /// Whether the one start already happened (spent by any outcome).
    started: AtomicBool,
    /// The external-loss latch: the FIRST stop drives the close
    /// admission hook once.
    loss_sent: AtomicBool,
    reveal: Option<LossSink>,
    external: Option<LossSink>,
}

struct Faces {
    latest: Option<Presentation>,
    dirty: bool,
    painting: bool,
}

impl Core {
    /// Drains the policy's reveal demand into the injected reveal sink:
    /// every loss of a live tray demands the window's reveal again.
    fn drain_reveal(&self) {
        let demanded = self
            .policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_reveal();
        if demanded {
            if let Some(reveal) = self.reveal.as_ref() {
                reveal();
            }
        }
    }

    /// The one external-loss delivery, latched: the close admission is
    /// invalidated synchronously, before any recovery re-check.
    fn notify_external_loss(&self) {
        if !self.loss_sent.swap(true, Ordering::SeqCst) {
            if let Some(external) = self.external.as_ref() {
                external();
            }
        }
    }

    /// Folds a fresh close check's native probe into the policy and
    /// builds the Shell-facing answer: the fact is what the probe
    /// observed, the permit only what the policy delivered.
    fn fold_close_check(
        &self,
        ticket: crate::tray::policy::Ticket,
        probe: NativeProbe,
    ) -> CloseCheck {
        let fact = ProofFact::from(probe);
        let mut policy = self.policy.lock().unwrap_or_else(PoisonError::into_inner);
        let reply = policy.proof(ticket, fact);
        drop(policy);
        self.drain_reveal();
        CloseCheck {
            fact,
            permit: reply.permit,
            origin: CheckOrigin::Current,
        }
    }

    /// The policy's own refusal fact for an ineligible close check: the
    /// fixed honest words, whatever gate refused.
    fn ineligible_fact(&self) -> ProofFact {
        let policy = self.policy.lock().unwrap_or_else(PoisonError::into_inner);
        match policy.ownership() {
            Ownership::SecondInstance => ProofFact::Unknown {
                reason: "another instance owns the tray",
            },
            Ownership::PrimaryPending => ProofFact::Unknown {
                reason: "sole ownership of the tray is not confirmed yet",
            },
            _ => ProofFact::Unknown {
                reason: WORDS_INELIGIBLE,
            },
        }
    }
}

/// The non-Linux tray controller: the concrete `Arc<dyn NativeSeam>` the
/// non-Linux installer injects. Construction is PURE; native work waits
/// for [`TauriTrayController::start_oneshot`] and the Primary gate.
pub struct TauriTrayController {
    core: Arc<Core>,
    exec: Arc<dyn NativeExec>,
}

impl TauriTrayController {
    /// Builds the controller over its explicit inputs — the injected
    /// platform face, the confirmed (or pending) ownership, the optional
    /// first owned presentation and the reveal/external-loss hooks. The
    /// menu's send-and-return sink belongs to the executor (it routes the
    /// menu events); the controller never dispatches actions itself.
    /// PURE: no thread, no native work, no icon. Native work waits for
    /// [`start_oneshot`].
    ///
    /// [`start_oneshot`]: TauriTrayController::start_oneshot
    pub fn new_with_external_loss(
        exec: Arc<dyn NativeExec>,
        ownership: Ownership,
        initial: Option<Presentation>,
        reveal: Option<LossSink>,
        external: Option<LossSink>,
    ) -> Arc<Self> {
        let mut policy = Policy::new();
        policy.set_ownership(ownership);
        Arc::new(Self {
            core: Arc::new(Core {
                policy: Mutex::new(policy),
                presentation: Mutex::new(Faces {
                    latest: initial,
                    dirty: false,
                    painting: false,
                }),
                started: AtomicBool::new(false),
                loss_sent: AtomicBool::new(false),
                reveal,
                external,
            }),
            exec,
        })
    }

    /// The one-shot activation (the KSNI controller's `start`, mirrored):
    /// the single spawn attempt the policy spends — under confirmed
    /// Primary, the accepted face is composed and handed to
    /// [`NativeExec::attempt`]; a proof makes the tray available, an
    /// error is the honest typed refusal and no attempt ever respawns.
    /// A second call and a stopped controller are refused; a non-primary
    /// owner never spends anything.
    pub fn start_oneshot(&self) -> Result<(), &'static str> {
        if self.core.started.swap(true, Ordering::SeqCst) {
            return Err("the tray controller was already started");
        }
        let (ticket, apply) = {
            let mut policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if policy.ownership() != Ownership::Primary {
                return Err("the tray controller is not the confirmed primary");
            }
            // The platform's own tray host is ready by construction on
            // the desktop targets; the real verdict is the attempt's.
            let permit = policy.admit_spawn(&PreflightFact::HostReady);
            let crate::tray::policy::SpawnPermit::Granted = permit else {
                return Err("the tray controller could not spend its one spawn attempt");
            };
            let presentation = {
                let mut faces = self
                    .core
                    .presentation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                faces.dirty = false;
                faces.latest.clone()
            };
            // The startup proof rides a refresh check (never a close
            // check): the startup itself delivers no permit.
            policy.refresh_requested();
            let ticket = policy.take_refresh();
            let apply = presentation.as_ref().map(compose);
            (ticket, apply)
        };
        // The ONE native attempt, outside every lock.
        let outcome = match apply.as_ref() {
            Some(apply) => self.exec.attempt(apply),
            // No accepted presentation yet: start with the bare face the
            // executor shows before any view exists — no badge text.
            None => self.exec.attempt(&TrayApply {
                tooltip: Some(crate::PRODUCT_NAME.to_string()),
                title: None,
                icon: None,
                menu: action_menu(),
            }),
        };
        let fact = match outcome {
            Ok(()) => ProofFact::Proved,
            Err(unknown) => ProofFact::Unknown {
                reason: unknown.reason,
            },
        };
        {
            let mut policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(ticket) = ticket {
                policy.proof(ticket, fact);
            } else {
                // No ticket was mintable (an ask raced the gate): the
                // proof still folds through a fresh refresh ask so the
                // capability moves honestly.
                policy.refresh_requested();
                if let Some(ticket) = policy.take_refresh() {
                    policy.proof(ticket, fact);
                }
            }
        }
        self.core.drain_reveal();
        match fact {
            ProofFact::Proved if self.core.loss_sent.load(Ordering::SeqCst) => {
                // Stop may have run before attempt() published its newly built handle.
                self.exec.remove();
                Err("the tray controller stopped during registration")
            }
            ProofFact::Proved => {
                self.request_apply();
                Ok(())
            }
            ProofFact::Unknown { reason } => Err(reason),
            _ => Err("the tray icon did not prove its registration"),
        }
    }

    /// One painter drains updates. A face published during a synchronous native
    /// call stays dirty, including one published while registration was in flight.
    fn request_apply(&self) {
        let mut faces = self
            .core
            .presentation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if faces.painting {
            return;
        }
        faces.painting = true;
        while faces.dirty && !self.core.loss_sent.load(Ordering::SeqCst) {
            faces.dirty = false;
            let latest = faces.latest.clone();
            drop(faces);
            if let Some(view) = latest {
                self.exec.apply(&compose(&view));
            }
            faces = self
                .core
                .presentation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
        }
        faces.painting = false;
    }
}

impl NativeSeam for TauriTrayController {
    fn set_presentation(&self, presentation: Presentation) {
        {
            let mut slot = self
                .core
                .presentation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            slot.latest = Some(presentation);
            slot.dirty = true;
        }
        // Only a live tray repaints; before the proof the attempt's
        // bare face is all the honesty there is.
        let live = {
            let policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            matches!(policy.capability(), TrayCapability::Available)
        };
        if live {
            self.request_apply();
        }
    }

    fn cached_capability(&self) -> TrayCapability {
        self.core.drain_reveal();
        self.core
            .policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .capability()
            .clone()
    }

    fn fresh_close_check(
        &self,
        budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        // The ticket is minted first: the policy's own gate answers
        // ineligible requests with their fixed words at once.
        let ticket = {
            let mut policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            policy.close_check_requested()
        };
        let Some(ticket) = ticket else {
            let fact = self.core.ineligible_fact();
            return Box::pin(std::future::ready(CloseCheck {
                fact,
                permit: None,
                origin: CheckOrigin::Current,
            }));
        };
        // The bounded native probe: the deadline travels INTO the
        // executor, whose main-thread hop waits no longer than it — a
        // wedged or busy loop answers the honest timeout words here, and
        // the late native answer lands in a dropped receiver. No probe
        // thread exists to hang: the only thing the timeout outlives is
        // one queued main-thread job.
        let deadline = Instant::now() + budget;
        let probe = self.exec.probe(deadline);
        let check = self.core.fold_close_check(ticket, probe);
        Box::pin(std::future::ready(check))
    }

    fn admits(&self, permit: &Permit) -> bool {
        let admitted = {
            let policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            policy.admits(permit)
        };
        if !admitted {
            self.core.drain_reveal();
        }
        admitted
    }

    fn stop_request(&self) {
        // The immediate stop truth first, then the terminal policy stop,
        // the latched loss notification, the reveal drain and the
        // best-effort native cleanup. Returns at once; nothing respawns.
        {
            let mut policy = self
                .core
                .policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            policy.stop_requested();
        }
        self.core.notify_external_loss();
        self.core.drain_reveal();
        self.exec.remove();
    }
}

/// The production executor over Tauri's own tray: the main-thread hops,
/// the one registration attempt and the honest removal. macOS and
/// Windows only — on Linux the KSNI backend is the tray (ADR 0073),
/// the `tray-icon` Tauri feature stays off, and even the Linux test
/// builds see only the recording stand-in.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod native;

#[cfg(test)]
#[path = "tauri/tauri_tests.rs"]
mod tests;
