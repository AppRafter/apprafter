// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The production [`NativeExec`] over Tauri's own tray (`tray-icon` /
//! `muda`, the ADR 0073-planned backend): every ask hops to the main
//! thread through the Tauri APIs' own dispatch, the one construction
//! attempt is [`TrayIconBuilder::build`]'s typed result, the close
//! probe is the live icon's own `rect` observation and the stop moves
//! the icon onto the main thread for its removal (the platform Drop is
//! main-thread work on both macOS and Windows). Typed refusals carry
//! the fixed safe words; a refused or failed refresh is logged and
//! changes nothing the next accepted face would not repaint. Linux
//! never compiles this module: KSNI owns the Linux tray (ADR 0073),
//! the `tray-icon` Tauri feature stays off there, and nothing here is
//! on any Linux path.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Runtime};

use crate::tray::contract::{ActionSink, TrayAction};
use crate::tray::tauri::{action_of, NativeExec, NativeProbe, NativeUnknown, TrayApply, TrayLive};

/// The fixed honest words the executor publishes for its refusals —
/// sentences about the tray, never a raw error string.
const WORDS_ATTEMPT_FAILED: &str = "the tray icon did not start in this session";

/// The tray id the executor registers and removes by — one tray per
/// app, the id fixed at construction.
const TRAY_ID: &str = "apprafter";

/// The live tray's retained state: the icon handle and the menu it
/// shows. Removal goes through the app's own
/// [`AppHandle::remove_tray_by_id`] (dropping alone leaves the
/// registered entry in the resource table — d6b2052f), and the
/// platform drop of the returned handles is main-thread work, done by
/// [`TauriNative::remove`]'s hop.
struct LiveTray<R: Runtime> {
    icon: TrayIcon<R>,
    #[allow(dead_code)] // retained so the menu lives as long as the icon
    menu: Menu<R>,
}

/// The production executor over one `AppHandle`. It retains the handle
/// (the Tauri tray and menu constructors are `Manager`-bound — the
/// controller module's doc states the deviation), routes menu events to
/// the injected [`ActionSink`] while the tray is live, and keeps the
/// one live tray while the controller's proof stands. The tray
/// registers under the fixed [`TRAY_ID`]; the removal is the app's own
/// [`AppHandle::remove_tray_by_id`] — dropping the handles alone would
/// leave the registered tray in the resource table (d6b2052f).
pub struct TauriNative<R: Runtime> {
    app: AppHandle<R>,
    sink: ActionSink,
    /// The suppression bit the event closures captured: removal flips
    /// it before any cleanup, so stale menu and click events route
    /// nothing afterwards.
    live: TrayLive,
    tray: Mutex<Option<LiveTray<R>>>,
}

impl<R: Runtime> TauriNative<R> {
    /// Builds the executor over the app handle and the guarded action
    /// sink. PURE: no tray, no menu, no thread.
    pub fn new(app: AppHandle<R>, sink: ActionSink) -> Arc<Self> {
        Arc::new(Self {
            app,
            sink,
            live: TrayLive::new(),
            tray: Mutex::new(None),
        })
    }

    #[cfg(target_os = "macos")]
    /// The Dock's string badge label (B101): the same badge text the
    /// menu-bar title shows, set through Tauri's own macOS-cfg API —
    /// `Window::set_badge_label(Option<String>)` on the app's main
    /// window — `Some("1?")`, `Some("9+?")`, or `None` to clear it when
    /// the badge is hidden or paused. No AppKit binding of ours is
    /// involved: the label rides the runtime dispatcher (it queues to
    /// the loop off the main thread and runs inline on it), and a
    /// refused, failed or window-gone outcome is logged and changes
    /// nothing the next accepted face would not repaint. This is the
    /// label string only — no dock icon overlay is drawn and no visual
    /// claim is made.
    fn set_dock_badge(app: &AppHandle<R>, label: Option<&str>) {
        use tauri::Manager;
        let Some(window) = app.get_webview_window(crate::window::MAIN) else {
            tracing::warn!("the dock badge found no main window to label");
            return;
        };
        if let Err(error) = window.set_badge_label(label.map(str::to_string)) {
            tracing::warn!("the dock badge did not apply: {error}");
        }
    }

