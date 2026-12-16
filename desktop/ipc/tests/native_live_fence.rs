// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-808: the live-only store fence consumed at native read admission — the guarded
//! registry, proven from outside the desktop crate over the mounted production leaves,
//! with Core's typed empty-node answer. No live cluster, no store, no environment:
//! the fence's verdict arrives as the guarded constructor's argument, exactly as the
//! startup hands it over; the gate's own cases (unset, missing, escape, sibling,
//! release pass) are pinned in `native_fence.rs`, and nothing here touches the
//! ambient store. A refused registry refuses a live join of BOTH classes before any
//! dispatch (a counting fixture stays at zero), hands back the exact typed
//! `outside_sandbox` refusal — never a rebuilt error — keeps it across lock and
//! unlock, answers it again at [`Registry::live_read_permission`] (the native node's
//! and notifier's future startup gate), and a closed class still refuses for its own
//! reason first. An allowed registry — permission decided on an owned store inside an
//! owned sandbox, the startup's shape — runs its scripted read once and shares it.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::cancel::CancellationToken;
use apprafter_core::error::CoreError;
use apprafter_core::top::TopRead;

#[path = "../../src-tauri/src/access_cell.rs"]
pub mod access_cell;
#[path = "../../src-tauri/src/access_pool.rs"]
pub mod access_pool;
#[path = "../../src-tauri/src/native_fence.rs"]
pub mod native_fence;
#[path = "../../src-tauri/src/read_admission.rs"]
pub mod read_admission;
#[path = "../../src-tauri/src/read_interest.rs"]
pub mod read_interest;
#[path = "../../src-tauri/src/read_registry.rs"]
pub mod read_registry;
#[path = "../../src-tauri/src/read_runtime.rs"]
pub mod read_runtime;
// The tool-path seam the mounted `reads.rs` consumes (`crate::env`, WI-1081): the
// real production type lives in the desktop crate's process-environment module;
// this fixture is its exact two-value contract, reading no environment.
#[path = "support/env_fixture.rs"]
pub mod env;
#[path = "../../src-tauri/src/reads.rs"]
pub mod reads;
#[path = "../../src-tauri/src/shared_access.rs"]
pub mod shared_access;
#[path = "../../src-tauri/src/shared_access_worker.rs"]
pub mod shared_access_worker;

use read_interest::InterestClass;
use read_registry::{JoinError, Registry};
use read_runtime::{Answer, Outcome};
use reads::{Dispatcher, ReadAnswer, ReadKind};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The counting fixture: records each dispatch's target, answers at once with Core's
/// typed empty-node answer. The evidence a refusal precedes every read.
struct Counting(Arc<Mutex<Vec<String>>>);

impl Dispatcher for Counting {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        lock(&self.0).push(target.to_string());
        Ok(ReadAnswer::Top(TopRead::NoNodes))
    }
}

fn counting() -> (Arc<Counting>, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    (Arc::new(Counting(Arc::clone(&calls))), calls)
}

/// The startup's verdict as the fence itself produces it: an unset sandbox refuses
/// before any path is probed — no store touched (the gate fixtures pin the rest).
fn refused() -> apprafter_core::UiError {
    native_fence::gate(true, Path::new("/never/probed"), None)
        .expect_err("an unset sandbox refuses a development read")
}

#[test]
fn a_refused_registry_refuses_both_classes_before_any_dispatch() {
    let expected = refused();
    let (dispatcher, calls) = counting();
    let registry = Registry::with_live_read_permission(Err(expected.clone()), dispatcher);
    for class in [InterestClass::Foreground, InterestClass::Notifier] {
        match registry.join_class(class, "prod", ReadKind::Status) {
            Err(JoinError::Refused(got)) => {
                assert_eq!(
                    got.code.as_deref(),
                    Some(native_fence::OUTSIDE_SANDBOX),
                    "the typed outside_sandbox refusal"
                );
                assert_eq!(got, expected, "the exact refusal, never rebuilt");
            }
            Err(other) => panic!("class {class:?} refused with {other:?}, not the fence"),
            Ok(_) => panic!("class {class:?} admitted a live read"),
        }
    }
    assert!(lock(&calls).is_empty(), "a refusal precedes every dispatch");
}

#[test]
fn the_refusal_is_static_across_lock_unlock_and_the_gate_answers_alike() {
    let expected = refused();
    let (dispatcher, calls) = counting();
    let registry = Registry::with_live_read_permission(Err(expected.clone()), dispatcher);
    // The admission query stays lifecycle-only: open here, though no join can ever
    // be admitted — and it has started no work.
    assert!(registry.admission_open());
    assert!(registry.admission_open_for(InterestClass::Notifier));
    // A files-store lock and its unlock clear nothing.
    registry.close_foreground();
    registry.resume_foreground();
    match registry.join("prod", ReadKind::Status) {
        Err(JoinError::Refused(got)) => assert_eq!(got, expected),
        Err(other) => panic!("the unlock answered {other:?}, not the fence"),
        Ok(_) => panic!("the unlock rehabilitated a refused store"),
    }
    // A protected lock's close and its reopen — the same typed verdict again.
    registry.pause_and_cancel();
    registry.resume();
    match registry.join_class(InterestClass::Notifier, "prod", ReadKind::Status) {
        Err(JoinError::Refused(got)) => assert_eq!(got, expected),
        Err(other) => panic!("the reopen answered {other:?}, not the fence"),
        Ok(_) => panic!("a reopen rehabilitated a refused store"),
    }
    assert!(lock(&calls).is_empty(), "still no read anywhere");
    // The same verdict the native node's and notifier's future gate reads.
    assert_eq!(registry.live_read_permission(), Err(expected));
    // A closed class refuses for its own reason first: the quit is terminal.
    registry.quit();
    assert!(matches!(
        registry.join("prod", ReadKind::Status),
        Err(JoinError::Closed)
    ));
}

#[test]
fn an_owned_sandbox_permission_admits_the_scripted_read_and_shares_it() {
    // The startup's shape: the gate decides on an owned store inside an owned
    // sandbox — `env::live_read_permission` is this same gate after its root
    // resolution — and the allowed verdict admits the scripted read.
    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    let store = sb.join("store");
    std::fs::create_dir_all(&store).unwrap();
    let sandbox = std::env::join_paths([&sb]).unwrap();
    let permission = native_fence::gate(true, &store, Some(sandbox.as_os_str()));
    assert!(
        permission.is_ok(),
        "an owned store inside the sandbox permits"
    );
    let (dispatcher, calls) = counting();
    let registry = Registry::with_live_read_permission(permission, dispatcher);
    let a = registry
        .join("prod", ReadKind::Top)
        .expect("an allowed registry admits the foreground");
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Top)
        .expect("an allowed registry admits the notifier to the same read");
    let (Answer::Made(Outcome::Made(Ok(left))), Answer::Made(Outcome::Made(Ok(right)))) =
        (a.wait(), b.wait())
    else {
        panic!("both consumers receive the scripted answer");
    };
    assert_eq!(left, right, "one dispatch, one shared answer");
    assert_eq!(
        lock(&calls).as_slice(),
        ["prod".to_string()],
        "exactly one scripted read"
    );
}
