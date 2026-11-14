// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the R7 dormant main-job parking handoff
//! (WI-947): every fixture drives the actual [`CloseCore`] through the
//! genuine sealed [`queue_job`] factory, the landed R6 entries and actual
//! owning guards with supplied monotonic instants — no fabricated stage,
//! slot or instant state, no sleeps, no threads, no shadow model. The
//! private leaf is only READ via `lock()`; positive jobs come ONLY from
//! real accepted proofs through the factory; the fake dispatcher owns the
//! moved job plus a pre-acquired sender-only capability and never touches
//! a dropped or Arc-retained parking. Direct `abandon_main` calls
//! observe their bool; the Drop-internal bool is never asserted.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{queue_job, try_return, HintSend, MainJob, MainParking, QueueJob, ReturnSend};
use crate::tray::close_core::policy::main::{MainDecision, MainSamples};
use crate::tray::close_core::policy::persist::{
    ContinueDecision, WriteAdmission, WriteDecision, WriteResult,
};
use crate::tray::close_core::policy::sampling::{
    ExpiryDecision, ProofAssessment, ProofDecision, ReadyProof, SampleStart, SampleTicket,
};
use crate::tray::close_core::policy::{AskOutcome, QuitGrant, Stage};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, NoticeToken, OpHandle, Pipeline, SlotKind,
};

/// The one proof budget every fixture stamps.
const BUDGET: Duration = Duration::from_secs(2);

/// A plain owned payload counting its own destruction; the counter proves
/// payload ownership moves through the factory, channel and disposal.
struct Payload {
    drops: Arc<AtomicUsize>,
}

impl Payload {
    /// Tracks a fresh counter owned by the fixture.
    fn tracked(drops: &Arc<AtomicUsize>) -> Self {
        Self {
            drops: Arc::clone(drops),
        }
    }

