// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the R4 stamped proof sampling, commit,
//! expiry and Notice/seen-path policy (WI-944): every fixture drives
//! the actual [`CloseCore`] through the real policy entry points and
//! raw leaf plumbing with supplied monotonic instants, the existing
//! `seed_counters` API and actual owning guards — no fabricated stage,
//! mark or slot state, no sleeps and no shadow transition model. The
//! private leaf is only READ via `lock()`; tickets and proofs cannot
//! be manufactured outside `sampling`. Reserved Persisting/MainQueued
//! observer clauses and real Proof2 entry stay honestly deferred to
//! R5/R6 and are never exercised or claimed here.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::{AskOutcome, QuitGrant, Stage};
use super::{ExpiryDecision, ProofAssessment, ProofDecision, SampleStart, SampleTicket};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, NoticeToken, OpHandle, OpIdentity, Pipeline,
    SettleOutcome, SlotKind,
};

/// The one proof budget every fixture stamps.
const BUDGET: Duration = Duration::from_secs(2);

/// Unwraps an expected successful ask: the minted pipeline, the Proof1
/// operation handle and the exact once-stamped deadline.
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

/// Consumes the granted value outside every leaf guard: the owned
/// counter proves the move happened.
fn consume_quit(_grant: QuitGrant, counter: &mut u32) {
    *counter += 1;
}

/// Unwraps an expected unique ticket.
fn ticket(start: SampleStart) -> SampleTicket {
    match start {
        SampleStart::Ticket(began) => began,
        SampleStart::Quit(_) => panic!("unexpected quit grant"),
        SampleStart::Dead => panic!("unexpected dead begin"),
    }
}

/// The fully admitted, live, non-quitting Proved assessment with the
/// given seen flag: the common accepted shape.
fn proved(notice_seen: bool) -> ProofAssessment {
    ProofAssessment::Proved {
        admits: true,
        enabled: true,
        live: true,
        quitting: false,
        notice_seen,
    }
}

/// Asserts the decision grants the one-shot quit exactly once,
/// consuming the grant outside every guard.
fn granted_once(decision: ProofDecision, counter: &mut u32) {
    match decision {
        ProofDecision::Quit(grant) => consume_quit(grant, counter),
        other => panic!("expected the one-shot quit grant, got {other:?}"),
    }
}

#[test]
fn stale_and_duplicate_sampling_and_each_mismatched_identity_field_cannot_steal_a_ticket_or_mutate_the_current_proof1(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, genuine, deadline) = asked(core.begin_close_ask(BUDGET, now));

    // Each independently malformed identity field is Dead and preserves
    // the real ask state (row 1 stale/mismatch negatives).
    for parts in [
        (9, 1, ClosePhase::Proof1, None),
        (1, 9, ClosePhase::Proof1, None),
        (1, 1, ClosePhase::Proof2, None),
        (1, 1, ClosePhase::Proof1, Some(7)),
    ] {
        assert!(matches!(
            core.begin_sample(OpHandle::malformed(parts.0, parts.1, parts.2, parts.3), now),
            SampleStart::Dead
        ));
        assert!(matches!(core.lock().stage, Stage::Proof1));
        assert_eq!(core.observe_deadline(&genuine), Some(Some(deadline)));
    }

    // The genuine handle begins once and the sampling record is
    // exclusive: the expected operation is consumed.
    let began = ticket(core.begin_sample(genuine, now));
    assert!(matches!(core.lock().stage, Stage::Sampling(_)));
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);

    // A reconstructed duplicate of the consumed handle cannot steal the
    // ticket or mint another one.
    let duplicate = OpHandle::malformed(1, 1, ClosePhase::Proof1, None);
    assert!(matches!(
        core.begin_sample(duplicate, now),
        SampleStart::Dead
    ));
    assert!(matches!(core.lock().stage, Stage::Sampling(_)));

    // The unique ticket still commits: an accepted seen Proof1 advances
    // to Ready, consuming Sampling.
    let ready = match core.commit_sample(began, proved(true), now) {
        ProofDecision::Ready(proof) => proof.into_identity(),
        other => panic!("the accepted seen proof must advance to Ready, got {other:?}"),
    };
    assert_eq!(
        ready,
        OpIdentity {
            epoch: 1,
            op: 1,
            phase: ClosePhase::Proof1,
            token: None,
        }
    );
    assert!(matches!(core.lock().stage, Stage::Ready(_)));
    assert!(!core.lock().quit_requested);
}

