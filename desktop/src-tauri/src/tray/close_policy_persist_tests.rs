// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the R5 persistence policy (WI-945): every
//! fixture drives the actual [`CloseCore`] through the real policy entry
//! points and raw leaf plumbing with supplied monotonic instants, the
//! existing `seed_counters`/`test_slot_stamp`/`malformed` APIs and actual
//! owning guards — no fabricated stage, mark, slot or instant state, no
//! sleeps, no shadow transition model. The private leaf is only READ via
//! `lock()`; reservations and tickets come only from real entries. Owned
//! fake payloads prove guard-free destruction/reentrancy/slot retention
//! only — never production envelope pairing or native persistence.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::{AskOutcome, QuitGrant, Stage};
use super::{ContinueDecision, WriteAdmission, WriteDecision, WriteResult, PROOF2_BUDGET};
use crate::tray::close_core::policy::sampling::{
    ExpiryDecision, ProofAssessment, ProofDecision, SampleStart, SampleTicket,
};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, NoticeToken, OpHandle, PersistReservation, Pipeline,
    SettleOutcome, SlotKind,
};

/// The one proof budget every fixture stamps.
const BUDGET: Duration = Duration::from_secs(2);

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

/// Unwraps an expected Continue reservation. `ContinueDecision` carries
/// no `Debug`, so failures name the phase without formatting it.
fn reserved(decision: ContinueDecision) -> (PersistReservation, OpHandle) {
    match decision {
        ContinueDecision::Reserved {
            reservation,
            handle,
        } => (reservation, handle),
        ContinueDecision::AlreadyAccepted => panic!("unexpected AlreadyAccepted"),
        ContinueDecision::Busy => panic!("unexpected Busy"),
        ContinueDecision::Quit(_) => panic!("unexpected quit grant"),
        ContinueDecision::Dead => panic!("unexpected dead continue"),
    }
}

/// Unwraps an expected same-token Notice decision.
fn notice_token(decision: ProofDecision) -> NoticeToken {
    match decision {
        ProofDecision::Notice(token) => token,
        other => panic!("expected Notice, got {other:?}"),
    }
}

/// Drives one genuine ask→sample→commit(unseen) progression to Notice and
/// returns the minted pipeline and retained token — no manufactured state.
fn genuine_notice(core: &CloseCore, now: Instant) -> (Pipeline, NoticeToken) {
    let (pipeline, handle, _deadline) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    let token = notice_token(core.commit_sample(began, proved(false), now));
    (pipeline, token)
}

/// Drives one genuine marked-Persisting entry: Notice → Continue
/// reservation → admitted write mark. Returns the owning reservation, the
/// full handle, the retained token and the minted pipeline.
fn marked_entry(
    core: &Arc<CloseCore>,
    now: Instant,
) -> (PersistReservation, OpHandle, NoticeToken, Pipeline) {
    let (pipeline, token) = genuine_notice(core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(core, token));
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    assert!(core.lock().write_admitted.is_some());
    (reservation, handle, token, pipeline)
}

