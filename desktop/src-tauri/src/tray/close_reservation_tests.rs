// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Physical reservation fixtures for the close core (WI-939, S1a2):
//! every fixture drives the actual [`CloseCore`] leaf through the
//! reserve/admit/release boundaries with owned in-memory jobs — no
//! shadow model, no threads, no fabricated leaf state. The test-only
//! stamp release/readback hooks act on the real leaf for stale-release
//! and occupancy assertions; malformed handles and counter seeding are
//! used only for negative validation and checked exhaustion, exactly as
//! in the S1a1 fixtures.

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    CloseCore, ClosePhase, CloseRefusal, MainReservation, OpHandle, Pipeline, SettleOutcome,
    SlotKind,
};

/// A budget safely beyond every fixture's real waiting time, so an
/// unexpired deadline stays unexpired for the whole fixture.
const FUTURE_BUDGET: Duration = Duration::from_secs(60);

/// What the destructor recorded before its re-entry resolved.
const REENTRY_STARTED: Reentry = Reentry {
    entered: true,
    opened: false,
    invalidated: false,
};
const REENTRY_DONE: Reentry = Reentry {
    entered: true,
    opened: true,
    invalidated: true,
};

/// The destructor re-entry's actual observed outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reentry {
    entered: bool,
    opened: bool,
    invalidated: bool,
}

/// A real object whose destructor re-enters the core: it records what
/// the re-entry actually did and never panics inside `drop`, so it is
/// safe to run during an unwind too.
struct Reentrant {
    core: Arc<CloseCore>,
    record: Rc<Cell<Reentry>>,
}

impl Drop for Reentrant {
    fn drop(&mut self) {
        self.record.set(REENTRY_STARTED);
        if let Ok(pipeline) = self.core.begin_pipeline() {
            let invalidated = self.core.invalidate(&pipeline);
            self.record.set(Reentry {
                entered: true,
                opened: true,
                invalidated,
            });
        }
    }
}

/// Moves a main reservation into an owned queued job closure — the
/// actual dispatch-shaped transfer: the job owns the guard, the caller
/// retains no owning copy, and a normally completing job releases the
/// slot when the closure body ends.
fn queue_main_job(reservation: MainReservation) -> Box<dyn FnOnce()> {
    Box::new(move || {
        let _owned = reservation;
    })
}

/// The same transfer for a job whose body unwinds while it owns the
/// guard, so the panic's unwind itself must release the slot.
fn queue_unwinding_job(reservation: MainReservation) -> Box<dyn FnOnce()> {
    Box::new(move || {
        let _owned = reservation;
        panic!("the job unwinds while owning its reservation");
    })
}

/// Reserves a main job with a future budget on the current pipeline —
/// the standard still-current fixture reservation.
fn reserve_held_main(
    core: &Arc<CloseCore>,
    pipeline: &Pipeline,
) -> (MainReservation, OpHandle, Instant) {
    CloseCore::reserve_main(core, pipeline, FUTURE_BUDGET, Instant::now())
        .expect("the main slot is free")
}

/// Reserves a main job with an already-expired zero budget.
fn reserve_expired_main(
    core: &Arc<CloseCore>,
    pipeline: &Pipeline,
) -> (MainReservation, OpHandle, Instant) {
    CloseCore::reserve_main(core, pipeline, Duration::ZERO, Instant::now())
        .expect("the main slot is free")
}

