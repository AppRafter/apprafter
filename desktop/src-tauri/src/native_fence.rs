// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The D5 non-release store fence (B77): in any development build — one with
//! `debug_assertions`, or the desktop's `test-build` feature (`env::fence_enforced`, the
//! compile boundary) — a live read, a node status or the notifier may open only a store
//! that resolves inside `APPRAFTER_SANDBOX`; anything else is refused with the
//! [`OUTSIDE_SANDBOX`] code before it materializes. A release build is never fenced:
//! [`gate`] answers at once, before any variable or path is looked at.
//!
//! The leaf is pure and mountable: it reads no environment itself. The store root, the raw
//! sandbox value and the build flavour arrive as arguments (`env::desktop_live_context`
//! injects them; the IPC fixture test `desktop/ipc/tests/native_fence.rs` mounts this file
//! and injects its own). Containment is decided on canonical paths, so a prefix sibling
//! (`/sandbox-evil` against `/sandbox`) and a symlink that escapes are rejected, and a
//! missing or unreadable store or root grants nothing: a development build fails closed.
//! `canonicalize` on those two injected paths is all it touches — it never opens a store,
//! a cluster or any other host resource.
//!
//! WI-808 consumes it: the app's startup computes the permission once, through
//! `env::live_read_permission` (the same authority `env::desktop_live_context` asks),
//! hands the verdict to the native read registry — whose admission refuses every join
//! with this exact typed refusal — and logs [`LIVE_READS_OFF`] once at start, only on
//! a refusal.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use apprafter_core::context::SANDBOX_ENV;
use apprafter_core::UiError;
use cli_core::CONFIG_DIR_ENV;

/// The code every refusal of this fence carries.
pub const OUTSIDE_SANDBOX: &str = "apprafter::desktop::outside_sandbox";

/// The one line a development build logs once at start, while its live reads and
/// notifications stay behind the fence. The app's startup emits it (WI-808); this
/// leaf only holds the exact wording.
pub const LIVE_READS_OFF: &str = "live reads and notifications are off: this development \
     build reads clusters only of a store inside APPRAFTER_SANDBOX";

/// Whether `store` may open for a live read: `Ok(())`, or the typed [`OUTSIDE_SANDBOX`]
/// refusal. `enforced` is the build flavour — `debug_assertions || test-build`, which
/// `env::fence_enforced` derives from the compile cfg and never from a caller's flag; a
/// release build's `false` answers at once. `sandbox` is the raw `APPRAFTER_SANDBOX`
/// value, or `None` when unset.
pub fn gate(enforced: bool, store: &Path, sandbox: Option<&OsStr>) -> Result<(), UiError> {
    if !enforced {
        return Ok(());
    }
    let Some(sandbox) = sandbox.filter(|value| !value.is_empty()) else {
        return Err(refusal(format!(
            "live reads are refused: {SANDBOX_ENV} is not set"
        )));
    };
    let roots: Vec<PathBuf> = std::env::split_paths(sandbox)
        .filter(|root| !root.as_os_str().is_empty())
        .collect();
    if roots.is_empty() {
        return Err(refusal(format!(
            "live reads are refused: {SANDBOX_ENV} names no directory"
        )));
    }
    let store = std::fs::canonicalize(store).map_err(|_| {
        refusal(
            "live reads are refused: the store does not resolve (missing, unreadable or a \
             broken link)",
        )
    })?;
    if roots
        .iter()
        .any(|root| std::fs::canonicalize(root).is_ok_and(|root| store.starts_with(&root)))
    {
        return Ok(());
    }
    Err(refusal(
        "live reads are refused: the store resolves outside the sandbox",
    ))
}

/// The typed refusal in the existing [`UiError`] shape: the fence's code, a message naming
/// why, and help naming the two variables — never their values, which are the user's own
/// paths, and a message reaches the UI.
pub fn refusal(message: impl Into<String>) -> UiError {
    UiError {
        code: Some(OUTSIDE_SANDBOX.into()),
        message: message.into(),
        help: Some(format!(
            "This development build reads clusters only of a store inside {SANDBOX_ENV}; set \
             it to the directory holding the store ({CONFIG_DIR_ENV}), or run a release build"
        )),
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}
