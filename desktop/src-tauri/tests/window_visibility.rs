// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The frozen `window-visibility` event as the producer actually wires it (WI-814): a
//! page that mounts after an earlier publication hears the current facts at its
//! `window_ready`, and a fresh page after a reload hears them again; with the support
//! the app manages stated explicitly, the payload is the wire's for both answers —
//! trusted asks the window and carries its answer, unsupported stays null without
//! asking.
//!
//! The mock window always answers visible and never minimized, and Tauri's mock runtime
//! never delivers window events; the facts' own variations and the error branches are
//! proven over injected asks in `src/window_visibility_tests.rs`. This target proves
//! the wiring where the mock permits it. Every receipt below is positive: a handoff is
//! an event the listener receives, never a silence a clock confirms.

// The shared rig's lock/watch helpers serve other integration targets.
#[allow(dead_code)]
mod common;

use std::sync::mpsc;
use std::time::Duration;

use apprafter_desktop::app::{self, ShellCell};
use apprafter_desktop::window;
use apprafter_desktop::window_visibility::Support;
use apprafter_desktop_ipc::WINDOW_VISIBILITY;
use common::{invoke, lock_off, rig};
use serde_json::{json, Value};
use tauri::test::{mock_builder, MockRuntime};
use tauri::{Listener, WebviewUrl, WebviewWindowBuilder};

/// The frozen event as an app delivers it.
fn listener(app: &tauri::App<MockRuntime>) -> mpsc::Receiver<String> {
    let (tx, heard) = mpsc::channel::<String>();
    app.listen_any(WINDOW_VISIBILITY, move |event| {
        let _ = tx.send(event.payload().to_string());
    });
    heard
}

/// The one payload the listener has, as the wire carries it (the emission happens
/// before the `window_ready` answer, so a published event is already waiting).
fn received(heard: &mpsc::Receiver<String>) -> Value {
    let payload = heard
        .recv_timeout(Duration::from_secs(5))
        .expect("the publication did not arrive");
    serde_json::from_str::<Value>(&payload).unwrap()
}

/// A page that mounts after an earlier publication still learns the facts at its
/// `window_ready`, and a fresh page after a reload hears them again: the first
/// `window_ready` publishes before anyone listens (an early backstop's publication, a
/// page still mounting), and nothing is kept from the pages that follow. The rig's app
/// installs no support: the fixture answer is the contract's null.
#[test]
fn d5_visibility_a_page_that_mounts_after_a_publication_hears_the_facts_at_window_ready() {
    let rig = rig(lock_off());
    // The early publication, before this page's listener exists.
    assert_eq!(invoke(&rig, "window_ready", json!({})), Ok(Value::Null));
    // The page mounts, subscribes, asks ready: it receives the current facts.
    let heard = listener(&rig._app);
    assert_eq!(invoke(&rig, "window_ready", json!({})), Ok(Value::Null));
    assert_eq!(
        received(&heard),
        json!({ "visible": true, "minimized": null })
    );
    // A reload's fresh page subscribes and asks ready: it receives them too.
    let reloaded = listener(&rig._app);
    assert_eq!(invoke(&rig, "window_ready", json!({})), Ok(Value::Null));
    assert_eq!(
        received(&reloaded),
        json!({ "visible": true, "minimized": null })
    );
}

/// With the support the app manages stated explicitly, the payload follows it, and the
/// publication is the real reveal path — again on a second reveal, nothing kept between
/// publishes: trusted, the window is asked and carries its answer (the mock's
/// `minimized` false); unsupported, the ask is not made and the wire carries null.
#[test]
fn d5_visibility_an_explicit_support_decides_the_minimized_ask_and_its_payload() {
    for (trusted, minimized) in [(true, json!(false)), (false, Value::Null)] {
        let app = app::builder(mock_builder(), ShellCell::default())
            .manage(Support::new(trusted))
            .build(tauri::generate_context!(test = true))
            .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();
        let heard = listener(&app);
        window::reveal(&window).unwrap();
        assert_eq!(
            received(&heard),
            json!({ "visible": true, "minimized": minimized }),
            "support {trusted}"
        );
        // The same facts once more: published all the same — a snapshot, not a change.
        window::reveal(&window).unwrap();
        assert_eq!(
            received(&heard),
            json!({ "visible": true, "minimized": minimized }),
            "support {trusted}, second reveal"
        );
    }
}