#[test]
fn both_slot_kinds_refuse_a_second_job_across_cancel_invalidation_and_new_pipeline() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");

    let (persist_job, persist_handle) =
        CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");
    assert_eq!(
        CloseCore::reserve_persist(&core, &pipeline).err(),
        Some(CloseRefusal::Busy),
        "a second persistence job is refused while the first is held"
    );
    assert_eq!(
        core.admit_reserved(&persist_handle, SlotKind::Persist, Instant::now()),
        SettleOutcome::Current,
        "the busy refusal left the legitimate expectation untouched"
    );

    let (main_job, main_handle, _main_deadline) = reserve_held_main(&core, &pipeline);
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Busy),
        "a second main job is refused while the first is held"
    );
    assert_eq!(
        core.admit_reserved(&main_handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Current,
        "the second busy refusal also left the legitimate expectation untouched"
    );

    assert!(core.cancel_notice(token), "the matching token cancels");
    let persist_stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("cancellation retains the held persist slot");
    let main_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("cancellation retains the held main slot");

    let next = core.begin_pipeline().expect("the core stays open");
    assert_eq!(
        CloseCore::reserve_persist(&core, &next).err(),
        Some(CloseRefusal::Busy),
        "capacity is physical and core-wide, not per pipeline"
    );
    assert_eq!(
        CloseCore::reserve_main(&core, &next, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Busy)
    );
    assert!(
        core.invalidate(&next),
        "ordinary invalidation answers for the current pipeline"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(persist_stamp),
        "invalidation retains the held persist slot"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(main_stamp),
        "invalidation retains the held main slot"
    );

    drop(persist_job);
    drop(main_job);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        None,
        "only the actual persist job drop frees the persist slot"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "only the actual main job drop frees the main slot"
    );

    let fresh = core.begin_pipeline().expect("a valid new pipeline begins");
    let _reused_persist =
        CloseCore::reserve_persist(&core, &fresh).expect("the dropped job freed the persist slot");
    let _reused_main = CloseCore::reserve_main(&core, &fresh, FUTURE_BUDGET, Instant::now())
        .expect("the dropped job freed the main slot");
}

#[test]
fn a_queued_closure_owns_the_guard_and_observer_drop_or_unwind_releases_nothing() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let (reservation, handle, deadline) = reserve_held_main(&core, &pipeline);
    let job = queue_main_job(reservation);
    let held_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the queued job owns the slot");

    // The observation receiver is a separate owned object: it never
    // holds an owning copy (the guard type is move-only), so neither
    // its normal drop nor an unwind carrying it may free the slot.
    let observer_drops = Rc::new(Cell::new(0u32));
    struct Observer(Rc<Cell<u32>>);
    impl Drop for Observer {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    drop(Observer(Rc::clone(&observer_drops)));
    assert_eq!(observer_drops.get(), 1, "the receiver itself was dropped");
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(held_stamp),
        "dropping the observation receiver freed nothing"
    );

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _observer = Observer(Rc::clone(&observer_drops));
        panic!("the observation side unwinds while the job stays queued");
    }));
    assert!(unwound.is_err(), "the observation panic really happened");
    assert_eq!(
        observer_drops.get(),
        2,
        "the unwind itself dropped the carried receiver"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(held_stamp),
        "the unwind of the observer freed nothing"
    );
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Busy),
        "the queued closure still owns the main slot"
    );

    drop(job);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "only the actual queued job's drop released the slot"
    );
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Dead,
        "with the owner stamp gone the expectation admits nothing, though it survives"
    );
    assert_eq!(
        core.observe_deadline(&handle),
        Some(Some(deadline)),
        "the unadmitted expectation is still observable with its stored deadline"
    );
}

