// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's portable contract (WI-910): the shared action, menu
//! eligibility, sink and presentation types every backend hangs off
//! (ADR 0073) — [`TrayAction`], [`LockMenu`], [`ActionSink`] and
//! [`LossSink`], extracted verbatim from the KSNI adapter (which now
//! re-exports them), plus the owned portable [`Presentation`]: the latest
//! pure [`TrayView`] and [`LockMenu`] beside the rendered [`IconSet`]
//! under an `Arc`, so a controller holds one presentation and hands it to
//! any platform face. Nothing here touches ksni, a bus, a window, a clock
//! or a store: types in, types out.

use std::sync::Arc;

use crate::tray::icon::IconSet;
use crate::tray::model::TrayView;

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
    Ineligible {
        /// The honest words the disabled item shows: the model's own.
        reason: String,
    },
}

/// The action sink: send and return, never wait — blocking freezes the menu.
pub type ActionSink = Arc<dyn Fn(TrayAction) + Send + Sync>;

/// The host-loss signal; the lifecycle invalidates its capability with it.
pub type LossSink = Arc<dyn Fn() + Send + Sync>;

/// The tray's whole presentation, owned and portable: the latest view, the
/// Lock item's truth and the rendered icon sizes under one `Arc`, so a
/// clone shares one render across backends. A backend renders exactly
/// these inputs into its own face (the KSNI adapter builds its pixmaps and
/// menu words from them); nothing here knows any platform.
#[derive(Clone)]
pub struct Presentation {
    view: TrayView,
    icons: Arc<IconSet>,
    lock: LockMenu,
}

impl Presentation {
    /// Assembles the presentation over its explicit inputs.
    pub fn new(view: TrayView, icons: Arc<IconSet>, lock: LockMenu) -> Self {
        Self { view, icons, lock }
    }

    /// The latest view: title, status line, tooltip words and badge.
    pub fn view(&self) -> &TrayView {
        &self.view
    }

    /// The rendered sizes, smallest first, shared by every face.
    pub fn icons(&self) -> &Arc<IconSet> {
        &self.icons
    }

    /// The Lock item's current truth.
    pub fn lock(&self) -> &LockMenu {
        &self.lock
    }
}