#[test]
fn genuine_notice_continue_reserves_the_real_persist_slot_before_submission_and_same_token_duplicates_are_already_accepted(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, token) = genuine_notice(&core, now);
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert_eq!(core.lock().current_token, Some(token.token));

    // The genuine continue reserves the real persist slot before any
    // submission path and sets genuine Persisting with no deadline.
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    assert!(matches!(core.lock().stage, Stage::Persisting));
    let expected = core.lock().expected.expect("the persist expectation");
    assert_eq!(expected.identity.phase, ClosePhase::Persisting);
    assert_eq!(expected.deadline, None);
    assert_eq!(expected.required, Some(SlotKind::Persist));
    assert_eq!(core.lock().write_admitted, None);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(expected.identity.op)
    );

    // A same-token duplicate is AlreadyAccepted before admission...
    assert!(matches!(
        CloseCore::continue_reserve(&core, token),
        ContinueDecision::AlreadyAccepted
    ));
    // ...and after admission: neither can spawn a second job.
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    assert!(matches!(
        CloseCore::continue_reserve(&core, token),
        ContinueDecision::AlreadyAccepted
    ));
    assert_eq!(core.lock().write_admitted, Some(expected.identity.op));

    // Unrelated state is untouched: main slot free, quit latch unset.
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert!(!core.lock().quit_requested);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn stale_zero_wrong_token_terminal_cancelled_and_wrong_stage_continue_is_dead_unchanged() {
    let now = Instant::now();

    // Zero token: never minted, never matches; Notice preserved exactly.
    let zero = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&zero, now);
    assert!(matches!(
        CloseCore::continue_reserve(&zero, NoticeToken::malformed(0)),
        ContinueDecision::Dead
    ));
    assert!(matches!(zero.lock().stage, Stage::Notice));
    assert_eq!(zero.lock().current_token, Some(token.token));
    assert_eq!(zero.lock().write_admitted, None);
    assert_eq!(zero.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(zero.test_slot_stamp(SlotKind::Main), None);
    assert!(!zero.lock().quit_requested);

    // Foreign token on a genuine Notice: same negatives, same snapshot.
    let foreign = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&foreign, now);
    assert!(matches!(
        CloseCore::continue_reserve(
            &foreign,
            NoticeToken::malformed(token.token.wrapping_add(1))
        ),
        ContinueDecision::Dead
    ));
    assert!(matches!(foreign.lock().stage, Stage::Notice));
    assert_eq!(foreign.lock().current_token, Some(token.token));

    // Cancelled: the stale token is Dead and the core stays open.
    let cancelled = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&cancelled, now);
    assert!(cancelled.cancel_notice(token));
    assert!(matches!(
        CloseCore::continue_reserve(&cancelled, token),
        ContinueDecision::Dead
    ));
    assert!(matches!(cancelled.lock().stage, Stage::Idle));
    assert_eq!(cancelled.lock().current_token, None);
    assert!(!cancelled.lock().quit_requested);

    // A genuinely stale token against a fresh pipeline: Dead, newer Notice
    // preserved (tokens are minted once, so staleness is detectable).
    let stale = CloseCore::ready_fixture();
    let (_pipeline, stale_token) = genuine_notice(&stale, now);
    assert!(stale.cancel_notice(stale_token));
    let (_renewed, renewed_token) = genuine_notice(&stale, now);
    assert_ne!(stale_token.token, renewed_token.token);
    assert!(matches!(
        CloseCore::continue_reserve(&stale, stale_token),
        ContinueDecision::Dead
    ));
    assert!(matches!(stale.lock().stage, Stage::Notice));
    assert_eq!(stale.lock().current_token, Some(renewed_token.token));

    // Terminal: Dead WITHOUT any grant — Continue is not a fresh close
    // event and caused no exhaustion.
    let terminal = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&terminal, now);
    terminal.invalidate_terminal();
    assert!(matches!(
        CloseCore::continue_reserve(&terminal, token),
        ContinueDecision::Dead
    ));
    assert!(terminal.lock().terminal);
    assert!(!terminal.lock().quit_requested);

    // Wrong stage: a raw mint leaves Proof1 carrying a token; genuine
    // Notice is required and the drift state stays exactly as it was.
    let drift = CloseCore::ready_fixture();
    let (drift_pipeline, _handle, _deadline) = asked(drift.begin_close_ask(BUDGET, now));
    let minted = drift.mint_notice(&drift_pipeline).expect("raw mint");
    assert!(matches!(drift.lock().stage, Stage::Proof1));
    assert!(matches!(
        CloseCore::continue_reserve(&drift, minted),
        ContinueDecision::Dead
    ));
    assert!(matches!(drift.lock().stage, Stage::Proof1));
    assert_eq!(drift.lock().current_token, Some(minted.token));
    assert_eq!(drift.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn busy_continue_with_a_retained_prior_job_submits_nothing_preserves_notice_and_retries_only_after_the_actual_guard_drop(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // An OLD pipeline's persist job still physically owns the slot.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (old_job, _old_handle) =
        CloseCore::reserve_persist(&core, &prior).expect("the persist slot is free");
    let old_stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the old job owns the slot");

    // A genuine newer close reaches Notice; the retained job makes the
    // raw reservation Busy, and Continue preserves everything.
    let (_pipeline, token) = genuine_notice(&core, now);
    assert!(matches!(
        CloseCore::continue_reserve(&core, token),
        ContinueDecision::Busy
    ));
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert_eq!(core.lock().current_token, Some(token.token));
    assert_eq!(core.lock().write_admitted, None);
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(old_stamp));
    assert!(!core.lock().quit_requested);

    // Retry obeys the same physical slot only after the ACTUAL drop.
    drop(old_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    let (reservation, _handle) = reserved(CloseCore::continue_reserve(&core, token));
    assert!(matches!(core.lock().stage, Stage::Persisting));
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the retry owns the slot");
    assert_ne!(stamp, old_stamp, "the retry is a distinct operation");
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn begin_write_admits_once_sets_the_real_mark_repeated_admission_yields_no_io_authority_and_every_mismatched_field_is_dead_unchanged(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let op = core
        .lock()
        .expected
        .expect("the persist expectation")
        .identity
        .op;
    let (epoch, num, _phase, tok) = handle.parts();
    let stored_token = tok.expect("the persist identity carries the token");

    // Every independently mismatched identity field is Dead unchanged.
    for parts in [
        (epoch + 1, num, ClosePhase::Persisting, Some(stored_token)),
        (epoch, num + 1, ClosePhase::Persisting, Some(stored_token)),
        (epoch, num, ClosePhase::Proof2, Some(stored_token)),
        (
            epoch,
            num,
            ClosePhase::Persisting,
            Some(stored_token.wrapping_add(1)),
        ),
    ] {
        assert!(matches!(
            core.begin_write(&OpHandle::malformed(parts.0, parts.1, parts.2, parts.3)),
            WriteAdmission::Dead
        ));
        assert!(matches!(core.lock().stage, Stage::Persisting));
        assert_eq!(core.lock().write_admitted, None);
    }

    // The genuine handle admits exactly once and sets the real mark.
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    assert_eq!(core.lock().write_admitted, Some(op));
    assert!(core.lock().expected.is_some());
    // Repeated admission grants no IO authority and changes nothing.
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Duplicate
    ));
    assert_eq!(core.lock().write_admitted, Some(op));
    assert!(matches!(core.lock().stage, Stage::Persisting));

    // Cancellation prevents any later admission on the dead identity.
    assert!(core.cancel_notice(token));
    assert!(matches!(core.begin_write(&handle), WriteAdmission::Dead));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(op));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn cancellation_before_admission_performs_zero_owned_write_calls_while_cancellation_after_admission_never_rolls_back_and_the_late_finish_is_dead_with_same_core_liveness(
) {
    struct FakeJob {
        #[allow(dead_code)]
        reservation: PersistReservation,
        calls: Arc<AtomicUsize>,
    }
    impl FakeJob {
        /// The wrapper's IO step, callable only after a genuine admission.
        fn perform_write(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    let now = Instant::now();
    let io_calls = Arc::new(AtomicUsize::new(0));

    // BEFORE admission: the cancelled job performs zero owned IO calls.
    let before = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&before, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&before, token));
    let stamp = before
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot");
    let job = FakeJob {
        reservation,
        calls: Arc::clone(&io_calls),
    };
    assert!(before.cancel_notice(token));
    // The cancelled identity cannot admit, so the wrapper never starts IO.
    if matches!(before.begin_write(&handle), WriteAdmission::Admitted) {
        job.perform_write();
    }
    assert_eq!(
        io_calls.load(Ordering::SeqCst),
        0,
        "cancellation before admission performs zero owned IO calls"
    );
    // The late finish is Dead: the identity is gone entirely.
    assert!(matches!(
        before.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Dead
    ));
    assert!(!before.lock().quit_requested);
    assert_eq!(before.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(job);
    assert_eq!(before.test_slot_stamp(SlotKind::Persist), None);

    // AFTER admission: no rollback and no forced cancellation — the
    // admitted IO proceeds, and the late logical effect is Dead.
    let after = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&after, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&after, token));
    let stamp = after
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot");
    assert!(matches!(
        after.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let admitted_job = FakeJob {
        reservation,
        calls: Arc::clone(&io_calls),
    };
    assert!(after.cancel_notice(token));
    admitted_job.perform_write();
    assert_eq!(
        io_calls.load(Ordering::SeqCst),
        1,
        "admitted IO is not rolled back by cancellation"
    );
    assert!(matches!(
        after.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Dead
    ));
    assert_eq!(io_calls.load(Ordering::SeqCst), 1);
    assert!(!after.lock().quit_requested);
    assert_eq!(after.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(admitted_job);
    assert_eq!(after.test_slot_stamp(SlotKind::Persist), None);

    // Genuine SAME-core NONTERMINAL liveness: a fresh full run succeeds.
    let (renewed, renewed_token) = genuine_notice(&after, now);
    assert_eq!(renewed, Pipeline { epoch: 2 });
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&after, renewed_token));
    assert!(matches!(
        after.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    assert!(matches!(
        after.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Proof2 { .. }
    ));
    assert!(matches!(after.lock().stage, Stage::Proof2));
    drop(reservation);
}

#[test]
fn finish_write_failure_returns_notice_with_the_same_token_and_retry_needs_no_new_submission_until_the_previous_job_is_actually_disposed(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot");
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));

    // Failure returns to Notice with the SAME retained token.
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Failed, now),
        WriteDecision::Notice(_)
    ));
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert_eq!(core.lock().write_admitted, None);
    assert!(core.lock().expected.is_none());
    assert_eq!(core.lock().current_token, Some(token.token));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));

    // The old job is still alive: a retry is Busy and submits nothing.
    assert!(matches!(
        CloseCore::continue_reserve(&core, token),
        ContinueDecision::Busy
    ));
    assert!(matches!(core.lock().stage, Stage::Notice));
    // The old completion cannot fire twice: Dead, no extra quit.
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Dead
    ));
    assert!(!core.lock().quit_requested);

    // Only after ACTUAL disposal does the retry reserve, with a distinct op.
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    let (retry, _retry_handle) = reserved(CloseCore::continue_reserve(&core, token));
    let retry_stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the retry owns the slot");
    assert_ne!(retry_stamp, stamp, "the retry is a distinct operation");
    drop(retry);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // Cancel and Quit stay reachable after the error Notice.
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));
    let grant = core.invalidate_quit().expect("Quit stays reachable");
    consume_quit(grant, &mut 0);
    assert!(core.lock().quit_requested);
}