#[test]
fn normal_completion_refusals_and_unwind_release_exactly_once() {
    // Normal completion: the invoked job's guard drops with the closure.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        let job = queue_main_job(reservation);
        job();
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            None,
            "completion released"
        );
        assert!(
            !core.test_release_stamp(SlotKind::Main, stamp),
            "the released stamp is a no-op on release"
        );
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        drop(reservation);
    }

    // Synchronous dispatch refusal: the dispatcher drops the closure
    // without ever invoking it.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        let job = queue_main_job(reservation);
        drop(job);
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            None,
            "the refused closure's drop released the slot"
        );
        assert!(!core.test_release_stamp(SlotKind::Main, stamp));
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        drop(reservation);
    }

    // Returned-closure refusal: the dispatcher hands the unaccepted
    // closure back and the caller drops it outside every guard.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        fn refusing_dispatch(job: Box<dyn FnOnce()>) -> Box<dyn FnOnce()> {
            job
        }
        let returned = refusing_dispatch(queue_main_job(reservation));
        drop(returned);
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            None,
            "the caller's out-of-guard drop released the slot"
        );
        assert!(!core.test_release_stamp(SlotKind::Main, stamp));
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        drop(reservation);
    }

    // Unwind: the invoked job panics while owning its reservation.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        let job = queue_unwinding_job(reservation);
        let outcome = catch_unwind(AssertUnwindSafe(|| job()));
        assert!(outcome.is_err(), "the job's panic really happened");
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            None,
            "the unwind released the owned slot exactly once"
        );
        assert!(!core.test_release_stamp(SlotKind::Main, stamp));
        let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
        drop(reservation);
    }
}

#[test]
fn old_and_duplicate_stamp_releases_cannot_erase_a_newer_reservation() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");

    let (job, _handle, _deadline) = reserve_held_main(&core, &pipeline);
    let old_stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
    drop(job);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "the real drop released"
    );
    assert!(
        !core.test_release_stamp(SlotKind::Main, old_stamp),
        "a duplicate release of the freed stamp is a no-op"
    );

    let (new_job, new_handle, _deadline) = reserve_held_main(&core, &pipeline);
    let new_stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
    assert_ne!(
        old_stamp, new_stamp,
        "the checked op counter never reuses an owner stamp"
    );
    assert!(
        !core.test_release_stamp(SlotKind::Main, old_stamp),
        "the old stamp cannot erase the newer real reservation"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(new_stamp),
        "the newer reservation survived the stale release attempt"
    );
    assert_eq!(
        core.admit_reserved(&new_handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Current,
        "the newer reservation stays admissible"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(new_stamp),
        "admission freed no slot"
    );
    drop(new_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert!(
        !core.test_release_stamp(SlotKind::Main, new_stamp),
        "the second release of the same stamp cannot erase anything"
    );
}

#[test]
fn identity_and_occupancy_are_checked_before_expiry_and_rejections_preserve_the_real_operation() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let (job, handle, _deadline) = reserve_expired_main(&core, &pipeline);
    let deadline = core
        .observe_deadline(&handle)
        .expect("the current reservation is observable")
        .expect("a zero budget stamped a deadline");
    let (epoch, op, phase, token) = handle.parts();

    let wrong_epoch = OpHandle::malformed(epoch.wrapping_add(1), op, phase, token);
    let wrong_op = OpHandle::malformed(epoch, op.wrapping_add(1), phase, token);
    let wrong_phase = OpHandle::malformed(epoch, op, ClosePhase::Proof2, token);
    let wrong_token = OpHandle::malformed(epoch, op, phase, token.map(|raw| raw + 1));
    for (field, wrong) in [
        ("epoch", &wrong_epoch),
        ("op", &wrong_op),
        ("phase", &wrong_phase),
        ("token", &wrong_token),
    ] {
        assert_eq!(
            core.admit_reserved(wrong, SlotKind::Main, deadline),
            SettleOutcome::Dead,
            "a wrong {field} is Dead even though the deadline already passed"
        );
        assert_eq!(
            core.observe_deadline(&handle),
            Some(Some(deadline)),
            "the wrong {field} rejection left the real operation untouched"
        );
    }
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Persist, deadline),
        SettleOutcome::Dead,
        "the wrong physical kind is Dead even expired"
    );
    assert_eq!(
        core.settle(&handle, deadline),
        SettleOutcome::Dead,
        "the identity-only route cannot bypass the required physical check"
    );
    assert_eq!(
        core.observe_deadline(&handle),
        Some(Some(deadline)),
        "every pre-expiry rejection preserved the real operation"
    );

    // Missing occupancy: dropping the actual job frees the stamp while
    // the expectation remains — admission must stay Dead.
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, deadline),
        SettleOutcome::Dead,
        "a missing owner stamp is Dead even expired"
    );
    assert_eq!(
        core.observe_deadline(&handle),
        Some(Some(deadline)),
        "the missing-slot rejection preserved the expectation"
    );

    // A newer real reservation survives every rejected admission.
    let (job2, handle2, _deadline2) = reserve_held_main(&core, &pipeline);
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Dead,
        "the superseded reservation is Dead against the newer operation too"
    );
    assert_eq!(
        core.admit_reserved(&handle2, SlotKind::Main, Instant::now()),
        SettleOutcome::Current,
        "the real newer operation survived every rejection"
    );
    assert!(
        core.test_slot_stamp(SlotKind::Main).is_some(),
        "the admitted operation still owns its slot"
    );
    drop(job2);
}

