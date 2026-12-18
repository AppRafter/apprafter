// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-917's ownership fixtures: the establishment accessor's own coherent
//! suite, over the ACTUAL producers only — the real exclusive service, the
//! real establish/attach/quit/wind-down paths, the real publications. Every
//! verdict is asserted against the retained lifecycle facts (the handle,
//! the failure flag, the quit), never an enum-only truth table; every pass
//! waits for an EVENT (a published word, a reader's verdict, a released
//! lock) and never decides one by a clock. No native app, live cluster,
//! credential or network is involved.
//!
//! Named `d5_notifier_runtime_ownership_*`, so the scoped check
//! (`cargo test --lib d5_notifier_runtime`) selects them with the rest of
//! this suite.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apprafter_core::context::Context;
use apprafter_desktop_ipc::NotifierState;

use crate::env::{config_store_identifier, native_fence};
use crate::notifier::cycle::freshness::Freshness;
use crate::notifier::inbox::StoreKey;
use crate::notifier::instance_lock::WriterLock;
use crate::notifier::service::NotifierService;
use crate::ops::Clock;
use crate::read_registry::Registry;
use crate::reads::Dispatcher;

use super::super::{
    ui_error, Establishment, NotifierRuntime, RuntimeStart, SinkEvent, CYCLE_FAILED, OPEN_REFUSAL,
};
use super::{
    await_condition, await_info, await_service, lock, pieces, save_target, start,
    start_with_registry, Counting, TARGET,
};

/// The shared fixture pieces of a real wind-down's staging: a real
/// exclusive service retained the way the thread retains it, a real
/// published word, and the clock the publishers stamp with.
struct Retained {
    runtime: Arc<NotifierRuntime>,
    service: Arc<NotifierService>,
    clock: Arc<dyn Clock>,
    sink: Arc<dyn Fn(SinkEvent) + Send + Sync>,
}

/// A bare runtime over `pieces` with a real exclusive service retained the
/// way the establish loop retains it — the very access the started thread
/// grants — and nothing published yet.
fn retained(pieces: &super::Pieces) -> Retained {
    let runtime = Arc::new(NotifierRuntime::new());
    let key = StoreKey::from_bytes(
        &config_store_identifier(&pieces.config_root).expect("the root resolves"),
    )
    .expect("a declared key");
    let service =
        Arc::new(NotifierService::open(&pieces.app_data, key).expect("the fixture service opens"));
    runtime.retain_service_for_test(Arc::clone(&service));
    let clock: Arc<dyn Clock> = Arc::clone(&pieces.clock) as Arc<dyn Clock>;
    let sink: Arc<dyn Fn(SinkEvent) + Send + Sync> = Arc::new(|_| {});
    Retained {
        runtime,
        service,
        clock,
        sink,
    }
}

impl Retained {
    /// One real publication through the runtime's own `publish`, the word
    /// the running scheduler would put out.
    fn publish(&self, state: NotifierState) {
        self.runtime.publish(
            &self.clock,
            Some(&self.service),
            Some(self.runtime.state_info(state)),
            Some(Freshness::Unknown),
            Some(self.runtime.control.toggle_epoch()),
            None,
            &self.sink,
        );
    }
}

/// A bare handle owns nothing and refuses nothing into permission; a
/// refused, retried establish (the CONFIG identity unreadable) stays
/// `Pending` — and only the actual exclusive open of the retried start
/// moves the verdict to `Primary`.
#[test]
fn d5_notifier_runtime_ownership_pending_until_the_exclusive_open_answers() {
    let pieces = pieces(&[], false);
    let runtime = start(&pieces);
    let _ = await_info("the identity refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert_eq!(
        runtime.establishment(),
        Establishment::Pending,
        "a refused, retried open is no exclusive fact"
    );
    assert!(runtime.service().is_err(), "no service behind a refusal");

    // The store appears; the wake — the shell's own recheck call — retries
    // the real establish on the same runtime.
    std::fs::create_dir(&pieces.config_root).expect("the store appears");
    save_target(
        &Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
        TARGET,
    );
    runtime.wake();
    await_service("the retried establish opened", &runtime);
    assert_eq!(runtime.establishment(), Establishment::Primary);
}

