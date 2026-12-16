// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The producer's own proofs (WI-814): the decision over injected asks — minimized
//! carried where the OS says, null where the ask is unsupported (and so never made) or
//! fails, nothing published when the visible ask fails, hidden carried whatever
//! minimization says — the support a missing installation answers, and the backend-env
//! projection the production start captures, over injected facts. No window, no clock,
//! no host probe.

#[cfg(target_os = "linux")]
use std::ffi::OsStr;

use tauri::Error as TauriError;

use super::*;

/// The ask that must never be made: an unsupported minimized ask, whose answer — GTK's
/// Wayland guess — must not reach the wire as a fact.
fn never() -> tauri::Result<bool> {
    panic!("the minimized ask is never made where it is unsupported")
}

#[test]
fn d5_visibility_minimized_is_carried_where_the_os_says() {
    assert_eq!(
        decide(Ok(true), true, || Ok(true)),
        Some(WindowVisibility {
            visible: true,
            minimized: Some(true)
        })
    );
    assert_eq!(
        decide(Ok(true), true, || Ok(false)),
        Some(WindowVisibility {
            visible: true,
            minimized: Some(false)
        })
    );
}

#[test]
fn d5_visibility_an_unsupported_minimized_ask_is_never_made_and_stays_null() {
    assert_eq!(
        decide(Ok(true), false, never),
        Some(WindowVisibility {
            visible: true,
            minimized: None
        })
    );
}

#[test]
fn d5_visibility_a_failed_minimized_ask_is_null_never_false() {
    assert_eq!(
        decide(Ok(true), true, || Err(TauriError::WindowNotFound)),
        Some(WindowVisibility {
            visible: true,
            minimized: None
        })
    );
}

#[test]
fn d5_visibility_a_failed_visible_ask_publishes_nothing() {
    // An unknown is not a fact: nothing to publish, and no minimized ask either.
    assert_eq!(decide(Err(TauriError::WindowNotFound), true, never), None);
    assert_eq!(decide(Err(TauriError::WindowNotFound), false, never), None);
}

#[test]
fn d5_visibility_hidden_is_carried_whatever_minimization_says() {
    assert_eq!(
        decide(Ok(false), true, || Ok(false)),
        Some(WindowVisibility {
            visible: false,
            minimized: Some(false)
        })
    );
    // Minimized null where the OS does not say: hidden all the same.
    assert_eq!(
        decide(Ok(false), false, never),
        Some(WindowVisibility {
            visible: false,
            minimized: None
        })
    );
}

#[test]
fn d5_visibility_a_missing_support_answers_unsupported_and_an_explicit_one_is_carried() {
    // The fixture path's shape — no support installed — is the contract's null, never
    // a host discovery; an installed answer is the one used.
    assert!(!Support::default().minimized_supported());
    assert!(Support::new(true).minimized_supported());
    assert!(!Support::new(false).minimized_supported());
}

/// The production start's support comes from the backend-env projection, over injected
/// facts: a Wayland display in every spelling the captured rule opens one — the socket,
/// or the session type naming the socket — leaves the minimized ask unsupported.
#[test]
#[cfg(target_os = "linux")]
fn d5_visibility_a_wayland_backend_leaves_the_minimized_ask_unsupported() {
    use crate::env::minimized_supported_from;
    assert!(!minimized_supported_from((
        Some(OsStr::new("wayland-0")),
        None,
        None
    )));
    assert!(!minimized_supported_from((
        None,
        Some(OsStr::new("wayland")),
        None
    )));
    assert!(!minimized_supported_from((
        Some(OsStr::new("wayland-0")),
        Some(OsStr::new("x11")),
        Some(OsStr::new("wayland"))
    )));
}

/// And every X11 spelling keeps it supported: no backend fact at all, a forced X11
/// backend under a Wayland session (Xwayland), an empty socket GTK goes past, and a
/// wayland-forced backend with no socket or session fact — which the captured rule
/// does not read as a Wayland display.
#[test]
#[cfg(target_os = "linux")]
fn d5_visibility_an_x11_backend_keeps_the_minimized_ask_supported() {
    use crate::env::minimized_supported_from;
    assert!(minimized_supported_from((None, None, None)));
    assert!(minimized_supported_from((
        Some(OsStr::new("wayland-0")),
        None,
        Some(OsStr::new("x11"))
    )));
    assert!(minimized_supported_from((
        Some(OsStr::new("")),
        Some(OsStr::new("x11")),
        None
    )));
    assert!(minimized_supported_from((
        None,
        None,
        Some(OsStr::new("wayland"))
    )));
}
