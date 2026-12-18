// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native IO's own proofs (WI-913): the single-attempt gate, the
//! bounded racer, the portable fact folds and the anchor continuity
//! (same-identity refresh, watcher replacement, fail-closed identity
//! change, negative-proof retention), plus the accepted face built
//! from an owned presentation. Every test here is pure — injected
//! seams only, a park-and-poll block_on, no session bus, no ksni
//! service, no fake handle (ksni's handle has no public constructor,
//! so the real bus paths stay WI-900's).

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use futures_lite::future::{block_on, pending, ready};
use ksni::{OfflineReason, Tray};
use zbus::names::{OwnedUniqueName, UniqueName};
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use super::{
    spawn_outcome, tray_face, NativeIo, ProofOutcome, ShutdownOutcome, SpawnOutcome, Timed,
    UpdateOutcome,
};
use crate::tray::contract::{ActionSink, LockMenu, LossSink, Presentation};
use crate::tray::icon::{self, BaseImage};
use crate::tray::model::{Badge, TrayView};
use crate::tray::policy::{PreflightFact, ProofFact};
use crate::tray::probe;
use crate::PRODUCT_NAME;

/// A fresh IO over explicit inputs: the accepted face's stable id and
/// an arbitrary own pid.
fn io() -> NativeIo {
    NativeIo::new(PRODUCT_NAME.to_lowercase(), 4242)
}

/// A statically valid unique name, for pure proof inputs.
fn owner(name: &str) -> OwnedUniqueName {
    UniqueName::try_from(name)
        .unwrap_or_else(|_| panic!("test unique name {name:?} must be valid"))
        .into()
}

/// A statically valid object path, for pure proof inputs.
fn item_path(path: &str) -> OwnedObjectPath {
    ObjectPath::try_from(path)
        .unwrap_or_else(|_| panic!("test object path {path:?} must be valid"))
        .into()
}

/// A minimal view, the way the model builds one.
fn view() -> TrayView {
    TrayView {
        title: PRODUCT_NAME.into(),
        status_line: "1 approval pending".into(),
        tooltip_body: vec!["approvals & counts".into()],
        badge: Default::default(),
    }
}

/// An owned presentation over one rendered pixel emblem.
fn presentation(lock: LockMenu) -> Presentation {
    let base = BaseImage::new(1, 1, &[10, 20, 30, 40])
        .unwrap_or_else(|_| panic!("the test emblem must validate"));
    let icons = Arc::new(icon::render(&base, &Badge::default()));
    Presentation::new(view(), icons, lock)
}

/// A recording sink and the log it records into.
fn recorded() -> (
    ActionSink,
    Arc<Mutex<Vec<crate::tray::contract::TrayAction>>>,
) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink: ActionSink = {
        let log = Arc::clone(&log);
        Arc::new(move |action| log.lock().unwrap().push(action))
    };
    (sink, log)
}

/// A loss sink counting its calls.
fn loss_counter() -> (LossSink, Arc<Mutex<usize>>) {
    let count = Arc::new(Mutex::new(0usize));
    let sink: LossSink = {
        let count = Arc::clone(&count);
        Arc::new(move || *count.lock().unwrap() += 1)
    };
    (sink, count)
}

/// The proved registration shape the probe returns, over fixed names.
fn proved_verdict(watcher: &str, connection: &str, path: &str) -> probe::Registered {
    probe::Registered::Proved {
        watcher: owner(watcher),
        connection: owner(connection),
        path: item_path(path),
    }
}

#[test]
fn the_constructor_takes_nothing_and_marks_nothing() {
    let fresh = io();
    assert!(
        !fresh.attempt_spent(),
        "a fresh IO has not spent its one attempt"
    );
    assert!(
        !fresh.has_handle(),
        "a fresh IO holds no handle: explicit operations only"
    );
    assert!(
        fresh.registration().is_none(),
        "a fresh IO remembers no registration"
    );
}

#[test]
fn the_attempt_gate_grants_exactly_once() {
    let mut gated = io();
    assert!(
        gated.begin_attempt(),
        "the first ask is granted — and marks the attempt spent"
    );
    assert!(gated.attempt_spent());
    assert!(
        !gated.begin_attempt(),
        "the second ask is refused, for good"
    );
}

#[test]
fn a_spent_attempt_answers_without_touching_ksni() {
    let mut spent = io();
    assert!(spent.begin_attempt());
    let (sink, log) = recorded();
    let outcome = block_on(spent.spawn(
        presentation(LockMenu::Eligible),
        sink,
        None,
        Duration::from_secs(2),
    ));
    assert_eq!(outcome, SpawnOutcome::AttemptSpent);
    assert!(!spent.has_handle(), "a refused attempt retains no handle");
    assert!(
        log.lock().unwrap().is_empty(),
        "nothing dispatched anywhere"
    );
}