    #[cfg(target_os = "macos")]
    fn publish_dock_badge(&self, label: Option<String>) {
        let app = self.app.clone();
        let live = self.live.clone();
        if let Err(error) = self.app.run_on_main_thread(move || {
            if live.is_live() {
                Self::set_dock_badge(&app, label.as_deref());
            }
        }) {
            tracing::warn!("could not schedule the dock badge: {error}");
        }
    }

    /// Builds the menu over the accepted face: the disabled status
    /// header, a separator, then the fixed-id action items in the
    /// accepted truth. The Tauri menu constructors hop to the main
    /// thread themselves; a refused or failed build is the caller's
    /// typed error, never a half-menu.
    fn build_menu(&self, apply: &TrayApply) -> tauri::Result<Menu<R>> {
        let menu = Menu::new(&self.app)?;
        for (index, item) in apply.menu.iter().enumerate() {
            if index > 0 {
                menu.append(&PredefinedMenuItem::separator(&self.app)?)?;
            }
            let entry = if item.id.is_empty() {
                // The disabled header: it sends nothing, ever.
                MenuItemBuilder::new(&item.label).enabled(false)
            } else {
                MenuItemBuilder::with_id(item.id, &item.label).enabled(item.enabled)
            };
            menu.append(&entry.build(&self.app)?)?;
        }
        Ok(menu)
    }

    /// The menu-event router: fixed ids route to the guarded sink,
    /// everything else is logged and sends nothing. Tauri delivers the
    /// event on the main thread; the sink dispatches its guarded job and
    /// never blocks the menu.
    fn route_menu_event(sink: &ActionSink, id: &str) {
        match action_of(id) {
            Some(action) => sink(action),
            None => tracing::warn!("the tray menu sent an unknown id: {id}"),
        }
    }
}

