// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approved tray's KSNI presentation half (WI-903, ADR-73): one [`SniTray`]
//! carries the pure [`TrayView`], caller-supplied multi-size [`Icon`] pixmaps,
//! the explicit [`LockMenu`] eligibility and a non-blocking [`ActionSink`], and
//! the `ksni::Tray` impl renders exactly those — stable id and title, the
//! supplied pixmaps (never re-derived counts), the model's words with markup
//! escaped at this boundary so every word stays literal. Callbacks only send
//! a [`TrayAction`]: no window, shell, store, clock, spawn, bus or
//! availability truth lives here — `watcher_online` touches nothing
//! (availability is the lifecycle module's alone, NOTE2163), `watcher_offline`
//! only tells the loss sink and keeps the service up, and an ineligible Lock
//! cannot dispatch.

use std::sync::Arc;

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, OfflineReason, ToolTip, Tray};

use crate::{tray::model::TrayView, PRODUCT_NAME};

/// One menu decision handed to the injected sink; the receiver owns it all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Lock,
    Quit,
}

/// The Lock item's truth, explicit: [`LockMenu::Eligible`] may dispatch;
/// [`LockMenu::Ineligible`] shows disabled, its reason in the label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockMenu {
    Eligible,
    Ineligible { reason: String },
}

/// The action sink: send and return, never wait — blocking freezes the menu.
pub type ActionSink = Arc<dyn Fn(TrayAction) + Send + Sync>;

/// The host-loss signal; the lifecycle invalidates its capability with it.
pub type LossSink = Arc<dyn Fn() + Send + Sync>;

/// The tray's KSNI face; building it starts nothing, tests need no bus.
pub struct SniTray {
    view: TrayView,
    icons: Vec<Icon>,
    lock: LockMenu,
    sink: ActionSink,
    on_loss: Option<LossSink>,
}

impl SniTray {
    /// Assembles the presentation over its explicit inputs.
    pub fn new(
        view: TrayView,
        icons: Vec<Icon>,
        lock: LockMenu,
        sink: ActionSink,
        on_loss: Option<LossSink>,
    ) -> Self {
        Self {
            view,
            icons,
            lock,
            sink,
            on_loss,
        }
    }
}

impl Tray for SniTray {
    fn id(&self) -> String {
        PRODUCT_NAME.to_lowercase()
    }