/// A refused live-read fence is terminal for the thread before any
/// establish IO: the typed refusal is published, no read runs, and the
/// verdict stays `Pending` — the pre-open refusal never grants primary
/// permission.
#[test]
fn d5_notifier_runtime_ownership_a_refused_preopen_fence_stays_pending() {
    let pieces = pieces(&[TARGET], true);
    let expected = native_fence::gate(true, Path::new("/never/probed"), None)
        .expect_err("an unset sandbox refuses");
    let counted = Counting::new();
    let runtime = start_with_registry(
        &pieces,
        Registry::with_live_read_permission(
            Err(expected),
            Arc::clone(&counted) as Arc<dyn Dispatcher>,
        ),
    );
    let _ = await_info("the fence refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    assert_eq!(
        runtime.establishment(),
        Establishment::Pending,
        "the pre-open refusal is no exclusive fact"
    );
    assert!(runtime.service().is_err());
    assert_eq!(counted.call_count(), 0, "no read behind the fence");
}

/// The real busy path: a second runtime's establish meets the first's
/// exclusive lock, publishes the typed busy verdict, and stands down — the
/// accessor answers `SecondInstance` for it and `Primary` for the holder,
/// from the same two retained lifecycles.
#[test]
fn d5_notifier_runtime_ownership_a_busy_lock_answers_second_instance() {
    let pieces = pieces(&[TARGET], true);
    let first = start(&pieces);
    await_service("the first instance owns", &first);
    assert_eq!(first.establishment(), Establishment::Primary);

    let second = Arc::new(NotifierRuntime::new());
    let counted = Counting::new();
    second
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&counted) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink: Box::new(|_| {}),
        })
        .expect("the second runtime starts");
    let _ = await_info("the typed busy verdict", &second, |info| {
        matches!(info.state, NotifierState::SecondInstance)
    });
    assert_eq!(
        second.establishment(),
        Establishment::SecondInstance,
        "the busy verdict is the second instance's own typed state"
    );
    assert!(second.service().is_err(), "no service behind the verdict");
    assert_eq!(counted.call_count(), 0, "the second instance reads nothing");
    assert_eq!(first.establishment(), Establishment::Primary);
}

/// THE ownership rule: the cycle-refusal publication goes out exactly as
/// the running runtime puts it (runtime.rs's report-failure shape — the
/// word publishes WHILE the service stays retained), and the accessor
/// keeps answering `Primary` — the retained handle is the authority, the
/// published word is presentation. The word alone never grants either:
/// with the handle gone the same refusal is no exclusive fact at all.
#[test]
fn d5_notifier_runtime_ownership_a_post_establishment_refusal_never_revokes_primary() {
    let pieces = pieces(&[TARGET], true);
    let retained = retained(&pieces);
    assert_eq!(retained.runtime.establishment(), Establishment::Primary);

    retained.publish(NotifierState::StoreRefused {
        reason: ui_error(OPEN_REFUSAL),
    });
    let info = retained.runtime.info().expect("the refusal is published");
    assert!(
        matches!(info.state, NotifierState::StoreRefused { .. }),
        "the fixture really published the refusal: {info:?}"
    );
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Primary,
        "the retained service is primary through the published refusal"
    );
    assert!(retained.runtime.service().is_ok());

    retained.runtime.release_service_for_test();
    drop(retained.service);
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Pending,
        "the refusal word alone never grants anything"
    );
    assert!(retained.runtime.service().is_err());
}