#[test]
fn finish_write_success_clears_the_mark_and_issues_genuine_fresh_proof2_with_a_new_checked_two_second_deadline_feeding_real_sampling_commit_expiry_and_refusals(
) {
    let now = Instant::now();

    // Core A: success → genuine Proof2 identity/deadline → real R4
    // sampling feeding into Ready with NO token mint.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot");
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let completion = now + Duration::from_millis(250);
    let (proof2_handle, proof2_deadline) =
        match core.finish_write(&handle, WriteResult::Succeeded, completion) {
            WriteDecision::Proof2 { handle, deadline } => (handle, deadline),
            WriteDecision::Notice(_) => panic!("unexpected error Notice"),
            WriteDecision::Quit(_) => panic!("unexpected quit grant"),
            WriteDecision::NotAdmitted => panic!("unexpected NotAdmitted"),
            WriteDecision::Dead => panic!("unexpected dead completion"),
        };
    assert_eq!(proof2_deadline, completion + PROOF2_BUDGET);
    assert!(matches!(core.lock().stage, Stage::Proof2));
    assert_eq!(core.lock().write_admitted, None);
    let expected = core.lock().expected.expect("the Proof2 expectation");
    assert_eq!(expected.identity.phase, ClosePhase::Proof2);
    assert_eq!(expected.deadline, Some(proof2_deadline));
    assert_eq!(expected.required, None);
    assert_eq!(expected.identity.token, Some(token.token));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // Genuine R4 sampling on the real Proof2 entry: watch, begin, commit
    // to Ready; the seen Proof2 path mints no token.
    let watch = core.operation_watch(&proof2_handle);
    assert!(watch.is_some(), "the genuine Proof2 is watchable");
    let began = ticket(core.begin_sample(proof2_handle, completion));
    assert!(matches!(core.lock().stage, Stage::Sampling(_)));
    let identity = match core.commit_sample(began, proved(true), completion) {
        ProofDecision::Ready(proof) => proof.into_identity(),
        other => panic!("expected Ready, got {other:?}"),
    };
    assert!(matches!(&core.lock().stage, Stage::Ready(stored) if *stored == identity));
    assert_eq!(core.lock().current_token, Some(token.token));
    // A stale reconstruction cannot re-sample the consumed record.
    assert!(matches!(
        core.begin_sample(
            OpHandle::malformed(
                expected.identity.epoch,
                expected.identity.op,
                ClosePhase::Proof2,
                Some(token.token)
            ),
            completion
        ),
        SampleStart::Dead
    ));

    // Core B: expiry ordering — NotDue before the fresh deadline, then a
    // gate refusal (CurrentRefusal) grants the one-shot quit exactly once.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = stamp_of(&core);
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let completion = now + Duration::from_millis(250);
    let (proof2_handle, _proof2_deadline) =
        match core.finish_write(&handle, WriteResult::Succeeded, completion) {
            WriteDecision::Proof2 { handle, deadline } => (handle, deadline),
            _ => panic!("expected genuine Proof2"),
        };
    let watch = core.operation_watch(&proof2_handle).expect("watch");
    let began = ticket(core.begin_sample(proof2_handle, completion));
    assert!(matches!(
        core.expire(watch, completion),
        ExpiryDecision::NotDue
    ));
    let mut consumed = 0;
    match core.commit_sample(began, ProofAssessment::CurrentRefusal, completion) {
        ProofDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the current refusal must grant quit, got {other:?}"),
    }
    assert_eq!(consumed, 1);
    assert!(core.lock().quit_requested);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // Core C: commit-time expiry precedes assessment; the late second
    // completion and the stale expiry are both Dead with no extra quit.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = stamp_of(&core);
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let completion = now + Duration::from_millis(250);
    let (proof2_handle, proof2_deadline) =
        match core.finish_write(&handle, WriteResult::Succeeded, completion) {
            WriteDecision::Proof2 { handle, deadline } => (handle, deadline),
            _ => panic!("expected genuine Proof2"),
        };
    let watch = core.operation_watch(&proof2_handle).expect("watch");
    let began = ticket(core.begin_sample(proof2_handle, completion));
    match core.commit_sample(began, proved(true), proof2_deadline) {
        ProofDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("commit-time expiry must grant quit, got {other:?}"),
    }
    assert_eq!(consumed, 2);
    assert!(core.lock().quit_requested);
    assert!(matches!(
        core.expire(watch, proof2_deadline),
        ExpiryDecision::Dead
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

/// Reads the real Persist slot's owner stamp.
fn stamp_of(core: &CloseCore) -> u64 {
    core.test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot")
}

#[test]
fn finish_write_unmarked_live_expectation_is_a_distinct_refusal_from_stale_completion_and_neither_mutates_newer_or_error_state(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reservation owns the slot");

    // Live matched expectation with the mark unset: the DISTINCT refusal.
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::NotAdmitted
    ));
    assert!(matches!(core.lock().stage, Stage::Persisting));
    assert_eq!(core.lock().write_admitted, None);
    assert!(core.lock().expected.is_some());
    assert!(!core.lock().quit_requested);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));

    // Precedence: a stale handle on the unmarked leaf is Dead, never the
    // distinct refusal — identity checks precede the mark consultation.
    let (epoch, num, _phase, tok) = handle.parts();
    assert!(matches!(
        core.finish_write(
            &OpHandle::malformed(epoch, num + 1, ClosePhase::Persisting, tok),
            WriteResult::Succeeded,
            now
        ),
        WriteDecision::Dead
    ));
    assert_eq!(core.lock().write_admitted, None);

    // A newer pipeline replaces the admitted job; the old completion is
    // Dead and neither the newer stage nor the latch changes.
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let _renewed = core.begin_pipeline().expect("pipeline replacement");
    let (_pipeline2, _handle2, _deadline2) = asked(core.begin_close_ask(BUDGET, now));
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Failed, now),
        WriteDecision::Dead
    ));
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(core.lock().write_admitted, None);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    assert!(!core.lock().quit_requested);

    // Terminal invalidation: stale completion Dead, no quit fabricated.
    core.invalidate_terminal();
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Dead
    ));
    assert!(!core.lock().quit_requested);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn caused_op_and_real_deadline_exhaustion_inside_continue_or_finish_grants_one_quit_once_with_retained_slot_and_stale_overflow_time_dead_before_arithmetic(
) {
    let now = Instant::now();
    let mut consumed = 0;

    // (a) OP EXHAUSTION BEFORE CONTINUE: the seed positions the limit so
    // the persist reservation's own op mint overflows inside the
    // validating transition; one causal grant, terminal, no slot taken.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    core.seed_counters(1, 1, u64::MAX);
    match CloseCore::continue_reserve(&core, token) {
        ContinueDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        _ => panic!("the caused op exhaustion must grant quit"),
    }
    assert_eq!(consumed, 1);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().current_token, None);
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    // No revival: the terminal core refuses the same continue, Dead.
    assert!(matches!(
        CloseCore::continue_reserve(&core, token),
        ContinueDecision::Dead
    ));
    assert_eq!(consumed, 1);

    // (b) OP EXHAUSTION BEFORE A VALID ADMITTED FINISH: the seed positions
    // the limit so the Proof2 issue's op mint overflows inside the
    // validating completion; the mark/expectation are cleared by that
    // transition and the physical slot stays owned until actual disposal.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let persist_op = core
        .lock()
        .expected
        .expect("the persist expectation")
        .identity
        .op;
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    core.seed_counters(1, 1, u64::MAX);
    match core.finish_write(&handle, WriteResult::Succeeded, now) {
        WriteDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        _ => panic!("the caused finish op exhaustion must grant quit"),
    }
    assert_eq!(consumed, 2);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(persist_op));
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Dead
    ));
    assert_eq!(consumed, 2);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // (c) DEADLINE EXHAUSTION ON A VALID ADMITTED FINISH: the boundary
    // instant is built OUTSIDE any leaf guard with EXACTLY sixty-four
    // bounded checked_add steps over descending second powers 2^63..=2^0
    // on a real owned Instant — no transmute, no synthetic state, no
    // unwrap, no sleep, no day loop, no platform-range assumption. The
    // +2s-None precondition FAILS the gate if not obtained (never a skip
    // or pass), and the causal quit fires exactly once.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let persist_op = core
        .lock()
        .expected
        .expect("the persist expectation")
        .identity
        .op;
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let mut boundary = Instant::now();
    for power in (0..64u32).rev() {
        if let Some(next) = boundary.checked_add(Duration::from_secs(1u64 << power)) {
            boundary = next;
        }
    }
    assert!(
        boundary.checked_add(PROOF2_BUDGET).is_none(),
        "the 64-step boundary construction must leave less headroom than the Proof2 budget"
    );
    match core.finish_write(&handle, WriteResult::Succeeded, boundary) {
        WriteDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        _ => panic!("the caused deadline exhaustion must grant quit"),
    }
    assert_eq!(consumed, 3);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(persist_op));
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, boundary),
        WriteDecision::Dead
    ));
    assert_eq!(consumed, 3);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // (d) SEPARATE NONTERMINAL STALE COMPLETION AT THE BOUNDARY TIME: on
    // its own still-live core, the cancelled OLD completion is Dead BEFORE
    // any deadline arithmetic while genuine newer work is untouched; the
    // old slot stays accounted Busy until actual disposal, and genuine
    // same-core liveness then succeeds through actual APIs.
    let core = CloseCore::ready_fixture();
    let (_pipeline, token) = genuine_notice(&core, now);
    let (old_reservation, old_handle) = reserved(CloseCore::continue_reserve(&core, token));
    let old_op = stamp_of(&core);
    assert!(matches!(
        core.begin_write(&old_handle),
        WriteAdmission::Admitted
    ));
    // Nonterminal replacement: matching-token cancel keeps the core open.
    assert!(core.cancel_notice(token));
    assert!(!core.lock().quit_requested);
    // Genuine newer work on the SAME still-live core through real APIs.
    let (newer, newer_token) = genuine_notice(&core, now);
    assert_eq!(newer, Pipeline { epoch: 2 });
    assert!(matches!(core.lock().stage, Stage::Notice));
    // The OLD completion at the boundary Instant is Dead BEFORE arithmetic.
    assert!(matches!(
        core.finish_write(&old_handle, WriteResult::Succeeded, boundary),
        WriteDecision::Dead
    ));
    // Newer authority and unrelated state are unchanged.
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert_eq!(core.lock().current_token, Some(newer_token.token));
    assert_eq!(core.lock().write_admitted, None);
    assert!(!core.lock().quit_requested);
    // The old guard stays held: the slot is accounted Busy against a new
    // submission until its ACTUAL drop.
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(old_op));
    assert!(matches!(
        CloseCore::continue_reserve(&core, newer_token),
        ContinueDecision::Busy
    ));
    drop(old_reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    // Genuine same-core continuation at ordinary supplied times.
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, newer_token));
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, now),
        WriteDecision::Proof2 { .. }
    ));
    assert!(matches!(core.lock().stage, Stage::Proof2));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn marked_persisting_reset_matrix_seven_raw_replacers_succeed_clearing_the_mark_while_reserve_persist_busy_and_settle_dead_preserve_it(
) {
    let now = Instant::now();

    // Seven raw successful replacers/clearers reset to Idle and clear the
    // mark from a genuinely marked entry; the persist slot stays owned
    // until the actual guard drop in every success case.
    let mut expected_stage_idle = 0;

    // (1) begin_pipeline succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, _token, _pipeline) = marked_entry(&core, now);
    assert!(core.begin_pipeline().is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(stamp_of(&core))
    );
    drop(reservation);

    // (2) raw issue succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, _token, pipeline) = marked_entry(&core, now);
    assert!(core
        .issue(&pipeline, ClosePhase::Proof1, Some(BUDGET), now)
        .is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    drop(reservation);

    // (3) reserve_main succeeds and resets under its own real slot.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, _token, pipeline) = marked_entry(&core, now);
    let (main_job, _main_handle, _main_deadline) =
        CloseCore::reserve_main(&core, &pipeline, BUDGET, now).expect("the main slot is free");
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    assert!(core.test_slot_stamp(SlotKind::Main).is_some());
    expected_stage_idle += 1;
    drop(main_job);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // (4) the raw reserved admission with the genuine handle succeeds and
    // resets — the raw plumbing behavior the policy completion refines.
    let core = CloseCore::ready_fixture();
    let (reservation, handle, _token, _pipeline) = marked_entry(&core, now);
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Persist, now),
        SettleOutcome::Current
    );
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(stamp_of(&core))
    );
    drop(reservation);

    // (5) cancel_notice with the retained token succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, token, _pipeline) = marked_entry(&core, now);
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    drop(reservation);

    // (6) invalidate of the current pipeline succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, _token, pipeline) = marked_entry(&core, now);
    assert!(core.invalidate(&pipeline));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    drop(reservation);

    // (7) close_terminally succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (reservation, _handle, _token, _pipeline) = marked_entry(&core, now);
    core.invalidate_terminal();
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    expected_stage_idle += 1;
    drop(reservation);
    assert_eq!(expected_stage_idle, 7);

    // Refused/Dead/no-op calls preserve the marked Persisting entry.
    // reserve_persist is Busy on its own occupied slot.
    let core = CloseCore::ready_fixture();
    let (reservation, handle, token, pipeline) = marked_entry(&core, now);
    let op = stamp_of(&core);
    assert_eq!(
        CloseCore::reserve_persist(&core, &pipeline).err(),
        Some(CloseRefusal::Busy)
    );
    // settle cannot match a reserved expectation: Dead, preserved.
    assert_eq!(core.settle(&handle, now), SettleOutcome::Dead);
    // mint_notice is idempotent and NOT a resetter.
    assert_eq!(core.mint_notice(&pipeline), Ok(token));
    // Wrong-kind reserved admission is Dead, preserved.
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, now),
        SettleOutcome::Dead
    );
    assert!(matches!(core.lock().stage, Stage::Persisting));
    assert_eq!(core.lock().write_admitted, Some(op));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(op));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn the_genuine_persisting_record_yields_no_wall_time_watch_and_keeps_its_slot_through_logical_settlement_until_actual_drop_with_guard_free_reentrancy(
) {
    struct ReentrantPayload {
        core: Arc<CloseCore>,
        stale: Pipeline,
        reentries: Arc<AtomicUsize>,
    }
    impl Drop for ReentrantPayload {
        fn drop(&mut self) {
            self.reentries.fetch_add(1, Ordering::SeqCst);
            // Reenters the actual core OUTSIDE every guard: the stale
            // pipeline invalidation is a scoped no-op and the real
            // retained slot is observable. This proves guard-free
            // destruction, reentrancy and slot retention only — never
            // production envelope pairing or backend persistence.
            assert!(!self.core.invalidate(&self.stale));
            assert!(self.core.test_slot_stamp(SlotKind::Persist).is_some());
        }
    }

    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    // A prior pipeline becomes genuinely stale once the close begins.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (_pipeline, ask_handle, ask_deadline) = asked(core.begin_close_ask(BUDGET, now));
    let ask_watch = core
        .operation_watch(&ask_handle)
        .expect("the ask yields a watch");
    let began = ticket(core.begin_sample(ask_handle, now));
    let token = notice_token(core.commit_sample(began, proved(false), now));
    let (reservation, handle) = reserved(CloseCore::continue_reserve(&core, token));
    let stamp = stamp_of(&core);

    // The genuine Persisting record yields NO wall-time watch, cannot be
    // addressed by the stale ask watch even past its own deadline, and its
    // raw observation reports that no deadline was issued.
    assert_eq!(core.operation_watch(&handle), None);
    assert!(matches!(
        core.expire(ask_watch, ask_deadline),
        ExpiryDecision::Dead
    ));
    assert_eq!(core.observe_deadline(&handle), Some(None));

    // Logical settlement keeps the physical slot: admit, finish
    // successfully, and the job remains owned until actual disposal.
    assert!(matches!(
        core.begin_write(&handle),
        WriteAdmission::Admitted
    ));
    let completion = now + Duration::from_millis(5);
    assert!(matches!(
        core.finish_write(&handle, WriteResult::Succeeded, completion),
        WriteDecision::Proof2 { .. }
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));

    // Guard-free owned payload destruction reenters the core between the
    // guards and observes the real retained slot.
    let reentries = Arc::new(AtomicUsize::new(0));
    let payload = ReentrantPayload {
        core: Arc::clone(&core),
        stale: prior,
        reentries: Arc::clone(&reentries),
    };
    drop(payload);
    assert_eq!(reentries.load(Ordering::SeqCst), 1);

    // Actual disposal alone releases the slot.
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}
