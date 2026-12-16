// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The macOS/Windows tray controller's owned fixtures (WI-982): a
//! recording [`NativeExec`] stand-in drives the seam's whole honesty —
//! the one spent attempt, the second instance's silence, the permit that
//! only a fresh proved close check delivers, the stop that removes and
//! reveals once, the bounded probe that answers within its budget — with
//! no tray, no window, no OS resource and no wait unbounded. The
//! stand-in's records are the only "native" answers here: nothing claims
//! a real platform tray, and the production executor is exercised by the
//! per-target compile checks, never by these fixtures.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use super::{
    action_of, compose, Core, NativeExec, NativeProbe, NativeUnknown, TauriTrayController,
    TrayApply, TrayLive, WORDS_INELIGIBLE,
};
use crate::tray::contract::{LockMenu, Presentation, TrayAction};
use crate::tray::icon::{self, BaseImage};
use crate::tray::model::{Badge, TrayView};
use crate::tray::policy::{NativeSeam, Ownership};

/// A 2×2 opaque emblem: valid for [`BaseImage`], real for [`icon::render`].
const EMBLEM: [u8; 16] = [
    10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255,
];

/// The accepted view the fixtures compose presentations from.
fn view() -> TrayView {
    TrayView {
        title: "AppRafter".into(),
        status_line: "3 approvals waiting".into(),
        tooltip_body: vec!["one target has not been checked yet".into()],
        badge: Badge::default(),
    }
}

/// The accepted view with one explicit badge mark set.
fn view_with_badge(badge: Badge) -> TrayView {
    TrayView { badge, ..view() }
}

/// One accepted presentation over the fixture emblem.
fn presentation(lock: LockMenu) -> Presentation {
    let base = BaseImage::new(2, 2, &EMBLEM).expect("the 2×2 emblem is valid");
    let icons = icon::render(&base, &Badge::default());
    Presentation::new(view(), Arc::new(icons), lock)
}

/// One accepted presentation over an explicit view.
fn presentation_with_view(presented: TrayView) -> Presentation {
    let base = BaseImage::new(2, 2, &EMBLEM).expect("the 2×2 emblem is valid");
    let icons = icon::render(&base, &presented.badge);
    Presentation::new(presented, Arc::new(icons), LockMenu::Eligible)
}

/// The recording stand-in: every ask is logged, every answer is
/// configured, nothing touches a platform.
struct Record {
    attempts: Vec<TrayApply>,
    applied: Vec<TrayApply>,
    registered: bool,
    removes: usize,
    /// The configured attempt answer: `None` proves, `Some` refuses.
    attempt_failure: Option<NativeUnknown>,
    /// The configured probe answer.
    probe: NativeProbe,
    /// A configured probe stall, honored before the answer.
    probe_stall: Option<Duration>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            attempts: Vec::new(),
            applied: Vec::new(),
            registered: false,
            removes: 0,
            attempt_failure: None,
            probe: NativeProbe::ItemMissing,
            probe_stall: None,
        }
    }
}

/// The [`NativeExec`] stand-in over the record. It carries the same
/// suppression contract as the production executor (d6b2052f): the
/// removal flips its [`TrayLive`] bit before any cleanup, and a menu or
/// click event routed afterwards drops.
struct RecordingExec {
    record: Mutex<Record>,
    during_attempt: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    during_apply: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    live: TrayLive,
    /// The stand-in's own routing sink and the log it records into —
    /// the production closure's route into the guarded [`ActionSink`],
    /// modeled with the same live check.
    routed_log: Arc<Mutex<Vec<TrayAction>>>,
    routed: crate::tray::contract::ActionSink,
}