#[test]
fn reserved_current_expired_settles_expired_once_while_stale_expired_is_dead() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let (stale_job, stale, _stale_deadline) = reserve_expired_main(&core, &pipeline);
    drop(stale_job);
    let (current_job, current, _current_deadline) = reserve_expired_main(&core, &pipeline);
    let deadline = core
        .observe_deadline(&current)
        .expect("the current reservation is observable")
        .expect("a zero budget stamped a deadline");
    assert_eq!(
        core.observe_deadline(&stale),
        None,
        "the superseded reservation observes nothing"
    );

    assert_eq!(
        core.admit_reserved(&stale, SlotKind::Main, Instant::now()),
        SettleOutcome::Dead,
        "stale identity wins over its own expiry at the physical boundary"
    );
    assert_eq!(
        core.admit_reserved(&current, SlotKind::Main, deadline),
        SettleOutcome::Expired { deadline },
        "the current expired reservation settles Expired exactly once"
    );
    assert_eq!(
        core.admit_reserved(&current, SlotKind::Main, deadline),
        SettleOutcome::Dead,
        "the second settlement is Dead"
    );
    assert!(
        core.test_slot_stamp(SlotKind::Main).is_some(),
        "neither settlement freed the physical slot"
    );
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Busy),
        "the expired admission left the job occupying the slot"
    );
    drop(current_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn callback_and_timer_settle_a_held_job_once_and_cancel_between_wins() {
    // Timer observes first: the timer's settlement wins, the callback
    // arriving later is stale, and the job keeps its slot throughout.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle, _deadline) = reserve_expired_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        let deadline = core
            .observe_deadline(&handle)
            .expect("the timer observes the admissible reservation")
            .expect("a zero budget stamped a deadline");
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, deadline),
            SettleOutcome::Expired { deadline },
            "the timer's settlement wins while the job is held"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, deadline),
            SettleOutcome::Dead,
            "the later callback is stale — one settlement total"
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            Some(stamp),
            "both settlements freed nothing"
        );
        drop(job);
    }

    // Callback settles first: it settles once even when the timer
    // observer never runs; the later timer observes nothing.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle, _deadline) = reserve_expired_main(&core, &pipeline);
        let deadline = core
            .observe_deadline(&handle)
            .expect("the admissible reservation is observable")
            .expect("a zero budget stamped a deadline");
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, deadline),
            SettleOutcome::Expired { deadline },
            "the callback settled once without any timer observation"
        );
        assert_eq!(
            core.observe_deadline(&handle),
            None,
            "the later timer observes nothing admissible"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, deadline),
            SettleOutcome::Dead
        );
        drop(job);
    }

    // Cancellation committed after deadline observation but before the
    // final admission wins — no fabricated timeout, slot still held.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let token = core.mint_notice(&pipeline).expect("token mints");
        let (job, handle, _deadline) = reserve_expired_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        let deadline = core
            .observe_deadline(&handle)
            .expect("the timer detects the passed deadline first")
            .expect("a zero budget stamped a deadline");
        assert!(
            core.cancel_notice(token),
            "the cancellation commits between detection and final admission"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, deadline),
            SettleOutcome::Dead,
            "the committed cancellation wins the final admission"
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            Some(stamp),
            "the winning cancellation freed no physical slot"
        );
        drop(job);
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            None,
            "the actual job drop releases even after a logical cancellation"
        );
    }
}