    /// Reads the destruction count (also exercises `MainJob::payload`).
    fn count(&self) -> usize {
        self.drops.load(Ordering::SeqCst)
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// An owned payload whose destructor reenters the actual core OUTSIDE
/// every guard: it asserts the record was already consumed by the abandon
/// pass, that the physical slot is STILL held during payload destruction,
/// and that a stale invalidation is a scoped no-op — guard-free wrapper
/// mechanics only, never production envelope pairing.
struct ReentrantPayload {
    core: Arc<CloseCore>,
    stale: Pipeline,
    reentries: Arc<AtomicUsize>,
}

impl Drop for ReentrantPayload {
    fn drop(&mut self) {
        self.reentries.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(self.core.lock().stage, Stage::Idle));
        assert!(self.core.lock().expected.is_none());
        assert!(self.core.test_slot_stamp(SlotKind::Main).is_some());
        assert!(!self.core.invalidate(&self.stale));
    }
}

/// Unwraps an expected successful ask.
fn asked(outcome: AskOutcome) -> (Pipeline, OpHandle, Instant) {
    match outcome {
        AskOutcome::Asked {
            pipeline,
            handle,
            deadline,
        } => (pipeline, handle, deadline),
        AskOutcome::Quit(_) => panic!("unexpected quit grant"),
        AskOutcome::Dead => panic!("unexpected dead ask"),
    }
}

/// Unwraps an expected unique sampling ticket.
fn ticket(start: SampleStart) -> SampleTicket {
    match start {
        SampleStart::Ticket(began) => began,
        SampleStart::Quit(_) => panic!("unexpected quit grant"),
        SampleStart::Dead => panic!("unexpected dead begin"),
    }
}

/// The fully admitted, live, non-quitting Proved assessment.
fn proved(notice_seen: bool) -> ProofAssessment {
    ProofAssessment::Proved {
        admits: true,
        enabled: true,
        live: true,
        quitting: false,
        notice_seen,
    }
}

/// Consumes the granted value outside every guard; the owned counter
/// proves the one-shot move happened.
fn consume_quit(_grant: QuitGrant, counter: &mut u32) {
    *counter += 1;
}

/// Unwraps an expected same-token Notice decision.
fn notice_token(decision: ProofDecision) -> NoticeToken {
    match decision {
        ProofDecision::Notice(token) => token,
        other => panic!("expected Notice, got {other:?}"),
    }
}

/// Unwraps the unique `Queued` job. Full destructure only — a consumed
/// `matches!` temporary would drop the move-only guard (GOTCHA-750).
fn queued_job<P>(decision: QueueJob<P>) -> MainJob<P> {
    match decision {
        QueueJob::Queued(job) => job,
        QueueJob::Busy(..) => panic!("unexpected Busy"),
        QueueJob::Dead(_) => panic!("unexpected Dead"),
        QueueJob::Quit(..) => panic!("unexpected quit grant"),
    }
}

/// The fully positive final-decision samples.
fn positive_samples() -> MainSamples {
    MainSamples {
        admits: true,
        enabled: true,
        live: true,
        quitting: false,
        recovery_pending: false,
    }
}

/// The recovery-pending final-decision samples.
fn pending_samples() -> MainSamples {
    MainSamples {
        admits: true,
        enabled: true,
        live: true,
        quitting: false,
        recovery_pending: true,
    }
}

/// The failed-admission final-decision samples.
fn failed_samples() -> MainSamples {
    MainSamples {
        admits: false,
        enabled: true,
        live: true,
        quitting: false,
        recovery_pending: false,
    }
}

/// Drives one genuine seen-Proof1 ask→sample→commit progression to Ready
/// on a fresh pipeline and returns the pipeline and the accepted proof.
fn genuine_ready(core: &CloseCore, now: Instant) -> (Pipeline, ReadyProof) {
    let (pipeline, handle, _deadline) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    match core.commit_sample(began, proved(true), now) {
        ProofDecision::Ready(proof) => (pipeline, proof),
        other => panic!("expected Ready, got {other:?}"),
    }
}

/// Drives one genuine persisted Proof2 to Ready on the retained-token
/// path, dropping the persist reservation inside; the retained token is
/// the authority for matching-token cancellation fixtures.
fn persisted_ready(core: &Arc<CloseCore>, now: Instant) -> (ReadyProof, NoticeToken) {
    let (_pipeline, handle, _deadline) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    let token = notice_token(core.commit_sample(began, proved(false), now));
    let (reservation, handle) = match CloseCore::continue_reserve(core, token) {
        ContinueDecision::Reserved {
            reservation,
            handle,
        } => (reservation, handle),
        _ => panic!("unexpected continue outcome"),
    };
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let completion = now + Duration::from_millis(100);
    let (proof2_handle, _proof2_deadline) =
        match core.finish_write(&handle, WriteResult::Succeeded, completion) {
            WriteDecision::Proof2 { handle, deadline } => (handle, deadline),
            _ => panic!("expected genuine Proof2"),
        };
    drop(reservation);
    let began = ticket(core.begin_sample(proof2_handle, completion));
    match core.commit_sample(began, proved(true), completion) {
        ProofDecision::Ready(proof) => (proof, token),
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[test]
fn genuine_main_queued_ownership_moves_actor_fake_dispatcher_capacity_one_channel_back_to_actor_with_one_outstanding_main_slot_and_no_duplicate_guard(
) {
    let now = Instant::now();

    // Core A: the positive sealed-factory roundtrip actor → closure →
    // capacity-one channel → actor → park, with exactly one outstanding
    // slot and no duplicate guard at any point.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    // The sender-only capability is acquired BEFORE dispatch.
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let parts = job.handle().parts();
    let deadline = job.deadline();
    assert_eq!(deadline, now + Duration::from_secs(2));
    assert_eq!(job.payload().count(), 0);
    assert_eq!(parts.2, ClosePhase::MainQueued);
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    // The raw duplicate on the current pipeline is Busy: no second guard.
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, BUDGET, now).err(),
        Some(CloseRefusal::Busy)
    );
    // Actor → closure → channel → actor → park; the dispatcher uses ONLY
    // the pre-acquired capability.
    let dispatcher: Box<dyn FnOnce() -> ReturnSend<Payload>> =
        Box::new(move || try_return(&tx, job));
    assert!(matches!(dispatcher(), ReturnSend::Returned));
    let parked = parking.take_returned().expect("the job returned");
    assert_eq!(parked.handle().parts(), parts);
    assert_eq!(parked.deadline(), deadline);
    assert_eq!(parked.payload().count(), 0);
    parking.give(parked);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    // Actual owner disposal alone releases the slot and destroys the payload.
    drop(parking.take_held().expect("the parked job"));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // Core B: Dead from a genuinely invalidated Ready proof preserves the
    // payload — the drop counter stays 0 until the caller disposes it.
    let core = CloseCore::ready_fixture();
    let drops = Arc::new(AtomicUsize::new(0));
    let (pipeline, proof) = genuine_ready(&core, now);
    assert!(core.invalidate(&pipeline));
    let dead = queue_job(&core, proof, Payload::tracked(&drops), now);
    let payload = match dead {
        QueueJob::Dead(payload) => payload,
        _ => panic!("expected Dead"),
    };
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(payload);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // Core C: Quit from the genuine Ready path at the established
    // 64-step overflow boundary (the landed construction; no new
    // arithmetic, fail-not-skip precondition), payload preserved.
    let core = CloseCore::ready_fixture();
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut boundary = Instant::now();
    for power in (0..64u32).rev() {
        if let Some(next) = boundary.checked_add(Duration::from_secs(1u64 << power)) {
            boundary = next;
        }
    }
    assert!(
        boundary.checked_add(Duration::from_secs(2)).is_none(),
        "the 64-step boundary must leave less headroom than the main budget"
    );
    let quit = queue_job(&core, proof, Payload::tracked(&drops), boundary);
    let (grant, payload) = match quit {
        QueueJob::Quit(grant, payload) => (grant, payload),
        _ => panic!("expected Quit"),
    };
    consume_quit(grant, &mut 0);
    assert!(core.lock().quit_requested);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(payload);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // Core D: Busy keeps the sole proof and the payload (counter stays 0
    // under caller ownership); the successful same-core retry of a Busy
    // proof is fixture 5(c)'s subject.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (old_job, _old_handle, _old_deadline) =
        CloseCore::reserve_main(&core, &prior, BUDGET, now).expect("the raw slot is free");
    let old_stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
    let (_pipeline, proof) = genuine_ready(&core, now);
    let busy = queue_job(&core, proof, Payload::tracked(&drops), now);
    let (_proof, payload) = match busy {
        QueueJob::Busy(proof, payload) => (proof, payload),
        _ => panic!("expected Busy"),
    };
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    drop(payload);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    drop(old_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn held_parks_and_coalesced_non_owning_wake_hints_carry_no_job_and_redispatch_keeps_same_stamp_handle_original_deadline_with_fresh_samples_and_no_ui_wait(
) {
    let now = Instant::now();
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    let parts = job.handle().parts();
    let deadline = job.deadline();
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    // The callback commits Held and parks the job back through the
    // pre-acquired capability, returning immediately.
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(watch, pending_samples(), now) {
                MainDecision::Held => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Held, got {other:?}"),
            },
        );
    dispatcher();
    let parked = parking.take_returned().expect("the held job returned");
    parking.give(parked);
    // Coalesced non-owning hints: fresh, then merged; drain once.
    assert!(matches!(parking.hint(), HintSend::Signalled));
    assert!(matches!(parking.hint(), HintSend::Coalesced));
    assert!(parking.take_hint());
    assert!(!parking.take_hint());
    // Re-dispatch keeps the SAME handle, original deadline and slot with
    // no second reservation; every commit receives fresh samples.
    let job = parking.take_held().expect("the parked job");
    assert_eq!(job.handle().parts(), parts);
    assert_eq!(job.deadline(), deadline);
    assert_eq!(core.observe_deadline(job.handle()), Some(Some(deadline)));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    // A prior Held authorizes nothing: fresh admits:false settles.
    assert!(matches!(
        core.main_commit(watch, failed_samples(), now),
        MainDecision::Settled
    ));
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn cancel_while_queued_retains_the_closure_owned_slot_until_actual_closure_drop_while_cancel_while_parked_disposes_only_the_actor_owned_value(
) {
    let now = Instant::now();

    // (a) WHILE QUEUED: matching-token Cancel clears the logical record
    // and keeps the foreign closure's slot until ITS actual drop.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (proof, token) = persisted_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    let dispatcher: Box<dyn FnOnce()> = Box::new(move || {
        // The closure never reaches its commit: it is dropped owning the job.
        let _uncommitted = job;
    });
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(dispatcher);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (b) WHILE PARKED: Held expiry grants the one causal Quit; the slot
    // stays until the actor disposes its OWNED value; no observer
    // released it earlier.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    let deadline = job.deadline();
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(watch, pending_samples(), now) {
                MainDecision::Held => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Held, got {other:?}"),
            },
        );
    dispatcher();
    let parked = parking.take_returned().expect("the held job returned");
    parking.give(parked);
    match core.expire(watch, deadline) {
        ExpiryDecision::Quit(grant) => consume_quit(grant, &mut 0),
        other => panic!("the due watch must grant once, got {other:?}"),
    }
    assert!(core.lock().quit_requested);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    // Only the actor's disposal of its owned value releases the slot.
    drop(parking.take_held().expect("the parked job"));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn stale_return_late_hint_and_dead_callback_cannot_mutate_newer_state_or_displace_a_distinct_live_job_reachability_stated(
) {
    let now = Instant::now();
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let stale_watch = core.operation_watch(job.handle()).expect("watch");
    // The callback commits Hide and returns the job AFTER the logical
    // consumption — the reachable stale-return shape.
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(stale_watch, positive_samples(), now) {
                MainDecision::Hide => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Hide, got {other:?}"),
            },
        );
    dispatcher();
    assert!(core.lock().expected.is_none());
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the physical owner is retained after Hide");
    // A newer genuine pipeline supersedes while the stale job is parked.
    let (_new_pipeline, _new_proof) = genuine_ready(&core, now);
    assert!(matches!(&core.lock().stage, Stage::Ready(_)));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    let stale = parking.take_returned().expect("the stale job returned");
    // Disposing the stale job mutates nothing newer; the FALSE abandon is
    // a no-op (record consumed) and the reservation drop releases only
    // the old slot.
    drop(stale);
    assert!(matches!(&core.lock().stage, Stage::Ready(_)));
    assert!(!core.lock().quit_requested);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    // The dead callback is Dead against the consumed record/newer
    // pipeline (landed R6 row).
    assert!(matches!(
        core.main_commit(stale_watch, positive_samples(), now),
        MainDecision::Dead
    ));
    // A late actor-local hint carries no authority: bare token only.
    assert!(matches!(parking.hint(), HintSend::Signalled));
    assert!(parking.take_hint());
    assert!(!parking.take_hint());
    // Reachability stated: displacing a DISTINCT LIVE job is unreachable
    // in the normal one-core protocol (one main slot + sealed factory);
    // cross-core coexistence and independence are fixture 10's subject.
}