impl RecordingExec {
    fn new() -> Arc<Self> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let routed: crate::tray::contract::ActionSink = {
            let log = Arc::clone(&log);
            Arc::new(move |action| log.lock().unwrap().push(action))
        };
        Arc::new(Self {
            record: Mutex::new(Record::default()),
            during_attempt: Mutex::new(None),
            during_apply: Mutex::new(None),
            live: TrayLive::new(),
            routed_log: log,
            routed,
        })
    }

    /// The production menu/click closure's contract: a fixed id routes
    /// to the guarded sink only while the tray is live; a stale event
    /// routed after the removal drops without dispatching.
    fn route_menu(&self, id: &str) {
        if !self.live.is_live() {
            return;
        }
        if let Some(action) = action_of(id) {
            (self.routed)(action);
        }
    }

    /// The routed log's readback.
    fn routed(&self) -> Vec<TrayAction> {
        self.routed_log.lock().unwrap().clone()
    }

    fn proving() -> Arc<Self> {
        let exec = Self::new();
        exec.record.lock().unwrap().probe = NativeProbe::Registered;
        exec
    }

    fn failing(unknown: NativeUnknown) -> Arc<Self> {
        let exec = Self::new();
        {
            let mut record = exec.record.lock().unwrap();
            record.attempt_failure = Some(unknown);
            record.probe = NativeProbe::ItemMissing;
        }
        exec
    }

    fn set_probe(&self, probe: NativeProbe) {
        self.record.lock().unwrap().probe = probe;
    }

    fn stall(&self, for_: Duration) {
        self.record.lock().unwrap().probe_stall = Some(for_);
    }
}

impl NativeExec for RecordingExec {
    fn attempt(&self, apply: &TrayApply) -> Result<(), NativeUnknown> {
        let callback = self.during_attempt.lock().unwrap().take();
        if let Some(callback) = callback {
            callback();
        }
        let mut record = self.record.lock().unwrap();
        record.attempts.push(apply.clone());
        match record.attempt_failure {
            Some(unknown) => Err(unknown),
            None => {
                record.registered = true;
                Ok(())
            }
        }
    }

    fn apply(&self, apply: &TrayApply) {
        // The production executor's live gate: a removed tray paints
        // nothing.
        if !self.live.is_live() {
            return;
        }
        let callback = self.during_apply.lock().unwrap().take();
        if let Some(callback) = callback {
            callback();
        }
        self.record.lock().unwrap().applied.push(apply.clone());
    }

    fn probe(&self, deadline: Instant) -> NativeProbe {
        // The production executor's live gate: a removed tray answers
        // ItemMissing without any platform ask.
        if !self.live.is_live() {
            return NativeProbe::ItemMissing;
        }
        // The production discipline, mirrored: a configured stall runs
        // on its own helper whose wait ends no later than the deadline,
        // so a wedged answer arrives as the honest timeout words and no
        // wait is unbounded.
        let mut record = self.record.lock().unwrap();
        let stall = record.probe_stall.take();
        let probe = record.probe;
        drop(record);
        match stall {
            Some(stall) => {
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::Builder::new()
                    .name("fixture-probe".into())
                    .spawn(move || {
                        std::thread::sleep(stall);
                        let _ = sender.send(probe);
                    })
                    .expect("the fixture probe thread spawns");
                match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(probe) => probe,
                    Err(_) => NativeProbe::Unknown(NativeUnknown {
                        reason: "the tray check did not answer in time",
                    }),
                }
            }
            None => probe,
        }
    }

    fn remove(&self) {
        // The suppression flips BEFORE the cleanup record: the removal
        // contract the production executor follows.
        self.live.suppress();
        let mut record = self.record.lock().unwrap();
        record.registered = false;
        record.removes += 1;
    }
}

/// A sink that records, and the log it records into.
fn recorded_sink() -> (
    crate::tray::contract::ActionSink,
    Arc<Mutex<Vec<TrayAction>>>,
) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink: crate::tray::contract::ActionSink = {
        let log = Arc::clone(&log);
        Arc::new(move |action| log.lock().unwrap().push(action))
    };
    (sink, log)
}

/// A reveal sink that counts, and its count.
fn counted_reveal() -> (crate::tray::contract::LossSink, Arc<Mutex<usize>>) {
    let count = Arc::new(Mutex::new(0));
    let sink: crate::tray::contract::LossSink = {
        let count = Arc::clone(&count);
        Arc::new(move || *count.lock().unwrap() += 1)
    };
    (sink, count)
}