#[test]
fn sampling_retains_the_original_deadline_and_expiry_during_unlocked_sampling_quits_once_then_a_late_commit_is_dead(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let deadline = now + BUDGET;
    let (_pipeline, handle, asked_deadline) = asked(core.begin_close_ask(BUDGET, now));
    assert_eq!(asked_deadline, deadline);

    // The watch derives from the genuine ask-time record; after the
    // begin, the consumed Sampling record yields the SAME watch data —
    // the original deadline is retained, never restamped.
    let watch = core
        .operation_watch(&handle)
        .expect("the in-flight proof record yields a watch");
    let began = ticket(core.begin_sample(handle, now));
    let during = core
        .operation_watch(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None))
        .expect("the sampling record still yields the watch");
    assert_eq!(during, watch);

    // Before the deadline the observer does nothing.
    assert!(matches!(core.expire(watch, now), ExpiryDecision::NotDue));
    assert!(matches!(core.lock().stage, Stage::Sampling(_)));
    assert!(!core.lock().quit_requested);

    // At the original deadline — during unlocked sampling — the timer
    // observer settles the current quit exactly once.
    let mut consumed = 0;
    match core.expire(watch, deadline) {
        ExpiryDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the due watch must grant once, got {other:?}"),
    }
    assert_eq!(consumed, 1);
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().quit_requested);

    // The late result is Dead: terminal, no mutation, no second grant.
    assert!(matches!(
        core.commit_sample(began, ProofAssessment::CurrentRefusal, deadline),
        ProofDecision::Dead
    ));
    assert_eq!(consumed, 1);
    assert!(core.invalidate_quit().is_none());
    assert!(matches!(
        core.begin_close_ask(BUDGET, deadline),
        AskOutcome::Dead
    ));
}

#[test]
fn commit_expiry_current_refusal_and_gate_refusals_each_grant_one_quit_then_every_later_attempt_is_dead(
) {
    let now = Instant::now();
    let deadline = now + BUDGET;
    let mut consumed = 0;

    // Commit-time expiry precedes assessment: even a Superseded
    // assessment grants the current quit at the original deadline.
    let expiry = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(expiry.begin_close_ask(BUDGET, now));
    let watch = expiry.operation_watch(&handle).expect("watch");
    let began = ticket(expiry.begin_sample(handle, now));
    granted_once(
        expiry.commit_sample(began, ProofAssessment::Superseded, deadline),
        &mut consumed,
    );
    assert_eq!(consumed, 1);
    assert!(matches!(
        expiry.expire(watch, deadline),
        ExpiryDecision::Dead
    ));
    assert!(expiry.invalidate_quit().is_none());

    // A current refusal grants once; every later attempt is Dead.
    let refusal = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(refusal.begin_close_ask(BUDGET, now));
    let began = ticket(refusal.begin_sample(handle, now));
    granted_once(
        refusal.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        &mut consumed,
    );
    assert_eq!(consumed, 2);
    assert!(refusal.lock().quit_requested);
    assert!(matches!(
        refusal.begin_close_ask(BUDGET, now),
        AskOutcome::Dead
    ));
    assert!(refusal.invalidate_quit().is_none());

    // Gate negatives grant once each: disabled, non-primary owner and
    // an external quitting fact — each exactly once, then terminal.
    for gate_facts in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let gate = CloseCore::ready_fixture();
        let (_pipeline, handle, _) = asked(gate.begin_close_ask(BUDGET, now));
        let began = ticket(gate.begin_sample(handle, now));
        let assessment = ProofAssessment::Proved {
            admits: true,
            enabled: gate_facts.0,
            live: gate_facts.1,
            quitting: gate_facts.2,
            notice_seen: false,
        };
        granted_once(gate.commit_sample(began, assessment, now), &mut consumed);
        assert!(gate.lock().quit_requested);
        assert!(matches!(gate.lock().stage, Stage::Idle));
        assert!(matches!(
            gate.begin_close_ask(BUDGET, now),
            AskOutcome::Dead
        ));
    }
    assert_eq!(consumed, 5);
}