#[test]
fn shutdown_disconnected_and_dispatch_refusal_dispose_only_the_actually_owned_job_with_truthful_results_and_guard_free_reentrancy(
) {
    let now = Instant::now();

    // (a) Refused dispatch: the closure is dropped without ever running;
    // the abandon consumes the stranded record and releases once.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let refused = Box::new(move || {
        let _never_invoked = job;
    });
    drop(refused);
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (b) Real shutdown: ONLY the pre-acquired sender capability survives
    // the entire parking (receiver included) being dropped; the in-flight
    // callback truthfully receives Disconnected(actual job) and disposes
    // it guard-free, with the reentrant payload seeing the retained slot
    // before release.
    let core = Arc::new(CloseCore::ready_fixture());
    let reentries = Arc::new(AtomicUsize::new(0));
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (_pipeline, proof) = genuine_ready(&core, now);
    let parking = MainParking::new();
    let tx = parking.return_sender();
    let payload = ReentrantPayload {
        core: Arc::clone(&core),
        stale: prior,
        reentries: Arc::clone(&reentries),
    };
    let job = queued_job(queue_job(&core, proof, payload, now));
    let dispatcher: Box<dyn FnOnce()> = Box::new(move || match try_return(&tx, job) {
        ReturnSend::Disconnected(job) => drop(job),
        ReturnSend::Full(_) => panic!("unexpected Full"),
        ReturnSend::Returned => panic!("unexpected Returned after shutdown"),
    });
    drop(parking);
    dispatcher();
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(reentries.load(Ordering::SeqCst), 1);

    // (c) Same-core retry: the newer Ready is genuinely Busy WHILE the old
    // owner is retained, the actual old owner is dropped, and only then
    // does the SAME proof retry to Queued — never Busy after release.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (old_job, _old_handle, _old_deadline) =
        CloseCore::reserve_main(&core, &prior, BUDGET, now).expect("the raw slot is free");
    let old_stamp = core.test_slot_stamp(SlotKind::Main).expect("held");
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (proof, payload) = match queue_job(&core, proof, Payload::tracked(&drops), now) {
        QueueJob::Busy(proof, payload) => (proof, payload),
        _ => panic!("expected Busy with the sole proof"),
    };
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    drop(old_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    let job = queued_job(queue_job(&core, proof, payload, now));
    assert_ne!(
        core.test_slot_stamp(SlotKind::Main),
        Some(old_stamp),
        "the retry is a distinct operation"
    );
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn dispatcher_unwind_releases_exactly_once_and_never_strands_a_reservation_or_parked_value() {
    let now = Instant::now();
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking: MainParking<Payload> = MainParking::new();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    let dispatcher: Box<dyn FnOnce()> = Box::new(move || {
        let _owned = job;
        panic!("the dispatcher unwinds while owning its job");
    });
    let outcome = catch_unwind(AssertUnwindSafe(|| dispatcher()));
    assert!(outcome.is_err(), "the unwind really happened");
    // The unwind's Drop consumed the live record once and released the
    // slot exactly once; a duplicate release of that stamp is a no-op.
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert!(!core.test_release_stamp(SlotKind::Main, stamp));
    // No parked or channel leak: nothing was parked and nothing returned.
    assert!(parking.take_returned().is_none());
    assert!(parking.take_held().is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn identity_scoped_abandon_consumes_only_this_main_queued_record_after_hide_held_settled_dead_terminal_and_supersession(
) {
    let now = Instant::now();

    // (i) Live MainQueued: the direct abandon returns TRUE and consumes
    // the record; the slot is retained until the actual parked drop.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    core.operation_watch(job.handle())
        .expect("watch before abandon");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    assert!(core.abandon_main(job.handle()));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert!(core.operation_watch(job.handle()).is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (ii) Hide first: the record is consumed; the direct abandon is
    // FALSE with a full unchanged snapshot; the slot follows the owner.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(watch, positive_samples(), now) {
                MainDecision::Hide => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Hide, got {other:?}"),
            },
        );
    dispatcher();
    let hidden = parking.take_returned().expect("the job returned");
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);
    assert!(!core.abandon_main(hidden.handle()));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);
    drop(hidden);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (iii) Settled first: FALSE, snapshot unchanged, slot until drop.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    assert!(matches!(
        core.main_commit(watch, failed_samples(), now),
        MainDecision::Settled
    ));
    assert!(!core.abandon_main(job.handle()));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.test_slot_stamp(SlotKind::Main).is_some());
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (iv) Supersession: FALSE leaves the superseding flow intact.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    assert!(core.begin_pipeline().is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(!core.abandon_main(job.handle()));
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    let (_pipeline, proof) = genuine_ready(&core, now);
    let newer = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    assert!(core.lock().expected.is_some());
    drop(newer);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // (v) Terminal: FALSE, no grant, no mutation, slot until actual drop.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    core.invalidate_terminal();
    assert!(!core.abandon_main(job.handle()));
    assert!(core.lock().terminal);
    assert!(!core.lock().quit_requested);
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // (vi) LIVE HELD (F1): Held mutates nothing, so the direct abandon on
    // the parked job's still-live record returns TRUE and consumes it;
    // the watch dies; the slot is retained until the actual parked drop.
    let core = Arc::new(CloseCore::ready_fixture());
    let drops = Arc::new(AtomicUsize::new(0));
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job = queued_job(queue_job(&core, proof, Payload::tracked(&drops), now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(watch, pending_samples(), now) {
                MainDecision::Held => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Held, got {other:?}"),
            },
        );
    dispatcher();
    let parked = parking.take_returned().expect("the held job returned");
    parking.give(parked);
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    assert!(core.lock().expected.is_some());
    // DIRECT observed abandon: TRUE consumes the live Held record.
    let held = parking.take_held().expect("the parked job");
    assert!(core.abandon_main(held.handle()));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert!(core.operation_watch(held.handle()).is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(held);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn payload_drop_reenters_guard_free_with_the_physical_owner_retained_until_the_actual_disposal_point(
) {
    let now = Instant::now();
    let core = Arc::new(CloseCore::ready_fixture());
    let reentries = Arc::new(AtomicUsize::new(0));
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let payload = ReentrantPayload {
        core: Arc::clone(&core),
        stale: prior,
        reentries: Arc::clone(&reentries),
    };
    let job = queued_job(queue_job(&core, proof, payload, now));
    let watch = core.operation_watch(job.handle()).expect("watch");
    core.test_slot_stamp(SlotKind::Main)
        .expect("the job owns the slot");
    let callback_core = Arc::clone(&core);
    let dispatcher: Box<dyn FnOnce()> =
        Box::new(
            move || match callback_core.main_commit(watch, pending_samples(), now) {
                MainDecision::Held => {
                    assert!(matches!(try_return(&tx, job), ReturnSend::Returned));
                }
                other => panic!("expected Held, got {other:?}"),
            },
        );
    dispatcher();
    let parked = parking.take_returned().expect("the held job returned");
    parking.give(parked);
    // The ACTUAL disposal of the actor-owned parked job: the abandon
    // consumed the live Held record first (observed by the payload's
    // reentry as Idle/expected-None), the slot was STILL held through
    // payload destruction, and only the reservation's Drop releases it.
    let held = parking.take_held().expect("the parked job");
    drop(held);
    assert_eq!(reentries.load(Ordering::SeqCst), 1);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn un_drained_shared_return_channel_full_from_two_distinct_real_cores_is_a_deliberately_abnormal_seam_not_reachable_under_the_per_core_protocol(
) {
    let now = Instant::now();
    // DELIBERATELY ABNORMAL SEAM, labeled: two DISTINCT real owned cores,
    // two genuine factory jobs, one shared un-drained channel — contrary
    // to the normal one-parking-per-core protocol. Never two simultaneous
    // reservations on one core (core 307–309).
    let core_a = Arc::new(CloseCore::ready_fixture());
    let core_b = Arc::new(CloseCore::ready_fixture());
    let drops_a = Arc::new(AtomicUsize::new(0));
    let drops_b = Arc::new(AtomicUsize::new(0));
    let (_pipeline_a, proof_a) = genuine_ready(&core_a, now);
    let (_pipeline_b, proof_b) = genuine_ready(&core_b, now);
    let mut parking = MainParking::new();
    let tx = parking.return_sender();
    let job_a = queued_job(queue_job(&core_a, proof_a, Payload::tracked(&drops_a), now));
    let job_b = queued_job(queue_job(&core_b, proof_b, Payload::tracked(&drops_b), now));
    let stamp_a = core_a
        .test_slot_stamp(SlotKind::Main)
        .expect("core A's job owns its slot");
    assert!(matches!(try_return(&tx, job_a), ReturnSend::Returned));
    match try_return(&tx, job_b) {
        ReturnSend::Full(job_b) => {
            // The hand-back OWNS the actual job; its disposal affects
            // only core B's record and slot.
            drop(job_b);
        }
        _ => panic!("expected Full(actual job)"),
    }
    assert_eq!(drops_b.load(Ordering::SeqCst), 1);
    assert_eq!(core_b.test_slot_stamp(SlotKind::Main), None);
    assert!(matches!(core_b.lock().stage, Stage::Idle));
    assert_eq!(core_a.test_slot_stamp(SlotKind::Main), Some(stamp_a));
    // Draining the channel re-owns job A; its disposal releases core A.
    let back = parking.take_returned().expect("job A drained");
    drop(back);
    assert_eq!(core_a.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(drops_a.load(Ordering::SeqCst), 1);
}

#[test]
fn pair_core_disposal_independence_two_genuine_jobs_from_equal_identity_cores_dispose_without_cross_contamination(
) {
    let now = Instant::now();
    // Two genuine same-step cores ASSERT equal full numeric identities
    // (epoch, op, phase, token — there is no core discriminator), and
    // disposal of one affects only its own core's record and slot.
    let core_a = Arc::new(CloseCore::ready_fixture());
    let core_b = Arc::new(CloseCore::ready_fixture());
    let drops_a = Arc::new(AtomicUsize::new(0));
    let drops_b = Arc::new(AtomicUsize::new(0));
    let (_pipeline_a, proof_a) = genuine_ready(&core_a, now);
    let (_pipeline_b, proof_b) = genuine_ready(&core_b, now);
    let job_a = queued_job(queue_job(&core_a, proof_a, Payload::tracked(&drops_a), now));
    let job_b = queued_job(queue_job(&core_b, proof_b, Payload::tracked(&drops_b), now));
    assert_eq!(job_a.handle().parts(), job_b.handle().parts());
    assert_eq!(job_a.payload().count(), 0);
    assert_eq!(job_b.payload().count(), 0);
    let watch_a = core_a.operation_watch(job_a.handle()).expect("watch A");
    let watch_b = core_b.operation_watch(job_b.handle()).expect("watch B");
    let stamp_b = core_b
        .test_slot_stamp(SlotKind::Main)
        .expect("B owns its slot");
    // Dispose A: A's record consumed and slot released; B untouched.
    drop(job_a);
    assert!(matches!(core_a.lock().stage, Stage::Idle));
    assert!(core_a.lock().expected.is_none());
    assert_eq!(core_a.test_slot_stamp(SlotKind::Main), None);
    assert!(matches!(
        core_a.main_commit(watch_a, positive_samples(), now),
        MainDecision::Dead
    ));
    assert!(matches!(core_b.lock().stage, Stage::MainQueued));
    assert!(core_b.lock().expected.is_some());
    assert_eq!(core_b.test_slot_stamp(SlotKind::Main), Some(stamp_b));
    assert!(matches!(
        core_b.main_commit(watch_b, pending_samples(), now),
        MainDecision::Held
    ));
    // Dispose B afterwards: B consumed and released too.
    drop(job_b);
    assert!(matches!(core_b.lock().stage, Stage::Idle));
    assert_eq!(core_b.test_slot_stamp(SlotKind::Main), None);
}