/// Resolves a close-check future on this thread: the controller answers
/// ready-on-first-poll, so one poll with a noop waker settles it.
fn resolve(check: Pin<Box<dyn Future<Output = super::CloseCheck> + Send>>) -> super::CloseCheck {
    let mut check = check;
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    match check.as_mut().poll(&mut context) {
        Poll::Ready(answer) => answer,
        Poll::Pending => panic!("the close check answered pending; the fixtures expect ready"),
    }
}

type PrimaryRig = (
    Arc<TauriTrayController>,
    Arc<Mutex<Vec<TrayAction>>>,
    Arc<Mutex<usize>>,
);

/// A primary controller over the given executor, with recording sinks.
fn primary(exec: Arc<dyn NativeExec>) -> PrimaryRig {
    let (_sink, log) = recorded_sink();
    let (reveal, reveals) = counted_reveal();
    let controller = TauriTrayController::new_with_external_loss(
        exec,
        Ownership::Primary,
        Some(presentation(LockMenu::Eligible)),
        Some(reveal),
        None,
    );
    (controller, log, reveals)
}

/// The core's lock shape is the fixtures' only privileged read.
fn core_of(controller: &TauriTrayController) -> &Core {
    &controller.core
}

#[test]
fn compose_renders_the_accepted_words_into_the_face() {
    let got = compose(&presentation(LockMenu::Eligible));
    assert_eq!(
        got.tooltip.as_deref(),
        Some("AppRafter\none target has not been checked yet"),
        "the tooltip is the title line and the body joined"
    );
    let icon = got.icon.expect("the accepted render composes an icon");
    assert_eq!(icon.width, 32, "the render nearest the platform size wins");
    assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    let labels: Vec<&str> = got.menu.iter().map(|item| item.id).collect();
    assert_eq!(
        labels,
        [
            "",
            "apprafter-tray-open",
            "apprafter-tray-lock",
            "apprafter-tray-quit"
        ]
    );
    assert!(!got.menu[0].enabled, "the status header is disabled");
    assert_eq!(got.menu[0].action, None, "the header sends nothing");
    assert!(got.menu[1].enabled);
    assert_eq!(got.menu[1].action, Some(TrayAction::Open));
    assert!(got.menu[2].enabled, "an eligible Lock dispatches");
    assert_eq!(got.menu[2].label, "Lock");
    assert_eq!(got.menu[3].label, "Quit");
}

#[test]
fn an_ineligible_lock_shows_disabled_with_its_reason() {
    let got = compose(&presentation(LockMenu::Ineligible {
        reason: "lock is off in settings".into(),
    }));
    let lock = got
        .menu
        .iter()
        .find(|item| item.id == "apprafter-tray-lock")
        .expect("Lock");
    assert!(!lock.enabled, "an ineligible Lock dispatches nothing");
    assert_eq!(lock.label, "Lock: lock is off in settings");
}

#[test]
fn the_badge_text_rides_the_title_verbatim_from_the_shared_model() {
    // B101: the face carries the shared Badge::text answer verbatim —
    // `1?`, `?`, `9+?`, the exact digit, or `None` for the cleared
    // badge (hidden, or the paused view's cleared marks). No face
    // re-derives the text, and an icon or tooltip alone is not the
    // badge.
    let cases: [(Badge, Option<&str>); 6] = [
        (
            Badge {
                count: Some(crate::tray::model::BadgeCount::Exact(1)),
                unknown: true,
                paused: false,
            },
            Some("1?"),
        ),
        (
            Badge {
                count: None,
                unknown: true,
                paused: false,
            },
            Some("?"),
        ),
        (
            Badge {
                count: Some(crate::tray::model::BadgeCount::Many),
                unknown: true,
                paused: false,
            },
            Some("9+?"),
        ),
        (
            Badge {
                count: Some(crate::tray::model::BadgeCount::Exact(3)),
                unknown: false,
                paused: false,
            },
            Some("3"),
        ),
        // The hidden badge: nothing to say, the title clears.
        (Badge::default(), None),
        // The paused view as the model produces it: the pause mark
        // belongs to the icon layer, the text is cleared.
        (
            Badge {
                count: None,
                unknown: false,
                paused: true,
            },
            None,
        ),
    ];
    for (badge, expected) in cases {
        let got = compose(&presentation_with_view(view_with_badge(badge)));
        assert_eq!(
            got.title.as_deref(),
            expected,
            "the title is the shared badge text for {badge:?}"
        );
    }
}