#[test]
fn superseded_provenance_and_failed_paired_admission_consume_only_the_matched_work_without_quit_or_notice(
) {
    let now = Instant::now();

    // Unexpired Superseded provenance consumes the matched work to Idle
    // without quit or notice, and the pipeline stays genuinely usable.
    let superseded = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(superseded.begin_close_ask(BUDGET, now));
    let began = ticket(superseded.begin_sample(handle, now));
    assert!(matches!(
        superseded.commit_sample(began, ProofAssessment::Superseded, now),
        ProofDecision::Settled
    ));
    assert!(matches!(superseded.lock().stage, Stage::Idle));
    assert!(superseded.lock().expected.is_none());
    assert_eq!(superseded.lock().current_token, None);
    assert!(!superseded.lock().quit_requested);
    let (renewed, renewed_handle, _) = asked(superseded.begin_close_ask(BUDGET, now));
    assert_eq!(renewed, Pipeline { epoch: 2 });
    let began = ticket(superseded.begin_sample(renewed_handle, now));
    assert!(matches!(
        superseded.commit_sample(began, proved(true), now),
        ProofDecision::Ready(_)
    ));

    // A failed paired admission is the matched settlement BEFORE gate
    // negatives: no quit even with every gate negative.
    let failed = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(failed.begin_close_ask(BUDGET, now));
    let began = ticket(failed.begin_sample(handle, now));
    let assessment = ProofAssessment::Proved {
        admits: false,
        enabled: false,
        live: false,
        quitting: true,
        notice_seen: false,
    };
    assert!(matches!(
        failed.commit_sample(began, assessment, now),
        ProofDecision::Settled
    ));
    assert!(matches!(failed.lock().stage, Stage::Idle));
    assert!(!failed.lock().quit_requested);
    assert_eq!(failed.lock().current_token, None);
    assert!(matches!(
        failed.begin_close_ask(BUDGET, now),
        AskOutcome::Asked { .. }
    ));
}

#[test]
fn accepted_unseen_proof1_mints_one_token_enters_notice_and_notice_has_no_deadline_so_a_long_human_wait_expires_nothing(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let deadline = now + BUDGET;
    let (pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));
    let ask_watch = core.operation_watch(&handle).expect("watch from the ask");
    let began = ticket(core.begin_sample(handle, now));
    let token = match core.commit_sample(began, proved(false), now) {
        ProofDecision::Notice(token) => token,
        other => panic!("the accepted unseen proof must mint Notice, got {other:?}"),
    };

    // The minted token is the one retained idempotent current token.
    assert_eq!(core.mint_notice(&pipeline), Ok(token));
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);
    assert!(core.lock().write_admitted.is_none());

    // Notice never matches a watch and has no deadline: a long human
    // wait expires nothing and mutates nothing (row 8).
    assert_eq!(
        core.operation_watch(&OpHandle::malformed(1, 1, ClosePhase::Proof1, Some(1))),
        None
    );
    assert!(matches!(
        core.expire(ask_watch, deadline + Duration::from_secs(3600)),
        ExpiryDecision::Dead
    ));
    assert!(matches!(core.lock().stage, Stage::Notice));
    assert_eq!(core.mint_notice(&pipeline), Ok(token));
    assert!(!core.lock().quit_requested);
}

#[test]
fn accepted_seen_proof1_sets_ready_minting_no_notice_and_seen_paths_never_write_or_schedule_proof2()
{
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (_pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    let identity = match core.commit_sample(began, proved(true), now) {
        ProofDecision::Ready(proof) => proof.into_identity(),
        other => panic!("the accepted seen proof must advance to Ready, got {other:?}"),
    };

    // The consuming accessor exposes the accepted identity as data, and
    // Ready stores exactly that accepted identity.
    assert!(matches!(&core.lock().stage, Stage::Ready(stored) if *stored == identity));

    // Ready holds the accepted identity: no Notice mint, no write
    // mark, no Proof2 scheduling, no expected operation (row 23).
    assert_eq!(core.lock().current_token, None);
    assert!(core.lock().write_admitted.is_none());
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);

    // Nothing else matches or begins afterwards.
    assert_eq!(
        core.operation_watch(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None)),
        None
    );
    assert!(matches!(
        core.begin_sample(OpHandle::malformed(1, 1, ClosePhase::Proof1, None), now),
        SampleStart::Dead
    ));
    let _ = identity;
}