#[test]
fn operations_without_a_handle_report_honestly_and_ask_nothing() {
    let fresh = io();
    assert_eq!(
        block_on(fresh.update(presentation(LockMenu::Eligible), Duration::from_secs(1))),
        UpdateOutcome::MissingHandle,
        "no handle: nothing was sent"
    );
    let mut fresh = io();
    assert_eq!(
        block_on(fresh.shutdown(Duration::from_secs(1))),
        ShutdownOutcome::NotRunning,
        "no handle: nothing was asked of ksni"
    );
    assert!(
        !fresh.attempt_spent(),
        "a refused shutdown spends no attempt"
    );
}

#[test]
fn the_racer_answers_within_the_budget_and_reports_timeouts() {
    let instant = block_on(super::bounded(Duration::ZERO, ready(7u8)));
    assert_eq!(instant, Timed::Reply(7), "a ready reply needs no budget");
    let started = std::time::Instant::now();
    let timed_out = block_on(super::bounded(Duration::from_millis(30), pending::<u8>()));
    assert_eq!(
        timed_out,
        Timed::TimedOut,
        "a pending future loses the race"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the whole-race bound held"
    );
}

#[test]
fn spawn_failures_fold_to_the_honest_outcomes() {
    assert_eq!(
        spawn_outcome(ksni::Error::Watcher(zbus::fdo::Error::ServiceUnknown(
            "the name was not provided".into(),
        ))),
        SpawnOutcome::NoWatcher,
        "the watcher's honest absence"
    );
    assert_eq!(spawn_outcome(ksni::Error::WontShow), SpawnOutcome::NoHost);
    assert_eq!(
        spawn_outcome(ksni::Error::Dbus(zbus::Error::Unsupported)),
        SpawnOutcome::Unknown,
        "every other shape stays unknown"
    );
}

#[test]
fn preflight_verdicts_convert_to_portable_facts() {
    use super::preflight_fact;
    assert_eq!(
        preflight_fact(probe::Preflight::HostReady {
            watcher: owner(":1.10"),
        }),
        PreflightFact::HostReady,
        "the watcher's unique name is an observation, not a fact input"
    );
    assert_eq!(
        preflight_fact(probe::Preflight::NoWatcher),
        PreflightFact::NoWatcher
    );
    assert_eq!(
        preflight_fact(probe::Preflight::NoHost {
            watcher: owner(":1.10"),
        }),
        PreflightFact::NoHost
    );
    assert_eq!(
        preflight_fact(probe::Preflight::Unknown {
            reason: probe::Uncertain::OwnerChanged,
        }),
        PreflightFact::Unknown {
            reason: probe::Uncertain::OwnerChanged.reason(),
        },
        "the fixed words survive the fold"
    );
}

#[test]
fn only_a_proof_of_the_same_identity_is_anchored_and_negatives_keep_it() {
    let mut remembering = io();
    // The first proof anchors.
    let outcome = remembering.record(proved_verdict(":1.10", ":1.24", "/StatusNotifierItem"));
    assert_eq!(
        outcome,
        ProofOutcome::Anchored(ProofFact::Proved),
        "the first proof anchors its identity"
    );
    let anchored = remembering
        .registration()
        .expect("a proof is remembered")
        .clone();
    assert_eq!(anchored.watcher.as_str(), ":1.10");
    assert_eq!(anchored.connection.as_str(), ":1.24");
    assert_eq!(anchored.path.as_str(), "/StatusNotifierItem");

    // A negative answer keeps the anchor exactly as it was.
    let outcome = remembering.record(probe::Registered::ItemMissing {
        watcher: owner(":1.10"),
        why: probe::NotProven::IdAbsent,
    });
    assert_eq!(
        outcome,
        ProofOutcome::Anchored(ProofFact::ItemMissing),
        "the fact is reported whole"
    );
    assert_eq!(
        remembering.registration(),
        Some(&anchored),
        "a miss never moves the anchor"
    );

    // An unknown answer keeps the fixed words and the anchor too.
    let outcome = remembering.record(probe::Registered::Unknown {
        reason: probe::Uncertain::Timeout,
    });
    assert_eq!(
        outcome,
        ProofOutcome::Anchored(ProofFact::Unknown {
            reason: probe::Uncertain::Timeout.reason(),
        })
    );
    assert_eq!(remembering.registration(), Some(&anchored));
}

#[test]
fn a_watcher_owner_change_on_the_same_item_refreshes_the_anchor() {
    let mut remembering = io();
    let _ = remembering.record(proved_verdict(":1.10", ":1.24", "/StatusNotifierItem"));
    let outcome = remembering.record(proved_verdict(":1.50", ":1.24", "/StatusNotifierItem"));
    assert_eq!(
        outcome,
        ProofOutcome::Anchored(ProofFact::Proved),
        "the watcher's owner may move: the fresh proof anchors"
    );
    let anchored = remembering.registration().expect("still anchored");
    assert_eq!(
        (
            anchored.watcher.as_str(),
            anchored.connection.as_str(),
            anchored.path.as_str()
        ),
        (":1.50", ":1.24", "/StatusNotifierItem"),
        "the watcher owner refreshed, the item identity held"
    );
}