#[test]
fn terminal_invalidation_retains_a_held_slot_and_stays_terminal_after_release() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let (job, handle, _deadline) = reserve_held_main(&core, &pipeline);
    let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");

    core.invalidate_terminal();
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Dead,
        "terminal invalidation killed the logical authority"
    );
    assert_eq!(core.observe_deadline(&handle), None);
    assert_eq!(
        CloseCore::reserve_persist(&core, &pipeline).err(),
        Some(CloseRefusal::Closed),
        "a closed core refuses new work"
    );
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Closed)
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(stamp),
        "terminal invalidation retained the real held slot"
    );

    drop(job);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "the actual guard drop released the exact stamp after terminal closure"
    );
    assert_eq!(
        core.begin_pipeline(),
        Err(CloseRefusal::Closed),
        "terminal closure stays terminal after the release"
    );
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
        Some(CloseRefusal::Closed)
    );
    core.invalidate_terminal();
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Dead,
        "terminal invalidation stays idempotent after release"
    );
}

#[test]
fn checked_exhaustions_while_a_job_is_held_retain_occupancy_and_reject_new_work() {
    // Epoch exhaustion closes admission terminally while the main job
    // guard is held; the held slot survives.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        core.seed_counters(u64::MAX, 0, 0);
        assert_eq!(
            core.begin_pipeline(),
            Err(CloseRefusal::Closed),
            "the checked epoch counter refuses to wrap"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
            SettleOutcome::Dead,
            "exhaustion retired the logical authority"
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            Some(stamp),
            "exhaustion retained the held slot"
        );
        drop(job);
        assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    }

    // Token exhaustion through the retained-token mint, main job held.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        core.seed_counters(1, u32::MAX, 1);
        assert_eq!(
            core.mint_notice(&pipeline),
            Err(CloseRefusal::Closed),
            "the checked token counter refuses to wrap"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
            SettleOutcome::Dead
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            Some(stamp),
            "token exhaustion retained the held slot"
        );
        drop(job);
        assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    }

    // Op exhaustion through the free persistence reserve, main job held.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle, _deadline) = reserve_held_main(&core, &pipeline);
        let stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
        core.seed_counters(1, 0, u64::MAX);
        assert_eq!(
            CloseCore::reserve_persist(&core, &pipeline).err(),
            Some(CloseRefusal::Closed),
            "the checked op counter refuses to wrap or alias"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Main, Instant::now()),
            SettleOutcome::Dead
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Main),
            Some(stamp),
            "op exhaustion retained the held slot"
        );
        assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
        drop(job);
        assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    }

    // Time exhaustion through an unstampable main budget while the
    // persistence job guard is held.
    {
        let core = CloseCore::new();
        let pipeline = core.begin_pipeline().expect("the pipeline begins");
        let (job, handle) =
            CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");
        let stamp = core.test_slot_stamp(SlotKind::Persist).expect("held");
        assert_eq!(
            CloseCore::reserve_main(&core, &pipeline, Duration::MAX, Instant::now()).err(),
            Some(CloseRefusal::Closed),
            "checked deadline arithmetic refuses an unstampable budget"
        );
        assert_eq!(
            core.admit_reserved(&handle, SlotKind::Persist, Instant::now()),
            SettleOutcome::Dead,
            "time exhaustion retired the logical authority"
        );
        assert_eq!(
            core.test_slot_stamp(SlotKind::Persist),
            Some(stamp),
            "time exhaustion retained the held persist slot"
        );
        drop(job);
        assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
        assert_eq!(
            CloseCore::reserve_main(&core, &pipeline, FUTURE_BUDGET, Instant::now()).err(),
            Some(CloseRefusal::Closed),
            "exhaustion keeps rejecting new work"
        );
    }
}

