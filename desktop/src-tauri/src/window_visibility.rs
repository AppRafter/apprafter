// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native producer of the frozen `window-visibility` event (§4.12, B81): the main
//! window's actual visibility facts, asked of the window and emitted on the app's
//! triggers — nothing kept between publishes, so every publication is a snapshot a page
//! that has just mounted, or a fresh page after a reload, still hears at its
//! `window_ready`.
//!
//! # Facts, never guesses
//!
//! The payload is [`WindowVisibility`]: `visible` as the window itself answers, and
//! `minimized` as it answers where that ask is trusted — null where it is not
//! ([`Support`]). Nothing is invented: a `visible` ask that fails publishes nothing (an
//! unknown is not a fact, and an invented hidden would pause reads that are on screen),
//! a `minimized` ask that fails is the contract's null, and an unsupported ask is never
//! even made. Losing the focus is no fact of its own: a focus change may publish the
//! unchanged facts — `visible` still true — and the focus itself is in no payload.
//!
//! # Who publishes what
//!
//! [`crate::window::reveal`] (the `window_ready` command and both reveal backstops)
//! publishes unconditionally: an early publication that went out before the page
//! listened — or before a reload replaced it — must not keep the first mounted page
//! from learning the facts. [`crate::window::show_and_focus`] (the second launch)
//! publishes as well, as do the window events that can accompany a visibility or
//! minimize change (`Focused`, `Resized`, in `app::builder`). No poller, no listener
//! generation, no new IPC: the page's frozen listener hears this one event.
//!
//! Tauri has no minimized event of its own: a platform that changes the window's
//! visibility without a `Focused` or `Resized` event (some desktops' iconify) is
//! published at the next such event or at the next show.

use apprafter_desktop_ipc::{WindowVisibility, WINDOW_VISIBILITY};
use tauri::{Emitter, Manager, Runtime, WebviewWindow};

/// Whether the window's minimized ask is trusted here, as the app's managed state: the
/// production start installs it once, from the captured backend env ([`crate::env`]'s
/// `minimized_supported`); a test's builder installs its own explicit answer. An app
/// without one — a fixture's shape, never production's — answers unsupported: unknown
/// is never discovered at publish time.
#[derive(Debug, Clone, Copy)]
pub struct Support(bool);

impl Support {
    /// The minimized ask is (`minimized_supported`) trusted — the production start's
    /// captured answer, or a test's stated one.
    pub fn new(minimized_supported: bool) -> Self {
        Self(minimized_supported)
    }

    /// The answer as the publishers ask it.
    pub fn minimized_supported(self) -> bool {
        self.0
    }
}

impl Default for Support {
    /// Unsupported: the ask is not made, and `minimized` is the contract's null.
    fn default() -> Self {
        Self(false)
    }
}

/// What asked facts are published as, under `minimized_supported`: the payload — or
/// `None`, publish nothing, when the visible ask failed. The minimized ask is consulted
/// only where it is supported, and a failed one is the contract's null.
fn decide(
    visible: tauri::Result<bool>,
    minimized_supported: bool,
    minimized: impl FnOnce() -> tauri::Result<bool>,
) -> Option<WindowVisibility> {
    let visible = visible.ok()?;
    let minimized = minimized_supported.then(minimized).and_then(Result::ok);
    Some(WindowVisibility { visible, minimized })
}

/// Ask the window's facts ([`decide`]) and emit them: the frozen event with the current
/// payload, on every call — a page that subscribes after an earlier publication hears
/// these facts at its `window_ready`, and nothing is kept that could keep a later
/// publication from going out. Nothing is published when the visible ask failed.
pub fn publish<R: Runtime>(window: &WebviewWindow<R>, minimized_supported: bool, why: &str) {
    let Some(facts) = decide(window.is_visible(), minimized_supported, || {
        window.is_minimized()
    }) else {
        tracing::warn!("{WINDOW_VISIBILITY}: the window's visibility was not asked ({why})");
        return;
    };
    if let Err(e) = window.emit(WINDOW_VISIBILITY, facts) {
        tracing::warn!("{WINDOW_VISIBILITY} was not delivered: {e}");
    }
}

/// [`publish`] with the app's managed [`Support`]: the production start (`run`) and a
/// test's builder install it. Without one the facts still go out, with `minimized` null.
pub fn publish_on<R: Runtime>(window: &WebviewWindow<R>, why: &str) {
    let minimized_supported = window
        .app_handle()
        .try_state::<Support>()
        .map(|support| support.minimized_supported())
        .unwrap_or_default();
    publish(window, minimized_supported, why);
}

#[cfg(test)]
#[path = "window_visibility_tests.rs"]
mod tests;