#[test]
fn a_different_item_identity_fails_closed_and_preserves_the_anchor() {
    let mut remembering = io();
    let _ = remembering.record(proved_verdict(":1.10", ":1.24", "/StatusNotifierItem"));
    let anchored = remembering
        .registration()
        .expect("the anchor stands")
        .clone();
    let outcome = remembering.record(proved_verdict(":1.99", ":1.77", "/StatusNotifierItem"));
    assert_eq!(
        outcome,
        ProofOutcome::IdentityChanged {
            anchored: anchored.clone(),
            observed: match super::proof_fact(proved_verdict(
                ":1.99",
                ":1.77",
                "/StatusNotifierItem"
            )) {
                (_, Some(observed)) => observed,
                _ => unreachable!("a proved verdict always carries its registration"),
            },
        },
        "the discontinuity is reported whole, both sides named"
    );
    assert_eq!(
        remembering.registration(),
        Some(&anchored),
        "the first proved identity is preserved for the caller, never overwritten"
    );
}

#[test]
fn a_moved_path_on_the_same_connection_is_an_identity_change() {
    let mut remembering = io();
    let _ = remembering.record(proved_verdict(":1.10", ":1.24", "/StatusNotifierItem"));
    let outcome = remembering.record(proved_verdict(":1.10", ":1.24", "/Elsewhere/Item"));
    let anchored = match &outcome {
        ProofOutcome::IdentityChanged { anchored, .. } => anchored.clone(),
        other => panic!("expected IdentityChanged, got {other:?}"),
    };
    assert_eq!(
        outcome,
        ProofOutcome::IdentityChanged {
            anchored: anchored.clone(),
            observed: match super::proof_fact(proved_verdict(":1.10", ":1.24", "/Elsewhere/Item")) {
                (_, Some(observed)) => observed,
                _ => unreachable!("a proved verdict always carries its registration"),
            },
        },
        "the item identity is connection and path; a moved item is not continuity"
    );
    assert_eq!(
        remembering.registration(),
        Some(&anchored),
        "the anchor survives a moved-path discontinuity, never overwritten"
    );
}

#[test]
fn unknown_verdicts_fold_without_claims() {
    use super::{preflight_fact, proof_fact};
    assert_eq!(
        proof_fact(probe::Registered::NoWatcher),
        (ProofFact::NoWatcher, None),
        "absence proves and remembers nothing"
    );
    assert_eq!(
        preflight_fact(probe::Preflight::NoWatcher),
        PreflightFact::NoWatcher
    );
}

#[test]
fn the_face_is_built_from_the_presentation_through_the_accepted_constructor() {
    let (sink, log) = recorded();
    let (on_loss, losses) = loss_counter();
    let mut face = tray_face(
        &presentation(LockMenu::Eligible),
        &super::Face {
            sink: Arc::clone(&sink),
            on_loss: Some(Arc::clone(&on_loss)),
        },
    );
    assert_eq!(
        face.id(),
        PRODUCT_NAME.to_lowercase(),
        "the stable SNI Id comes from the accepted face, never invented here"
    );
    assert_eq!(face.title(), PRODUCT_NAME);

    let presentation = presentation(LockMenu::Eligible);
    let pixmap = face.icon_pixmap();
    let rendered: Vec<_> = presentation.icons().iter().collect();
    assert_eq!(
        pixmap.len(),
        rendered.len(),
        "every rendered size, and no other"
    );
    for (icon, bitmap) in pixmap.iter().zip(&rendered) {
        assert_eq!(
            (icon.width, icon.height),
            (bitmap.size() as i32, bitmap.size() as i32)
        );
        assert_eq!(icon.data, bitmap.argb(), "KSNI's ARGB bytes, verbatim");
    }
    assert_eq!(
        face.tool_tip().description,
        "approvals &amp; counts",
        "the face escapes markup itself, as accepted"
    );
    let mut menu = face.menu();
    assert_eq!(menu.len(), 5, "header, separator, Open, Lock, Quit");
    menu.drain(..3);
    let lock_item = match menu.remove(0) {
        ksni::menu::MenuItem::Standard(item) => item,
        _ => panic!("expected the Lock standard item"),
    };
    (lock_item.activate)(&mut face);
    assert_eq!(
        *log.lock().unwrap(),
        vec![crate::tray::contract::TrayAction::Lock],
        "the retained sink dispatches send-and-return"
    );
    assert!(
        face.watcher_offline(OfflineReason::No),
        "a loss keeps the same service up and waiting"
    );
    assert_eq!(*losses.lock().unwrap(), 1, "the loss sink is told at once");
}

#[test]
fn the_budget_caps_are_the_parent_bounds() {
    assert_eq!(super::SPAWN_BUDGET, Duration::from_secs(2));
    assert_eq!(super::UPDATE_BUDGET, Duration::from_secs(10));
    assert_eq!(super::SHUTDOWN_BUDGET, Duration::from_secs(2));
    assert_eq!(probe::PROBE_TIMEOUT, Duration::from_secs(2));
}
