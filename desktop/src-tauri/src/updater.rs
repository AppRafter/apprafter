// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Lock-gated, Rust-owned in-app updater bridge.
//!
//! All updater endpoints and public keys stay in Rust and `tauri.conf.json5`;
//! no `updater:*` capability is granted to the webview so plugin commands can
//! never bypass [`crate::app::admit_command`].

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use apprafter_core::UiError;
use apprafter_desktop_ipc::{UpdateCheck, UpdateInstallArgs, UpdateInstallResult};
use tauri::{AppHandle, Runtime};
use tauri_plugin_updater::UpdaterExt;

use crate::app::Shell;

/// Managed updater configuration derived once at startup.
pub struct UpdaterState {
    enabled: bool,
    is_appimage: bool,
    installing: AtomicBool,
}

impl UpdaterState {
    /// Create production updater state from startup flags.
    pub fn new(enabled: bool, is_appimage: bool) -> Self {
        Self {
            enabled,
            is_appimage,
            installing: AtomicBool::new(false),
        }
    }

    /// Updater state with in-app update network calls disabled (used by test-builds/rigs).
    pub fn disabled() -> Self {
        Self::new(false, false)
    }

    /// Whether in-app update checks are allowed for this build.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether this installation supports atomic in-app update replacement.
    pub fn can_auto_install(&self) -> bool {
        can_auto_install_for(cfg!(target_os = "linux"), self.enabled, self.is_appimage)
    }
}

struct InstallGuard<'a>(&'a AtomicBool);

impl Drop for InstallGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

/// Registers Tauri's updater plugin strictly for Rust-side calls.
pub fn plugin<R: Runtime>() -> impl tauri::plugin::Plugin<R> {
    tauri_plugin_updater::Builder::new().build()
}

/// Check the configured update feed for a newer signed release.
pub async fn check<R: Runtime>(
    app: &AppHandle<R>,
    state: &UpdaterState,
) -> Result<UpdateCheck, UiError> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    if !state.enabled() {
        return Ok(disabled_check(&current));
    }

    let updater = app
        .updater()
        .map_err(|err| sanitize_error(&err.to_string()))?;

    match updater.check().await {
        Ok(None) => Ok(UpdateCheck {
            current_version: current,
            available: false,
            latest_version: None,
            published_at: None,
            notes: None,
            can_auto_install: state.can_auto_install(),
            message: Some("You are running the latest version.".into()),
        }),
        Ok(Some(update)) => {
            let can_auto = state.can_auto_install();
            Ok(UpdateCheck {
                current_version: current,
                available: true,
                latest_version: Some(update.version),
                published_at: update.date.map(|d| d.to_string()),
                notes: update.body,
                can_auto_install: can_auto,
                message: (!can_auto).then(manual_install_note),
            })
        }
        Err(err) => {
            if is_missing_feed(&err) {
                Ok(UpdateCheck {
                    current_version: current,
                    available: false,
                    latest_version: None,
                    published_at: None,
                    notes: None,
                    can_auto_install: state.can_auto_install(),
                    message: Some("No published desktop update feed was found yet.".into()),
                })
            } else {
                Err(sanitize_error(&err.to_string()))
            }
        }
    }
}

/// Download, signature-verify, and install the confirmed release version.
pub async fn install<R: Runtime>(
    app: &AppHandle<R>,
    shell: Arc<Shell>,
    state: &UpdaterState,
    args: UpdateInstallArgs,
) -> Result<UpdateInstallResult, UiError> {
    if !state.enabled() {
        return Err(disabled_install_error());
    }
    if !state.can_auto_install() {
        return Err(safe_error(&manual_install_note()));
    }
    let expected = args.expected_version.trim();
    if expected.is_empty() {
        return Err(safe_error(
            "An expected release version is required before installing an update.",
        ));
    }
    if state
        .installing
        .compare_exchange(false, true, SeqCst, SeqCst)
        .is_err()
    {
        return Err(safe_error("An update installation is already in progress."));
    }
    let _guard = InstallGuard(&state.installing);

    let updater = app
        .updater()
        .map_err(|err| sanitize_error(&err.to_string()))?;
    let Some(update) = updater
        .check()
        .await
        .map_err(|err| sanitize_error(&err.to_string()))?
    else {
        return Err(safe_error("No update is currently available."));
    };

    if update.version != expected {
        return Err(safe_error(
            "A different update version is now available; check for updates again.",
        ));
    }

    let installed_version = update.version.clone();
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|err| sanitize_error(&err.to_string()))?;

    if args.relaunch {
        let _ = shell.begin_quit();
        let app_handle = app.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            app_handle.restart();
        });
    }

    Ok(UpdateInstallResult {
        installed_version,
        relaunching: args.relaunch,
    })
}