#[test]
fn a_real_destructor_reenters_the_core_outside_every_guard() {
    let core = CloseCore::new();
    let record = Rc::new(Cell::new(REENTRY_STARTED));

    // Normal completion: the closure's own drops run outside every
    // leaf guard, so the destructor's re-entry must simply succeed.
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline);
    let job_core = Arc::clone(&core);
    let job_record = Rc::clone(&record);
    let job: Box<dyn FnOnce()> = Box::new(move || {
        let _reenters = Reentrant {
            core: job_core,
            record: job_record,
        };
        let _owned = reservation;
    });
    job();
    assert_eq!(
        record.get(),
        REENTRY_DONE,
        "the destructor re-entered the core during the closure's own drop"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "the guard released and the re-entry saw an open core"
    );

    // Unwind: the destructor runs during the panic unwind and its
    // re-entry must still succeed without any lock cycle.
    let pipeline2 = core.begin_pipeline().expect("the core stays open");
    let (reservation, _handle, _deadline) = reserve_held_main(&core, &pipeline2);
    let job_core = Arc::clone(&core);
    let job_record = Rc::clone(&record);
    let job: Box<dyn FnOnce()> = Box::new(move || {
        let _reenters = Reentrant {
            core: job_core,
            record: job_record,
        };
        let _owned = reservation;
        panic!("the job unwinds while owning its reservation");
    });
    let outcome = catch_unwind(AssertUnwindSafe(|| job()));
    assert!(outcome.is_err(), "the job's panic really happened");
    assert_eq!(
        record.get(),
        REENTRY_DONE,
        "the destructor re-entered the core during the unwind's drops"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        None,
        "the unwind released the guard after the re-entry completed"
    );
}

#[test]
fn retained_token_and_stored_deadline_are_stable_through_reservation_and_admission() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let (persist_job, persist_handle) =
        CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");

    assert_eq!(
        persist_handle.parts().2,
        ClosePhase::Persisting,
        "the persistence reservation issued the Persisting phase"
    );
    assert_eq!(
        persist_handle.parts().3,
        Some(token.token),
        "the persistence job copied the retained token FROM the leaf"
    );
    assert_eq!(
        core.observe_deadline(&persist_handle),
        Some(None),
        "persistence stamps no invented wall-time"
    );

    let (main_job, main_handle, main_deadline) = reserve_held_main(&core, &pipeline);
    assert_eq!(
        main_handle.parts().2,
        ClosePhase::MainQueued,
        "the main reservation issued the MainQueued phase"
    );
    assert_eq!(
        main_handle.parts().3,
        Some(token.token),
        "the main job copied the same retained token FROM the leaf"
    );
    assert_eq!(
        core.observe_deadline(&main_handle),
        Some(Some(main_deadline)),
        "the returned deadline is the stored one"
    );
    assert_eq!(
        core.observe_deadline(&main_handle),
        Some(Some(main_deadline)),
        "repeated observation of the stored deadline is stable"
    );
    assert_eq!(
        core.admit_reserved(&main_handle, SlotKind::Main, Instant::now()),
        SettleOutcome::Current,
        "the far deadline stays unexpired"
    );
    assert_eq!(
        core.observe_deadline(&main_handle),
        None,
        "the consumed operation observes nothing"
    );

    drop(main_job);
    let (job2, handle2, deadline2) = reserve_expired_main(&core, &pipeline);
    assert_eq!(
        core.observe_deadline(&handle2),
        Some(Some(deadline2)),
        "the re-reserved stored deadline is observable"
    );
    assert_eq!(
        core.admit_reserved(&handle2, SlotKind::Main, deadline2),
        SettleOutcome::Expired {
            deadline: deadline2
        },
        "the expired settlement carries exactly the stored deadline"
    );
    drop(job2);
    drop(persist_job);
}