    fn title(&self) -> String {
        self.view.title.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        let body: Vec<String> = self
            .view
            .tooltip_body
            .iter()
            .map(|l| escape_markup(l))
            .collect();
        ToolTip {
            icon_name: String::new(),
            icon_pixmap: self.icons.clone(),
            title: escape_markup(&self.view.title),
            description: body.join("\n"),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.sink)(TrayAction::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let eligibility = self.lock.clone();
        let sink = Arc::clone(&self.sink);
        let lock_label = match &self.lock {
            LockMenu::Eligible => "Lock".to_string(),
            LockMenu::Ineligible { reason } => format!("Lock: {}", mnemonic(reason)),
        };
        vec![
            MenuItem::Standard(StandardItem {
                label: mnemonic(&self.view.status_line),
                enabled: false,
                ..StandardItem::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(item(
                format!("Open {PRODUCT_NAME}"),
                &self.sink,
                TrayAction::Open,
            )),
            MenuItem::Standard(StandardItem {
                label: lock_label,
                enabled: matches!(self.lock, LockMenu::Eligible),
                activate: Box::new(move |_| {
                    // A host that ignores `enabled` still dispatches nothing.
                    if matches!(eligibility, LockMenu::Eligible) {
                        sink(TrayAction::Lock);
                    }
                }),
                ..StandardItem::default()
            }),
            MenuItem::Standard(item("Quit".into(), &self.sink, TrayAction::Quit)),
        ]
    }

    fn watcher_online(&self) {}

    fn watcher_offline(&self, _reason: OfflineReason) -> bool {
        // Tell the lifecycle; keeping the service up marks nothing.
        if let Some(on_loss) = self.on_loss.as_ref() {
            on_loss();
        }
        true
    }
}

/// The tooltip's markup escaped: `&`, `<`, `>` become entities, so no target
/// name or reason is lost or turns a line into malformed markup.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A menu label: a literal `_` doubles, or the host eats it as access key.
fn mnemonic(text: &str) -> String {
    text.replace('_', "__")
}

/// A pressable item that sends one action.
fn item(label: String, sink: &ActionSink, action: TrayAction) -> StandardItem<SniTray> {
    let sink = Arc::clone(sink);
    StandardItem {
        label,
        activate: Box::new(move |_| sink(action)),
        ..StandardItem::default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn view(status: &str, body: &[&str]) -> TrayView {
        TrayView {
            title: PRODUCT_NAME.into(),
            status_line: status.into(),
            tooltip_body: body.iter().map(|line| (*line).to_string()).collect(),
            badge: Default::default(),
        }
    }

    fn icons() -> Vec<Icon> {
        vec![
            Icon {
                width: 1,
                height: 1,
                data: vec![0, 0, 0, 255],
            },
            Icon {
                width: 2,
                height: 2,
                data: vec![7; 16],
            },
        ]
    }

    /// A sink that records, and the log it records into.
    fn recorded() -> (ActionSink, Arc<Mutex<Vec<TrayAction>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink: ActionSink = {
            let log = Arc::clone(&log);
            Arc::new(move |action| log.lock().unwrap().push(action))
        };
        (sink, log)
    }

    fn sent(log: &Mutex<Vec<TrayAction>>) -> Vec<TrayAction> {
        log.lock().unwrap().clone()
    }

    /// Pops and presses the next standard item like a host would, disabled or
    /// not; returns the label and `enabled` it showed.
    fn press(menu: &mut Vec<MenuItem<SniTray>>, tray: &mut SniTray) -> (String, bool) {
        let item = match menu.remove(0) {
            MenuItem::Standard(item) => item,
            _ => panic!("expected a standard item next"),
        };
        let shown = (item.label.clone(), item.enabled);
        (item.activate)(tray);
        shown
    }

    #[test]
    fn the_tooltip_and_pixmaps_expose_the_model_as_supplied() {
        let (sink, log) = recorded();
        let tray = SniTray::new(
            view("AppRafter", &["approvals & counts", "t1 <unknown: why_y>"]),
            icons(),
            LockMenu::Eligible,
            sink,
            None,
        );
        assert_eq!(
            (tray.id().as_str(), tray.title().as_str()),
            ("apprafter", "AppRafter")
        );
        let tip = tray.tool_tip();
        assert_eq!(tip.title, "AppRafter");
        assert_eq!(
            tip.description, "approvals &amp; counts\nt1 &lt;unknown: why_y&gt;",
            "markup escapes; the literal words, underscore included, stay"
        );
        let pixmap = tray.icon_pixmap();
        assert_eq!(pixmap.len(), 2, "every supplied size, and no other");
        for (got, want) in pixmap.iter().zip(icons()) {
            assert_eq!((got.width, got.height), (want.width, want.height));
            assert_eq!(got.data, want.data);
        }
        assert!(sent(&log).is_empty(), "reading properties sends nothing");
    }

    #[test]
    fn activation_and_menu_dispatch_only_the_injected_actions() {
        let (sink, log) = recorded();
        let mut tray = SniTray::new(
            view("1 approval pending", &[]),
            icons(),
            LockMenu::Eligible,
            Arc::clone(&sink),
            None,
        );
        tray.activate(11, 22);
        assert_eq!(sent(&log), [TrayAction::Open], "the left activation opens");
        let mut menu = tray.menu();
        assert_eq!(menu.len(), 5, "header, separator, Open, Lock, Quit");
        assert_eq!(
            press(&mut menu, &mut tray),
            ("1 approval pending".into(), false),
            "label, not an action"
        );
        assert_eq!(sent(&log), [TrayAction::Open], "the header sends nothing");
        assert!(matches!(menu.remove(0), MenuItem::Separator));
        let mut dispatched = vec![TrayAction::Open];
        for (want, action) in [
            ("Open AppRafter", TrayAction::Open),
            ("Lock", TrayAction::Lock),
            ("Quit", TrayAction::Quit),
        ] {
            assert_eq!(press(&mut menu, &mut tray), (want.to_string(), true));
            dispatched.push(action);
            assert_eq!(sent(&log), dispatched, "{want} dispatches only itself");
        }
    }

    #[test]
    fn an_ineligible_lock_cannot_dispatch_even_for_a_manual_host() {
        let (sink, log) = recorded();
        let mut tray = SniTray::new(
            view("AppRafter is locked; waiting", &[]),
            icons(),
            LockMenu::Ineligible {
                reason: "already_unlocked &shown".into(),
            },
            Arc::clone(&sink),
            None,
        );
        let mut menu = tray.menu();
        menu.drain(..3); // header, separator and Open stand before Lock
        assert_eq!(
            press(&mut menu, &mut tray),
            ("Lock: already__unlocked &shown".into(), false),
            "reason literal, disabled"
        );
        assert!(sent(&log).is_empty(), "a manual host still gets nothing");
    }

    #[test]
    fn watcher_online_marks_nothing_and_offline_only_tells_the_loss_sink() {
        let (sink, log) = recorded();
        let losses = Arc::new(Mutex::new(0usize));
        let on_loss: LossSink = {
            let losses = Arc::clone(&losses);
            Arc::new(move || *losses.lock().unwrap() += 1)
        };
        let tray = SniTray::new(
            view("no pending approvals", &[]),
            icons(),
            LockMenu::Eligible,
            Arc::clone(&sink),
            Some(on_loss),
        );
        tray.watcher_online();
        assert!(
            sent(&log).is_empty() && *losses.lock().unwrap() == 0,
            "marks nothing"
        );
        assert!(
            tray.watcher_offline(OfflineReason::No),
            "the service stays up"
        );
        assert_eq!(*losses.lock().unwrap(), 1, "the loss sink is told at once");
        assert!(sent(&log).is_empty(), "a loss is not an action");
    }
}