#[test]
fn cancel_invalidate_and_fresh_pipeline_during_sampling_or_notice_reset_to_idle_and_make_the_late_commit_dead(
) {
    let now = Instant::now();

    // Matching invalidation during Sampling resets to Idle; the late
    // commit and the late expiry are Dead without quit (row 5 side).
    let invalidate = CloseCore::ready_fixture();
    let (pipeline, handle, watch_deadline) = asked(invalidate.begin_close_ask(BUDGET, now));
    let watch = invalidate.operation_watch(&handle).expect("watch");
    let began = ticket(invalidate.begin_sample(handle, now));
    assert!(invalidate.invalidate(&pipeline));
    assert!(matches!(invalidate.lock().stage, Stage::Idle));
    assert!(matches!(
        invalidate.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(matches!(
        invalidate.expire(watch, watch_deadline),
        ExpiryDecision::Dead
    ));
    assert!(!invalidate.lock().quit_requested);

    // Genuine liveness after nonterminal invalidation: a fresh real
    // ask→sample→commit succeeds on the same core, leaving unrelated
    // state clean (no retained slots, mark or quit latch).
    let (renewed_pipeline, renewed_handle, _) = asked(invalidate.begin_close_ask(BUDGET, now));
    assert_eq!(renewed_pipeline, Pipeline { epoch: 2 });
    let renewed_ticket = ticket(invalidate.begin_sample(renewed_handle, now));
    assert!(matches!(
        invalidate.commit_sample(renewed_ticket, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert!(matches!(invalidate.lock().stage, Stage::Ready(_)));
    assert_eq!(invalidate.lock().write_admitted, None);
    assert!(!invalidate.lock().quit_requested);
    assert_eq!(invalidate.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(invalidate.test_slot_stamp(SlotKind::Main), None);

    // A malformed zero token cancels nothing and preserves Sampling.
    let malformed = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(malformed.begin_close_ask(BUDGET, now));
    let began = ticket(malformed.begin_sample(handle, now));
    assert!(!malformed.cancel_notice(NoticeToken::malformed(0)));
    assert!(matches!(malformed.lock().stage, Stage::Sampling(_)));
    assert!(matches!(
        malformed.commit_sample(began, ProofAssessment::Superseded, now),
        ProofDecision::Settled
    ));

    // A matching Cancel at Notice kills the pipeline to Idle; the late
    // raw settle of the consumed proof is Dead (row 5 Notice-side).
    let notice = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(notice.begin_close_ask(BUDGET, now));
    let began = ticket(notice.begin_sample(handle, now));
    let token = match notice.commit_sample(began, proved(false), now) {
        ProofDecision::Notice(token) => token,
        other => panic!("unexpected {other:?}"),
    };
    assert!(notice.cancel_notice(token));
    assert!(matches!(notice.lock().stage, Stage::Idle));
    assert_eq!(notice.lock().current_token, None);
    let forged = OpHandle::malformed(1, 1, ClosePhase::Proof1, Some(1));
    assert_eq!(notice.settle(&forged, now), SettleOutcome::Dead);
    assert!(matches!(notice.lock().stage, Stage::Idle));

    // Genuine liveness after the Notice cancellation: the same core
    // runs a fresh real ask→sample→commit to Ready with unrelated
    // state unchanged.
    let (renewed_pipeline, renewed_handle, _) = asked(notice.begin_close_ask(BUDGET, now));
    assert_eq!(renewed_pipeline, Pipeline { epoch: 2 });
    let renewed_ticket = ticket(notice.begin_sample(renewed_handle, now));
    assert!(matches!(
        notice.commit_sample(renewed_ticket, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert!(matches!(notice.lock().stage, Stage::Ready(_)));
    assert_eq!(notice.lock().write_admitted, None);
    assert!(!notice.lock().quit_requested);
    assert_eq!(notice.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(notice.test_slot_stamp(SlotKind::Main), None);

    // A fresh pipeline during Sampling resets to Idle; the late commit
    // is Dead; a genuine new ask still works.
    let fresh = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(fresh.begin_close_ask(BUDGET, now));
    let began = ticket(fresh.begin_sample(handle, now));
    assert!(fresh.begin_pipeline().is_ok());
    assert!(matches!(fresh.lock().stage, Stage::Idle));
    assert!(matches!(
        fresh.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(!fresh.lock().quit_requested);

    // Genuine liveness after pipeline replacement: the fresh ask grows
    // into a full real ask→sample→commit on the same core. The old
    // plain-Asked assertion is kept explicitly before the unwrap.
    let asked_outcome = fresh.begin_close_ask(BUDGET, now);
    assert!(matches!(asked_outcome, AskOutcome::Asked { .. }));
    let (renewed_pipeline, renewed_handle, renewed_deadline) = asked(asked_outcome);
    assert_eq!(renewed_pipeline, Pipeline { epoch: 3 });
    assert_eq!(renewed_deadline, now + BUDGET);
    let renewed_ticket = ticket(fresh.begin_sample(renewed_handle, now));
    assert!(matches!(
        fresh.commit_sample(renewed_ticket, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert!(matches!(fresh.lock().stage, Stage::Ready(_)));
    assert_eq!(fresh.lock().write_admitted, None);
    assert!(!fresh.lock().quit_requested);
    assert_eq!(fresh.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(fresh.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn successful_raw_replacers_and_clearers_reset_sampling_notice_and_ready_while_slots_and_quit_latch_survive(
) {
    let now = Instant::now();

    // begin_pipeline succeeds from Sampling and resets to Idle.
    let begin = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(begin.begin_close_ask(BUDGET, now));
    let began = ticket(begin.begin_sample(handle, now));
    assert!(begin.begin_pipeline().is_ok());
    assert!(matches!(begin.lock().stage, Stage::Idle));
    assert!(matches!(
        begin.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));

    // issue succeeds from Sampling, resets to Idle, and its own later
    // Current settlement exercises the Idle reset — not a fake success
    // from the original stage.
    let issue = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(issue.begin_close_ask(BUDGET, now));
    let began = ticket(issue.begin_sample(handle, now));
    let issued = core_issue(&issue, &pipeline, now);
    assert!(matches!(issue.lock().stage, Stage::Idle));
    assert!(matches!(
        issue.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert_eq!(issue.settle(&issued, now), SettleOutcome::Current);
    assert!(matches!(issue.lock().stage, Stage::Idle));

    // cancel_notice succeeds only where a genuine current token exists
    // (from Notice here) and resets to Idle.
    let cancel = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(cancel.begin_close_ask(BUDGET, now));
    let began = ticket(cancel.begin_sample(handle, now));
    let token = match cancel.commit_sample(began, proved(false), now) {
        ProofDecision::Notice(token) => token,
        other => panic!("unexpected {other:?}"),
    };
    assert!(cancel.cancel_notice(token));
    assert!(matches!(cancel.lock().stage, Stage::Idle));
    assert_eq!(cancel.lock().current_token, None);

    // reserve_persist succeeds from a fresh Notice and resets to Idle
    // while the real slot stays occupied until the guard drops.
    let reserve = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(reserve.begin_close_ask(BUDGET, now));
    let began = ticket(reserve.begin_sample(handle, now));
    assert!(matches!(
        reserve.commit_sample(began, proved(false), now),
        ProofDecision::Notice(_)
    ));
    let (job, _persist_handle) =
        CloseCore::reserve_persist(&reserve, &pipeline).expect("the persist slot is free");
    assert!(matches!(reserve.lock().stage, Stage::Idle));
    let stamp = core_persist_stamp(&reserve);
    drop(job);
    assert_eq!(reserve.test_slot_stamp(SlotKind::Persist), None);
    let _ = stamp;

    // reserve_main succeeds from Ready and resets to Idle under its own
    // real slot.
    let main = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(main.begin_close_ask(BUDGET, now));
    let began = ticket(main.begin_sample(handle, now));
    assert!(matches!(
        main.commit_sample(began, proved(true), now),
        ProofDecision::Ready(_)
    ));
    let (job, _main_handle, _main_deadline) =
        CloseCore::reserve_main(&main, &pipeline, BUDGET, now).expect("the main slot is free");
    assert!(matches!(main.lock().stage, Stage::Idle));
    let main_stamp = main.test_slot_stamp(SlotKind::Main);
    assert!(main_stamp.is_some());
    drop(job);
    assert_eq!(main.test_slot_stamp(SlotKind::Main), None);

    // invalidate succeeds from Ready and resets to Idle.
    let invalidate = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(invalidate.begin_close_ask(BUDGET, now));
    let began = ticket(invalidate.begin_sample(handle, now));
    assert!(matches!(
        invalidate.commit_sample(began, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert!(invalidate.invalidate(&pipeline));
    assert!(matches!(invalidate.lock().stage, Stage::Idle));

    // close_terminally clears Sampling; the late commit is Dead.
    let terminal = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(terminal.begin_close_ask(BUDGET, now));
    let began = ticket(terminal.begin_sample(handle, now));
    terminal.invalidate_terminal();
    assert!(matches!(terminal.lock().stage, Stage::Idle));
    assert!(matches!(
        terminal.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(!terminal.lock().quit_requested);

    // Raw settle and admit_reserved find no expected op in Notice and
    // are Dead that PRESERVE the stage — no fake successful reset.
    let preserve = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(preserve.begin_close_ask(BUDGET, now));
    let began = ticket(preserve.begin_sample(handle, now));
    assert!(matches!(
        preserve.commit_sample(began, proved(false), now),
        ProofDecision::Notice(_)
    ));
    let forged = OpHandle::malformed(1, 1, ClosePhase::Proof1, Some(1));
    assert_eq!(preserve.settle(&forged, now), SettleOutcome::Dead);
    assert_eq!(
        preserve.admit_reserved(&forged, SlotKind::Persist, now),
        SettleOutcome::Dead
    );
    assert!(matches!(preserve.lock().stage, Stage::Notice));
    assert_eq!(preserve.lock().current_token, Some(1));

    // A real occupied slot and the quit latch survive unrelated resets:
    // the prior job keeps its slot while Notice is reset by a
    // successful replacer, the explicit event grants the latch once,
    // and no reset ever clears quit_requested or the occupancy.
    let held = CloseCore::ready_fixture();
    let prior = core_begin(&held);
    let (job, _prior_handle) =
        CloseCore::reserve_persist(&held, &prior).expect("the persist slot is free");
    let held_stamp = core_persist_stamp(&held);
    let (pipeline, handle, _) = asked(held.begin_close_ask(BUDGET, now));
    let began = ticket(held.begin_sample(handle, now));
    assert!(matches!(
        held.commit_sample(began, proved(false), now),
        ProofDecision::Notice(_)
    ));
    assert!(held.invalidate(&pipeline));
    assert_eq!(held.test_slot_stamp(SlotKind::Persist), Some(held_stamp));
    let grant = held.invalidate_quit().expect("grants once");
    consume_quit(grant, &mut 0);
    assert!(held.lock().quit_requested);
    assert_eq!(held.test_slot_stamp(SlotKind::Persist), Some(held_stamp));
    assert!(matches!(
        held.begin_close_ask(BUDGET, now),
        AskOutcome::Dead
    ));
    drop(job);
    assert_eq!(held.test_slot_stamp(SlotKind::Persist), None);
}

/// Issues one raw Proof1 operation through the actual raw plumbing.
fn core_issue(core: &CloseCore, pipeline: &Pipeline, now: Instant) -> OpHandle {
    core.issue(pipeline, ClosePhase::Proof1, Some(BUDGET), now)
        .expect("the raw issue succeeds")
}

/// Begins one raw pipeline through the actual raw plumbing.
fn core_begin(core: &CloseCore) -> Pipeline {
    core.begin_pipeline().expect("the raw pipeline begins")
}

/// Reads the real Persist slot's owner stamp.
fn core_persist_stamp(core: &CloseCore) -> u64 {
    core.test_slot_stamp(SlotKind::Persist)
        .expect("the reserve owns the slot")
}
#[test]
fn token_exhaustion_caused_inside_the_accepted_proof1_mint_grants_quit_once_inside_that_validating_transition(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // Seed the checked exhaustion through the existing test API BEFORE
    // entering the ask/sample/commit transition.
    core.seed_counters(0, u32::MAX, 0);
    let (_pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));
    assert_eq!(handle.parts(), (1, 1, ClosePhase::Proof1, None));
    let began = ticket(core.begin_sample(handle, now));

    let mut consumed = 0;
    granted_once(core.commit_sample(began, proved(false), now), &mut consumed);
    assert_eq!(consumed, 1);
    assert!(core.lock().quit_requested);
    assert!(matches!(core.lock().stage, Stage::Idle));

    // The one-shot latch: every later ask or event has no authority.
    assert!(matches!(
        core.begin_close_ask(BUDGET, now),
        AskOutcome::Dead
    ));
    assert!(core.invalidate_quit().is_none());
    assert_eq!(consumed, 1);
}

#[test]
fn reentrant_invalidation_between_guard_free_samples_makes_the_commit_dead_and_a_fresh_pipeline_stays_usable(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let (pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));

    // The sampling position is guard-free: real reentrant invalidation
    // commits between begin_sample and commit_sample and wins.
    let began = ticket(core.begin_sample(handle, now));
    assert!(core.invalidate(&pipeline));
    assert!(matches!(
        core.commit_sample(began, proved(false), now),
        ProofDecision::Dead
    ));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(!core.lock().quit_requested);
    assert!(core.lock().expected.is_none());

    // The genuine new pipeline stays fully usable afterwards.
    let (renewed, renewed_handle, _) = asked(core.begin_close_ask(BUDGET, now));
    assert_eq!(renewed, Pipeline { epoch: 2 });
    let began = ticket(core.begin_sample(renewed_handle, now));
    assert!(matches!(
        core.commit_sample(began, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert!(matches!(core.lock().stage, Stage::Ready(_)));
}

#[test]
fn terminal_invalidation_during_sampling_mutates_nothing_and_a_stale_commit_after_another_pipelines_exhaustion_maps_no_closed_to_quit(
) {
    let now = Instant::now();

    // Terminal invalidation between the guards: the late refusal commit
    // is Dead, mutates nothing, and mints no quit grant — a raw
    // terminal close is not quit authority.
    let terminal = CloseCore::ready_fixture();
    let (_pipeline, handle, _) = asked(terminal.begin_close_ask(BUDGET, now));
    let began = ticket(terminal.begin_sample(handle, now));
    terminal.invalidate_terminal();
    assert!(matches!(terminal.lock().stage, Stage::Idle));
    assert!(matches!(
        terminal.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(!terminal.lock().quit_requested);
    assert!(terminal.lock().expected.is_none());

    // Row 22: a stale sampled completion after ANOTHER pipeline's caused
    // exhaustion answers Dead; raw Closed never maps to a quit grant.
    let exhausted = CloseCore::ready_fixture();
    exhausted.seed_counters(u64::MAX - 1, 0, 0);
    let (_pipeline_a, handle_a, watch_deadline) = asked(exhausted.begin_close_ask(BUDGET, now));
    let watch = exhausted.operation_watch(&handle_a).expect("watch");
    let began = ticket(exhausted.begin_sample(handle_a, now));
    assert_eq!(exhausted.begin_pipeline(), Err(CloseRefusal::Closed));
    assert!(!exhausted.lock().quit_requested);
    assert!(matches!(
        exhausted.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(!exhausted.lock().quit_requested);
    assert!(matches!(
        exhausted.expire(watch, watch_deadline),
        ExpiryDecision::Dead
    ));
    assert_eq!(exhausted.begin_pipeline(), Err(CloseRefusal::Closed));
    assert!(!exhausted.lock().quit_requested);
}

#[test]
fn raw_issued_operations_without_a_policy_ask_are_never_policy_state_and_cannot_be_sampled_or_expired(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let pipeline = core_begin(&core);
    let raw = core_issue(&core, &pipeline, now);
    assert_eq!(raw.parts(), (1, 1, ClosePhase::Proof1, None));
    assert!(matches!(core.lock().stage, Stage::Idle));

    // The raw-issued op stays raw plumbing: observable by raw
    // predicates but never policy state.
    assert_eq!(core.observe_deadline(&raw), Some(Some(now + BUDGET)));
    assert_eq!(core.operation_watch(&raw), None);
    assert!(matches!(core.begin_sample(raw, now), SampleStart::Dead));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(
        core.observe_deadline(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None)),
        Some(Some(now + BUDGET))
    );

    // In contrast, the real policy ask is watchable and sampleable.
    let (_policy_pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));
    assert!(core.operation_watch(&handle).is_some());
    assert!(matches!(
        core.begin_sample(handle, now),
        SampleStart::Ticket(_)
    ));
}

#[test]
fn guard_free_owned_payload_drop_allows_reentrant_core_access_and_preserves_occupied_jobs() {
    struct Payload {
        core: Arc<CloseCore>,
        stale: Pipeline,
        reentries: Arc<AtomicUsize>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            self.reentries.fetch_add(1, Ordering::SeqCst);
            // Reenters the actual core outside every guard: a stale
            // invalidation is a scoped no-op and the real retained slot
            // is observable. This proves guard-free destruction,
            // reentrancy and slot retention only — never production
            // envelope pairing or backend permit classification.
            assert!(!self.core.invalidate(&self.stale));
            assert!(self.core.test_slot_stamp(SlotKind::Persist).is_some());
        }
    }

    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let prior = core_begin(&core);
    let (job, _prior_handle) =
        CloseCore::reserve_persist(&core, &prior).expect("the persist slot is free");
    let stamp = core_persist_stamp(&core);

    let (_pipeline, handle, _) = asked(core.begin_close_ask(BUDGET, now));
    let reentries = Arc::new(AtomicUsize::new(0));
    let payload = Payload {
        core: Arc::clone(&core),
        stale: prior,
        reentries: Arc::clone(&reentries),
    };
    let began = ticket(core.begin_sample(handle, now));

    // Guard-free destruction between the guards reenters the core.
    drop(payload);
    assert_eq!(reentries.load(Ordering::SeqCst), 1);

    // The sampling session completes and the occupied job keeps its
    // physical slot until its actual guard drops.
    assert!(matches!(
        core.commit_sample(began, proved(true), now),
        ProofDecision::Ready(_)
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn current_token_drift_before_or_during_sampling_rejects_watch_sample_commit_and_expiry_without_quit(
) {
    let now = Instant::now();
    let deadline = now + BUDGET;

    // Drift BEFORE sampling: the watch derives from the genuine
    // ask-time record BEFORE the raw mint perturbation; afterwards the
    // drifted token makes the old work dead even at its deadline.
    let before = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(before.begin_close_ask(BUDGET, now));
    let watch = before.operation_watch(&handle).expect("watch before drift");
    let minted = before.mint_notice(&pipeline).expect("raw mint");
    assert!(matches!(before.lock().stage, Stage::Proof1));
    assert_eq!(before.operation_watch(&handle), None);
    assert!(matches!(
        before.begin_sample(handle, now),
        SampleStart::Dead
    ));
    assert!(before.lock().expected.is_some());
    assert_eq!(
        before.observe_deadline(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None)),
        Some(Some(deadline))
    );
    assert!(matches!(
        before.expire(watch, deadline),
        ExpiryDecision::Dead
    ));
    assert!(!before.lock().quit_requested);
    assert_eq!(before.mint_notice(&pipeline), Ok(minted));

    // A later genuine fresh ask still succeeds: begin_pipeline resets
    // the drifted token.
    let (renewed, renewed_handle, _) = asked(before.begin_close_ask(BUDGET, now));
    assert_eq!(renewed, Pipeline { epoch: 2 });
    assert!(matches!(
        before.begin_sample(renewed_handle, now),
        SampleStart::Ticket(_)
    ));

    // Drift DURING sampling: the watch derives before handle
    // consumption; the raw mint then stales the ticket, and every dead
    // attempt leaves the real sampling record untouched.
    let during = CloseCore::ready_fixture();
    let (pipeline, handle, _) = asked(during.begin_close_ask(BUDGET, now));
    let watch = during
        .operation_watch(&handle)
        .expect("watch before sampling");
    let began = ticket(during.begin_sample(handle, now));
    let during_watch = during
        .operation_watch(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None))
        .expect("the sampling record yields the same watch");
    assert_eq!(during_watch, watch);
    let minted = during.mint_notice(&pipeline).expect("raw mint");
    assert_eq!(
        during.operation_watch(&OpHandle::malformed(1, 1, ClosePhase::Proof1, None)),
        None
    );
    assert!(matches!(
        during.commit_sample(began, ProofAssessment::CurrentRefusal, now),
        ProofDecision::Dead
    ));
    assert!(matches!(
        during.expire(watch, deadline),
        ExpiryDecision::Dead
    ));
    assert!(!during.lock().quit_requested);
    assert!(matches!(during.lock().stage, Stage::Sampling(_)));
    assert!(during.lock().expected.is_none());
    assert_eq!(during.mint_notice(&pipeline), Ok(minted));

    // A later genuine fresh ask still succeeds.
    let (renewed, _renewed_handle, _) = asked(during.begin_close_ask(BUDGET, now));
    assert_eq!(renewed, Pipeline { epoch: 2 });
}