/// The quit refuses new work at once — deterministically, with no thread:
/// the retained handle is still there (the slow cleanup has not run) and
/// the last published word is the stale `Running`, and the verdict is
/// still `Ended` — the stale word never proves ownership.
#[test]
fn d5_notifier_runtime_ownership_quit_refuses_at_once_while_the_handle_is_retained() {
    let pieces = pieces(&[TARGET], true);
    let retained = retained(&pieces);
    retained.publish(NotifierState::Running);
    assert_eq!(retained.runtime.establishment(), Establishment::Primary);

    retained.runtime.quit();
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Ended,
        "the quit disallows new work from its own instant"
    );
    assert!(
        retained.runtime.service().is_ok(),
        "the cleanup has not dropped the retained handle"
    );
    let info = retained.runtime.info().expect("the stale word stands");
    assert!(
        matches!(info.state, NotifierState::Running),
        "the last published word is stale: {info:?}"
    );
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Ended,
        "the stale Running never proves ownership after the quit"
    );
}

/// A real quit, read while it lands: a concurrent reader hammering the
/// accessor through establish, attach and the wind-down sees only honest
/// verdicts (never the second instance's word), the quit answers `Ended`
/// the moment it returns — before the thread's cleanup drops the handle —
/// and the reader joins bounded: no deadlock, no contradictory snapshot.
#[test]
fn d5_notifier_runtime_ownership_a_real_quit_refuses_at_once_and_every_reader_sees_it() {
    let pieces = pieces(&[TARGET], true);
    let runtime = start(&pieces);
    await_service("the service is open", &runtime);
    assert_eq!(runtime.establishment(), Establishment::Primary);

    let verdicts: Arc<Mutex<Vec<(bool, Establishment)>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let quit_returned = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let reader = {
            let runtime = Arc::clone(&runtime);
            let verdicts = Arc::clone(&verdicts);
            let stop = Arc::clone(&stop);
            let quit_returned = Arc::clone(&quit_returned);
            scope.spawn(move || {
                while !stop.load(SeqCst) {
                    let after = quit_returned.load(SeqCst);
                    let verdict = runtime.establishment();
                    lock(&verdicts).push((after, verdict));
                    std::thread::park_timeout(Duration::from_millis(2));
                }
            })
        };
        await_condition("the reader saw the primary", || {
            lock(&verdicts)
                .iter()
                .any(|(after, verdict)| !*after && *verdict == Establishment::Primary)
        });
        runtime.quit();
        assert_eq!(
            runtime.establishment(),
            Establishment::Ended,
            "the quit refuses at once, before the thread's cleanup"
        );
        quit_returned.store(true, SeqCst);
        await_condition("the reader saw the ended verdict", || {
            lock(&verdicts).iter().any(|(after, _)| *after)
        });
        stop.store(true, SeqCst);
        reader
            .join()
            .expect("the reader never deadlocks against the quit");
    });
    let seen = lock(&verdicts).clone();
    assert!(
        seen.iter().all(|(after, verdict)| {
            if *after {
                *verdict == Establishment::Ended
            } else {
                *verdict != Establishment::SecondInstance
            }
        }),
        "no contradictory verdict anywhere in the race: {seen:?}"
    );
    await_condition("the lock releases", || {
        WriterLock::acquire(&pieces.app_data).is_ok()
    });
    assert!(runtime.service().is_err(), "the cleanup dropped the handle");
    assert_eq!(runtime.establishment(), Establishment::Ended);
}

/// The sink re-enters the accessor on every real event, outside every
/// guard: the event-time reads answer the retained primary, the runtime
/// never deadlocks against its own emitter, and the quit still lands.
#[test]
fn d5_notifier_runtime_ownership_the_sink_reenters_the_ownership_read_without_a_deadlock() {
    let pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    let seen: Arc<Mutex<Vec<Establishment>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let runtime = Arc::downgrade(&runtime);
        let seen = Arc::clone(&seen);
        Box::new(move |_event| {
            if let Some(runtime) = runtime.upgrade() {
                lock(&seen).push(runtime.establishment());
            }
        })
    };
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    let _ = await_info("the running answer", &runtime, |info| {
        matches!(info.state, NotifierState::Running)
    });
    await_condition("the sink reentered the read", || !lock(&seen).is_empty());
    let reentered = lock(&seen).clone();
    assert!(
        reentered
            .iter()
            .all(|verdict| *verdict == Establishment::Primary),
        "every event-time read answers the retained primary: {reentered:?}"
    );
    runtime.quit();
    assert_eq!(runtime.establishment(), Establishment::Ended);
    await_condition("the lock releases", || {
        WriterLock::acquire(&pieces.app_data).is_ok()
    });
}