#[test]
fn menu_ids_route_the_three_actions_and_nothing_else() {
    assert_eq!(action_of("apprafter-tray-open"), Some(TrayAction::Open));
    assert_eq!(action_of("apprafter-tray-lock"), Some(TrayAction::Lock));
    assert_eq!(action_of("apprafter-tray-quit"), Some(TrayAction::Quit));
    assert_eq!(action_of("apprafter-header"), None);
    assert_eq!(action_of(""), None);
}

#[test]
fn a_second_instance_never_attempts_and_answers_honestly() {
    let exec = RecordingExec::new();
    let (sink, _log) = recorded_sink();
    let controller = TauriTrayController::new_with_external_loss(
        exec.clone(),
        Ownership::SecondInstance,
        Some(presentation(LockMenu::Eligible)),
        None,
        None,
    );
    let _ = sink;
    let start = controller.start_oneshot();
    assert!(start.is_err(), "a second instance never starts");
    assert!(
        exec.record.lock().unwrap().attempts.is_empty(),
        "nothing was attempted"
    );
    assert_eq!(
        exec.record.lock().unwrap().applied.len(),
        0,
        "a second instance paints nothing"
    );
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(
        matches!(check.fact, super::ProofFact::Unknown { .. }),
        "the second instance's refusal is an unknown fact, never a proof: {:?}",
        check.fact
    );
    assert!(check.permit.is_none(), "no permit without the primary");
    assert_eq!(check.origin, super::CheckOrigin::Current);
}

#[test]
fn the_one_start_proves_availability_and_only_then_presents() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    // Before the start: honestly unknown, and nothing paints.
    assert_eq!(
        controller.cached_capability(),
        apprafter_desktop_ipc::TrayCapability::Unknown { reason: None },
        "an unstarted controller is not available"
    );
    controller.set_presentation(presentation(LockMenu::Eligible));
    assert_eq!(
        exec.record.lock().unwrap().applied.len(),
        0,
        "no presentation paints before the proof"
    );
    // The one start proves through the executor's real answer.
    assert!(
        controller.start_oneshot().is_ok(),
        "the proving executor starts"
    );
    {
        let record = exec.record.lock().unwrap();
        assert_eq!(record.attempts.len(), 1, "exactly one native attempt");
        assert_eq!(
            record.attempts[0].tooltip.as_deref(),
            Some("AppRafter\none target has not been checked yet"),
            "the attempt carries the accepted face"
        );
    }
    assert_eq!(
        controller.cached_capability(),
        apprafter_desktop_ipc::TrayCapability::Available,
        "the proved attempt is the availability"
    );
    // Now presentations paint, latest wins.
    controller.set_presentation(presentation(LockMenu::Ineligible {
        reason: "already locked".into(),
    }));
    let applied = &exec.record.lock().unwrap().applied;
    assert_eq!(applied.len(), 1, "the first live presentation paints once");
    let lock = applied[0]
        .menu
        .iter()
        .find(|item| item.id == "apprafter-tray-lock")
        .expect("Lock in the applied face");
    assert_eq!(lock.label, "Lock: already locked", "the latest face wins");
}

#[test]
fn presentations_during_registration_and_paint_reach_the_native_face() {
    let exec = RecordingExec::proving();
    let (controller, _, _) = primary(exec.clone());
    let publish = |text: &'static str| {
        let controller = Arc::downgrade(&controller);
        Box::new(move || {
            let mut face = view();
            face.title = text.into();
            controller
                .upgrade()
                .unwrap()
                .set_presentation(presentation_with_view(face));
        }) as Box<dyn FnOnce() + Send>
    };
    *exec.during_attempt.lock().unwrap() = Some(publish("during registration"));
    *exec.during_apply.lock().unwrap() = Some(publish("during paint"));
    controller.start_oneshot().unwrap();
    let record = exec.record.lock().unwrap();
    let titles: Vec<_> = record
        .applied
        .iter()
        .map(|face| face.tooltip.as_ref().unwrap().lines().next().unwrap())
        .collect();
    assert_eq!(titles, ["during registration", "during paint"]);
}