impl<R: Runtime> NativeExec for TauriNative<R> {
    fn attempt(&self, apply: &TrayApply) -> Result<(), NativeUnknown> {
        // The ONE construction attempt. TrayIconBuilder::build hops to
        // the main thread and answers the platform's own registration
        // result; the menu, icon, tooltip and event listeners ride the
        // same build. A plain left-click opens (the KSNI activation
        // contract); the menu keeps its own right-click.
        let menu = self.build_menu(apply).map_err(|_| NativeUnknown {
            reason: WORDS_ATTEMPT_FAILED,
        })?;
        let menu_sink = Arc::clone(&self.sink);
        let click_sink = Arc::clone(&self.sink);
        let menu_live = self.live.clone();
        let click_live = self.live.clone();
        let mut builder = TrayIconBuilder::with_id(TRAY_ID)
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(move |_app, event| {
                // d6b2052f: a stale menu event routed after the removal
                // drops — the suppression bit flips before cleanup.
                if !menu_live.is_live() {
                    return;
                }
                Self::route_menu_event(&menu_sink, event.id().as_ref());
            })
            .on_tray_icon_event(move |_tray, event| {
                if !click_live.is_live() {
                    return;
                }
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    click_sink(TrayAction::Open);
                }
            });
        if let Some(icon) = apply.icon.as_ref() {
            builder = builder.icon(Image::new_owned(icon.rgba.clone(), icon.width, icon.height));
        }
        if let Some(tooltip) = apply.tooltip.as_ref() {
            builder = builder.tooltip(tooltip);
        }
        // B101: the badge text rides the menu-bar item's own title —
        // the NSStatusItem button title (tray-icon: macOS only;
        // Windows has no title and no taskbar overlay exists here, the
        // count stays in the icon and the tooltip).
        #[cfg(target_os = "macos")]
        if let Some(title) = apply.title.as_ref() {
            builder = builder.title(title);
        }
        match builder.build(&self.app) {
            Ok(icon) => {
                *self.tray.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(LiveTray { icon, menu });
                #[cfg(target_os = "macos")]
                self.publish_dock_badge(apply.title.clone());
                Ok(())
            }
            Err(_) => Err(NativeUnknown {
                reason: WORDS_ATTEMPT_FAILED,
            }),
        }
    }

    fn apply(&self, apply: &TrayApply) {
        if !self.live.is_live() {
            return;
        }
        // The tray guard is released BEFORE any setter: every Tauri
        // setter is a synchronous main-thread hop, and a main thread
        // blocked on this lock could never run the hop's answer.
        let icon = {
            let live = self.tray.lock().unwrap_or_else(PoisonError::into_inner);
            live.as_ref().map(|LiveTray { icon, .. }| icon.clone())
        };
        let Some(icon) = icon else {
            return;
        };
        // Each Tauri setter hops to the main thread; a refused or failed
        // hop is logged and the next accepted face repaints anyway.
        let icon_result = match apply.icon.as_ref() {
            Some(bitmap) => icon.set_icon(Some(Image::new_owned(
                bitmap.rgba.clone(),
                bitmap.width,
                bitmap.height,
            ))),
            None => icon.set_icon(None),
        };
        if let Err(error) = icon_result {
            tracing::warn!("the tray icon did not repaint: {error}");
        }
        if let Err(error) = icon.set_tooltip(apply.tooltip.as_ref()) {
            tracing::warn!("the tray tooltip did not apply: {error}");
        }
        // B101: the badge text follows the accepted view on the
        // menu-bar title and the Dock's string label alike, both
        // cleared when the badge is hidden or paused. macOS only: the
        // tray title is unsupported on Windows, and no taskbar overlay
        // exists here — the count stays in the icon and the tooltip.
        #[cfg(target_os = "macos")]
        {
            if let Err(error) = icon.set_title(apply.title.as_ref()) {
                tracing::warn!("the tray title did not apply: {error}");
            }
            self.publish_dock_badge(apply.title.clone());
        }
        match self.build_menu(apply) {
            Ok(menu) => {
                if let Err(error) = icon.set_menu(Some(menu)) {
                    tracing::warn!("the tray menu did not apply: {error}");
                }
            }
            Err(error) => tracing::warn!("the tray menu did not build: {error}"),
        }
    }

    fn probe(&self, deadline: Instant) -> NativeProbe {
        if !self.live.is_live() {
            return NativeProbe::ItemMissing;
        }
        // The tray guard is released BEFORE the wait: the observation
        // hops to the main thread and waits on the answer, and a main
        // thread blocked on this lock could never run the hop's answer.
        let icon = {
            let live = self.tray.lock().unwrap_or_else(PoisonError::into_inner);
            live.as_ref().map(|LiveTray { icon, .. }| icon.clone())
        };
        let Some(icon) = icon else {
            return NativeProbe::ItemMissing;
        };
        // The honest, bounded observation: the rect question is asked in
        // one queued main-thread job, and this wait ends no later than
        // the deadline. A busy or wedged loop answers the honest unknown
        // words within the caller's budget; the job's late answer lands
        // in a dropped receiver — no probe thread exists to hang.
        let (sender, receiver) = std::sync::mpsc::channel();
        let posted = self.app.run_on_main_thread(move || {
            // On the main thread the setter's own hop runs inline.
            let _ = sender.send(icon.rect());
        });
        match posted {
            Ok(()) => {
                match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Ok(Some(_))) => NativeProbe::Registered,
                    Ok(Ok(None)) => NativeProbe::ItemMissing,
                    Ok(Err(_)) => NativeProbe::Unknown(NativeUnknown {
                        reason: "the tray icon did not answer its probe",
                    }),
                    Err(_) => NativeProbe::Unknown(NativeUnknown {
                        reason: "the tray check did not answer in time",
                    }),
                }
            }
            // The loop is gone: the item is gone from the platform tray.
            Err(_) => NativeProbe::ItemMissing,
        }
    }

    fn remove(&self) {
        // d6b2052f, first: the suppression bit flips BEFORE any cleanup —
        // a stale menu or click event routed after this point drops
        // instead of dispatching.
        self.live.suppress();
        let retained = self
            .tray
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(retained) = retained else { return };
        // The app owns a second handle in its resource table. Unregister
        // that handle and drop both on the main thread, outside the mutex.
        let app = self.app.clone();
        if let Err(error) = self.app.run_on_main_thread(move || {
            #[cfg(target_os = "macos")]
            Self::set_dock_badge(&app, None);
            let removed = app.remove_tray_by_id(TRAY_ID);
            drop(removed);
            drop(retained);
        }) {
            tracing::warn!("could not schedule tray removal: {error}");
        }
    }
}