/// The wind-down window, pinned exactly: the failure flag is retained
/// BEFORE the handle goes (the real path's own first hold), so the verdict
/// is `Ended` across the whole slow cleanup — over a stale `Running` word
/// and a still-retained service — and stays `Ended` after the handle goes.
#[test]
fn d5_notifier_runtime_ownership_the_failed_wind_down_refuses_before_its_cleanup() {
    let pieces = pieces(&[TARGET], true);
    let retained = retained(&pieces);
    retained.publish(NotifierState::Running);
    assert_eq!(retained.runtime.establishment(), Establishment::Primary);

    // The wind-down's own first act, reproduced exactly: the failure is
    // retained while the service is still held — the state the real
    // wind-down passes through while its cleanup runs.
    retained.runtime.hold().scheduler_failed = true;
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Ended,
        "the failed worker disallows new work before its cleanup drops the service"
    );
    assert!(
        retained.runtime.service().is_ok(),
        "the handle has not gone yet"
    );
    retained.runtime.release_service_for_test();
    drop(retained.service);
    assert_eq!(
        retained.runtime.establishment(),
        Establishment::Ended,
        "ended stays ended"
    );
}

/// The real panicking scheduler, end to end: the first publication is the
/// real `Running` word, the scripted sink panics on it INSIDE the
/// scheduler's own catch, and the real wind-down retains the failure,
/// takes every handle (the lock releases), publishes the safe fixed
/// refusal — and the accessor answers `Ended` for good: no service access,
/// no re-start, no permission ever again.
#[test]
fn d5_notifier_runtime_ownership_a_panicking_scheduler_ends_ownership_for_good() {
    let pieces = pieces(&[TARGET], true);
    let runtime = Arc::new(NotifierRuntime::new());
    let fired = Arc::new(AtomicUsize::new(0));
    let sink = {
        let fired = Arc::clone(&fired);
        Box::new(move |_event| {
            if fired.fetch_add(1, SeqCst) == 0 {
                panic!("the scripted scheduler failure");
            }
        })
    };
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
            app_data_root: pieces.app_data.clone(),
            clock: pieces.clock.clone(),
            sink,
        })
        .expect("the runtime starts");
    // The first publication is the real `Running` word; the scripted sink
    // panics on it, inside the scheduler's own catch. The wind-down that
    // follows is fast, so the first observable answer may already be its
    // refusal — the awaited EVENT is a real answer, then the refusal.
    let _ = await_info("the first answer", &runtime, |_| true);
    let info = await_info("the wind-down's refusal", &runtime, |info| {
        matches!(info.state, NotifierState::StoreRefused { .. })
    });
    let NotifierState::StoreRefused { reason } = info.state else {
        panic!("{info:?}")
    };
    assert_eq!(reason.message, CYCLE_FAILED, "the safe fixed refusal");
    assert_eq!(
        runtime.establishment(),
        Establishment::Ended,
        "the failed scheduler never owns again"
    );
    let refused = runtime
        .service()
        .err()
        .expect("the handle went with the wind-down");
    assert_eq!(refused.message, CYCLE_FAILED);
    await_condition("the exclusive lock releases", || {
        WriterLock::acquire(&pieces.app_data).is_ok()
    });
    let again = runtime.start(RuntimeStart {
        context: Context::for_desktop(pieces.config_root.clone(), "http://127.0.0.1:9"),
        registry: Registry::new(Arc::clone(&pieces.dispatcher) as Arc<dyn Dispatcher>),
        app_data_root: pieces.app_data.clone(),
        clock: pieces.clock.clone(),
        sink: Box::new(|_| {}),
    });
    assert!(again.is_err(), "a failed scheduler never reopens");
    assert_eq!(runtime.establishment(), Establishment::Ended);
}