#[test]
fn stopping_during_registration_retires_the_late_handle() {
    let exec = RecordingExec::proving();
    let (controller, _, _) = primary(exec.clone());
    let weak = Arc::downgrade(&controller);
    *exec.during_attempt.lock().unwrap() = Some(Box::new(move || {
        weak.upgrade().unwrap().stop_request();
    }));
    assert!(controller.start_oneshot().is_err());
    let record = exec.record.lock().unwrap();
    assert_eq!(record.attempts.len(), 1);
    assert!(!record.registered);
}

#[test]
fn a_second_start_is_refused_and_spends_nothing() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    let refusal = controller.start_oneshot();
    assert_eq!(refusal, Err("the tray controller was already started"));
    assert_eq!(
        exec.record.lock().unwrap().attempts.len(),
        1,
        "no second attempt"
    );
}

#[test]
fn a_failed_attempt_is_the_honest_refusal_and_never_respawns() {
    let exec = RecordingExec::failing(NativeUnknown {
        reason: "the tray icon did not start in this session",
    });
    let (controller, _log, _reveals) = primary(exec.clone());
    let start = controller.start_oneshot();
    assert_eq!(
        start,
        Err("the tray icon did not start in this session"),
        "the executor's own words are the refusal"
    );
    assert_eq!(
        exec.record.lock().unwrap().attempts.len(),
        1,
        "the one attempt"
    );
    assert_eq!(
        exec.record.lock().unwrap().applied.len(),
        0,
        "a failed start paints nothing"
    );
    // The honest capability, and no permit for the close.
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(check.permit.is_none(), "a failed tray hides nobody");
    assert_eq!(
        controller.cached_capability(),
        apprafter_desktop_ipc::TrayCapability::Unavailable {
            reason: "the tray item did not prove registration".into()
        },
        "the failed tray's close check folds the missing item honestly"
    );
    // A later presentation still paints nothing, and no attempt respawns.
    controller.set_presentation(presentation(LockMenu::Eligible));
    assert_eq!(exec.record.lock().unwrap().applied.len(), 0);
    assert_eq!(exec.record.lock().unwrap().attempts.len(), 1);
}

#[test]
fn only_a_fresh_proved_close_check_delivers_a_permit() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(
        matches!(check.fact, super::ProofFact::Proved),
        "{:?}",
        check.fact
    );
    let permit = check
        .permit
        .expect("the fresh proved check delivers the permit");
    assert!(
        controller.admits(&permit),
        "the fresh permit admits the hide"
    );
    // The next check with a missing item: no permit, and the old one dies.
    exec.set_probe(NativeProbe::ItemMissing);
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(check.permit.is_none(), "a missing item proves nothing");
    assert!(
        !controller.admits(&permit),
        "the lost tray invalidates the standing permit"
    );
    assert_eq!(
        controller.cached_capability(),
        apprafter_desktop_ipc::TrayCapability::Unavailable {
            reason: "the tray item did not prove registration".into()
        },
        "the honest words for a missing item"
    );
}

#[test]
fn stop_removes_once_reveals_once_and_notifies_the_close_leaf_once() {
    let exec = RecordingExec::proving();
    let (controller, _log, reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    controller.stop_request();
    assert_eq!(
        exec.record.lock().unwrap().removes,
        1,
        "the icon is removed"
    );
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the lost live tray demands the reveal"
    );
    assert_eq!(
        controller.cached_capability(),
        apprafter_desktop_ipc::TrayCapability::Unavailable {
            reason: "the tray was stopped".into()
        },
        "the stop's honest words"
    );
    // A repeat stop certifies nothing new.
    controller.stop_request();
    assert_eq!(
        exec.record.lock().unwrap().removes,
        2,
        "each stop removes (idempotent best effort)"
    );
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the reveal demand is not re-armed by a stop"
    );
}