/// Answer returned when update checks are disabled (test builds or test rigs).
pub(crate) fn disabled_check(current_version: &str) -> UpdateCheck {
    UpdateCheck {
        current_version: current_version.to_string(),
        available: false,
        latest_version: None,
        published_at: None,
        notes: None,
        can_auto_install: false,
        message: Some("In-app update checks are disabled in test builds.".into()),
    }
}

/// Error returned when update installation is attempted while disabled.
pub(crate) fn disabled_install_error() -> UiError {
    safe_error("In-app update installation is disabled in test builds.")
}

fn can_auto_install_for(is_linux: bool, enabled: bool, is_appimage: bool) -> bool {
    if !enabled {
        return false;
    }
    if is_linux {
        is_appimage
    } else {
        true
    }
}

fn manual_install_note() -> String {
    "Auto-install is available on macOS, Windows, and Linux AppImage. Download the latest .deb or .rpm package from apprafter.dev/download.".into()
}

fn is_missing_feed(err: &tauri_plugin_updater::Error) -> bool {
    matches!(err, tauri_plugin_updater::Error::ReleaseNotFound) || err.to_string().contains("404")
}

fn safe_error(message: &str) -> UiError {
    UiError {
        code: None,
        message: message.to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

fn sanitize_error(raw: &str) -> UiError {
    let lower = raw.to_ascii_lowercase();
    let message = if lower.contains("signature") || lower.contains("minisign") {
        "Update signature verification failed. Please download manually from apprafter.dev/download."
    } else if lower.contains("target") && lower.contains("not found") {
        "No matching update artifact was published for this system yet."
    } else if lower.contains("network")
        || lower.contains("connect")
        || lower.contains("dns")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("status")
        || lower.contains("http")
    {
        "Could not reach the update feed. Check your network connection or download from apprafter.dev/download."
    } else {
        "Update check or install could not complete. Please download from apprafter.dev/download."
    };
    safe_error(message)
}

#[cfg(test)]
mod tests {
    use super::{can_auto_install_for, disabled_check, disabled_install_error, sanitize_error};

    #[test]
    fn auto_install_is_scoped_to_enabled_platforms_and_linux_appimage() {
        assert!(!can_auto_install_for(true, false, true));
        assert!(!can_auto_install_for(false, false, false));
        assert!(!can_auto_install_for(true, true, false));
        assert!(can_auto_install_for(true, true, true));
        assert!(can_auto_install_for(false, true, false));
    }

    #[test]
    fn disabled_helpers_return_safe_non_available_answers() {
        let check = disabled_check("0.2.0");
        assert_eq!(check.current_version, "0.2.0");
        assert!(!check.available);
        assert!(!check.can_auto_install);
        assert!(check.message.is_some());

        let err = disabled_install_error();
        assert!(err.code.is_none());
        assert!(err.message.contains("disabled"));
    }

    #[test]
    fn sanitize_error_drops_paths_and_tokens() {
        let sig = sanitize_error("minisign verify failed at /home/alice/secret");
        assert!(!sig.message.contains("/home/alice"));
        assert!(sig.message.contains("signature verification"));

        let net = sanitize_error("network timeout reaching https://secret.example/token=abc");
        assert!(!net.message.contains("token=abc"));
        assert!(net.message.contains("Could not reach"));
    }
}