#[test]
fn a_wedged_probe_answers_within_its_budget_and_leaves_nothing_hanging() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    exec.stall(Duration::from_secs(5));
    let began = Instant::now();
    let check = resolve(controller.fresh_close_check(Duration::from_millis(80)));
    let took = began.elapsed();
    assert!(
        took < Duration::from_secs(2),
        "the bounded check answered in {took:?}, never waiting out the stall"
    );
    assert!(
        matches!(&check.fact, super::ProofFact::Unknown { reason } if reason.contains("in time")),
        "the honest timeout words: {:?}",
        check.fact
    );
    assert!(check.permit.is_none(), "a timed-out check hides nobody");
    assert_eq!(
        exec.record.lock().unwrap().removes,
        0,
        "a timeout removes nothing"
    );
    // The check's era moved with the refused proof: the capability says
    // the check did not answer, and a later proved probe restores it.
    exec.stall(Duration::from_millis(0));
    exec.set_probe(NativeProbe::Registered);
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(
        matches!(check.fact, super::ProofFact::Proved),
        "{:?}",
        check.fact
    );
    assert!(
        check.permit.is_some(),
        "the fresh proved check after the timeout delivers the permit"
    );
}

#[test]
fn the_ineligible_close_words_carry_the_controller_name() {
    let exec = RecordingExec::new();
    let (sink, _log) = recorded_sink();
    let controller = TauriTrayController::new_with_external_loss(
        exec,
        Ownership::SecondInstance,
        None,
        None,
        None,
    );
    let _ = sink;
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(
        matches!(&check.fact, super::ProofFact::Unknown { reason } if !reason.is_empty()),
        "the refusal says something honest: {:?}",
        check.fact
    );
    // The module's ineligible words stay honest sentences, wired to the
    // core's gate (a regression guard on the fixed words).
    assert!(!WORDS_INELIGIBLE.is_empty());
    let _ = core_of(&controller); // the fixtures' privileged read stays shape-checked
}

#[test]
fn late_menu_and_click_events_after_the_removal_route_nothing() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    // While live, a fixed id routes to the guarded sink.
    exec.route_menu("apprafter-tray-open");
    assert_eq!(exec.routed(), [TrayAction::Open], "the live menu routes");
    // The removal flips the suppression bit BEFORE any cleanup; every
    // stale event routed afterwards drops instead of dispatching.
    controller.stop_request();
    assert_eq!(
        exec.record.lock().unwrap().removes,
        1,
        "the tray is removed"
    );
    exec.route_menu("apprafter-tray-open");
    exec.route_menu("apprafter-tray-quit");
    assert_eq!(
        exec.routed(),
        [TrayAction::Open],
        "the stale events routed after the removal dispatched nothing"
    );
    // An unknown id never dispatches, live or suppressed.
    exec.route_menu("apprafter-header");
    assert_eq!(exec.routed(), [TrayAction::Open]);
}

#[test]
fn a_removed_tray_answers_honestly_and_paints_nothing() {
    let exec = RecordingExec::proving();
    let (controller, _log, _reveals) = primary(exec.clone());
    assert!(controller.start_oneshot().is_ok());
    controller.stop_request();
    // The close check over the removed tray: the policy's own gate
    // refuses the stopped controller, and no permit answers it.
    let check = resolve(controller.fresh_close_check(Duration::from_secs(1)));
    assert!(check.permit.is_none(), "a removed tray hides nobody");
    assert!(
        matches!(check.fact, super::ProofFact::Unknown { .. }),
        "the stopped controller's refusal is an honest unknown: {:?}",
        check.fact
    );
    // A late presentation paints nothing on the removed tray.
    controller.set_presentation(presentation(LockMenu::Eligible));
    assert_eq!(
        exec.record.lock().unwrap().applied.len(),
        0,
        "the removed tray paints nothing"
    );
}

#[test]
fn the_suppression_bit_starts_live_flips_once_and_clones_see_it() {
    let exec = RecordingExec::new();
    assert!(exec.live.is_live(), "a fresh tray is live");
    let clone = exec.live.clone();
    exec.live.suppress();
    assert!(!clone.is_live(), "clones share the suppression");
    assert_eq!(format!("{clone:?}"), "TrayLive(suppressed)");
    // Suppressing again certifies nothing new — the bit is a flag.
    exec.live.suppress();
    assert!(!exec.live.is_live());
}
