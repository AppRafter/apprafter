// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the R6 main admission and final hide
//! policy (WI-946): every fixture drives the actual [`CloseCore`] through
//! the real policy entry points and raw leaf plumbing with supplied
//! monotonic instants, the existing seed/test APIs and actual owning
//! guards — no fabricated stage, mark, slot or instant state, no sleeps,
//! no shadow transition model. The private leaf is only READ via `lock()`
//! (plus `write_admitted`/`quit_requested`/`terminal` field reads);
//! reservations, tickets, proofs and watches come only from real entries.
//! Positive proofs come only from real accepted `commit_sample` calls;
//! `Busy` hands back the one unique proof; `from_identity` rewraps appear
//! only in explicitly malformed/stale negative rows. Watches are never
//! fabricated: each watch — including every stale one — is derived by a
//! real `operation_watch` call BEFORE its record is superseded, and watch
//! data is read only through `parts()` (sibling field privacy). Owned
//! fake payloads prove guard-free destruction/reentrancy/slot retention
//! only — never production envelope pairing or native hide/focus/exit.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::{AskOutcome, QuitGrant, Stage};
use super::{HideQueueDecision, MainDecision, MainSamples, MAIN_BUDGET};
use crate::tray::close_core::policy::persist::{
    ContinueDecision, WriteAdmission, WriteDecision, WriteResult,
};
use crate::tray::close_core::policy::sampling::{
    ExpiryDecision, ProofAssessment, ProofDecision, ReadyProof, SampleStart, SampleTicket,
};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, MainReservation, NoticeToken, OpHandle, OpIdentity,
    PersistReservation, Pipeline, SettleOutcome, SlotKind,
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

/// Unwraps an expected same-token Notice decision.
fn notice_token(decision: ProofDecision) -> NoticeToken {
    match decision {
        ProofDecision::Notice(token) => token,
        other => panic!("expected Notice, got {other:?}"),
    }
}

/// Unwraps an expected Continue reservation. `ContinueDecision` carries
/// no `Debug`, so failures name the outcome without formatting it.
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

/// Unwraps an expected genuine main reservation. `HideQueueDecision`
/// carries no `Debug`, so failures name the outcome without formatting it.
fn queued(decision: HideQueueDecision) -> (MainReservation, OpHandle, Instant) {
    match decision {
        HideQueueDecision::Queued {
            reservation,
            handle,
            deadline,
        } => (reservation, handle, deadline),
        HideQueueDecision::Busy(_) => panic!("unexpected Busy with a returned proof"),
        HideQueueDecision::Dead => panic!("unexpected dead queue"),
        HideQueueDecision::Quit(_) => panic!("unexpected quit grant"),
    }
}

/// Unwraps an expected Busy decision with the sole returned proof.
fn busy_proof(decision: HideQueueDecision) -> ReadyProof {
    match decision {
        HideQueueDecision::Busy(proof) => proof,
        HideQueueDecision::Queued { .. } => panic!("unexpected genuine reservation"),
        HideQueueDecision::Dead => panic!("unexpected dead queue"),
        HideQueueDecision::Quit(_) => panic!("unexpected quit grant"),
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

/// Pending samples with explicit gate negatives.
fn pending_samples_with(enabled: bool, live: bool, quitting: bool) -> MainSamples {
    MainSamples {
        admits: true,
        enabled,
        live,
        quitting,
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

/// Drives one genuine ask→sample→commit(unseen) progression to Notice and
/// returns the minted pipeline and retained token — no manufactured state.
fn genuine_notice(core: &CloseCore, now: Instant) -> (Pipeline, NoticeToken) {
    let (pipeline, handle, _deadline) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    let token = notice_token(core.commit_sample(began, proved(false), now));
    (pipeline, token)
}

/// Drives one genuine seen-Proof1 ask→sample→commit progression to Ready
/// on a fresh pipeline and returns the pipeline and the accepted proof —
/// the cheapest genuine authority for `queue_hide`.
fn genuine_ready(core: &CloseCore, now: Instant) -> (Pipeline, ReadyProof) {
    let (pipeline, handle, _deadline) = asked(core.begin_close_ask(BUDGET, now));
    let began = ticket(core.begin_sample(handle, now));
    match core.commit_sample(began, proved(true), now) {
        ProofDecision::Ready(proof) => (pipeline, proof),
        other => panic!("expected Ready, got {other:?}"),
    }
}

/// Drives one genuine persisted Proof2 to Ready on the retained-token
/// path: Notice → Continue reservation → admitted write → successful
/// completion → fresh Proof2 → sample → commit. The persist job's
/// reservation is dropped inside (its slot releases; the main slot is
/// untouched), leaving the retained token as the identity's authority.
fn persisted_ready(core: &Arc<CloseCore>, now: Instant) -> (ReadyProof, NoticeToken) {
    let (_pipeline, token) = genuine_notice(core, now);
    let (reservation, handle) = reserved(CloseCore::continue_reserve(core, token));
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
fn genuine_ready_seen_proof1_and_persisted_proof2_ready_each_reserve_the_real_main_slot_with_full_identity_and_exact_fresh_two_second_budget(
) {
    let now = Instant::now();

    // Core A: the seen Proof1 path (no token) reserves the real main slot
    // with the exact fresh two-second budget and full identity.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    assert!(matches!(&core.lock().stage, Stage::Ready(_)));
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert_eq!(deadline, now + MAIN_BUDGET);
    assert_eq!(core.observe_deadline(&handle), Some(Some(deadline)));
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    let expected = core.lock().expected.expect("the main expectation");
    assert_eq!(expected.identity.phase, ClosePhase::MainQueued);
    assert_eq!(expected.required, Some(SlotKind::Main));
    assert_eq!(expected.deadline, Some(deadline));
    let (epoch, op, phase, token) = handle.parts();
    assert_eq!((epoch, phase, token), (1, ClosePhase::MainQueued, None));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(op));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    assert!(!core.lock().quit_requested);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // Core B: the full persist path reaches Ready carrying the retained
    // token; the queued main job copies it and stamps the fresh budget
    // from the supplied instant (op 4: Proof1, Persisting, Proof2, Main).
    let core = Arc::new(CloseCore::ready_fixture());
    let (proof, token) = persisted_ready(&core, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert_eq!(deadline, now + MAIN_BUDGET);
    let expected = core.lock().expected.expect("the main expectation");
    assert_eq!(expected.identity.phase, ClosePhase::MainQueued);
    assert_eq!(expected.identity.token, Some(token.token));
    assert_eq!(expected.required, Some(SlotKind::Main));
    let (epoch, op, phase, tok) = handle.parts();
    assert_eq!(
        (epoch, op, phase, tok),
        (1, 4, ClosePhase::MainQueued, Some(token.token))
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(op));
    assert!(!core.lock().quit_requested);
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn queue_hide_ungated_raw_states_wrong_stage_every_mismatched_field_bad_tokens_cancel_newer_pipeline_and_terminal_are_dead_preserving_full_snapshots(
) {
    let now = Instant::now();

    // Raw reserve_main from raw plumbing leaves Stage::Idle and never
    // becomes proof acceptance: the Ready proof still answers Dead and
    // the full snapshot is unchanged.
    let raw = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&raw, now);
    let (raw_job, _raw_handle, _raw_deadline) =
        CloseCore::reserve_main(&raw, &pipeline, BUDGET, now).expect("the raw slot is free");
    assert!(matches!(raw.lock().stage, Stage::Idle));
    assert!(matches!(
        CloseCore::queue_hide(&raw, proof, now),
        HideQueueDecision::Dead
    ));
    assert!(matches!(raw.lock().stage, Stage::Idle));
    assert!(!raw.lock().quit_requested);
    assert!(raw.test_slot_stamp(SlotKind::Main).is_some());
    drop(raw_job);
    assert_eq!(raw.test_slot_stamp(SlotKind::Main), None);

    // Raw mint drift (token None → Some) kills the Ready proof; the Ready
    // record itself stays untouched and no slot is taken.
    let drift = CloseCore::ready_fixture();
    let (drift_pipeline, proof) = genuine_ready(&drift, now);
    let minted = drift.mint_notice(&drift_pipeline).expect("raw mint");
    assert!(matches!(&drift.lock().stage, Stage::Ready(_)));
    assert!(matches!(
        CloseCore::queue_hide(&drift, proof, now),
        HideQueueDecision::Dead
    ));
    assert!(matches!(&drift.lock().stage, Stage::Ready(_)));
    assert_eq!(drift.lock().current_token, Some(minted.token));
    assert_eq!(drift.test_slot_stamp(SlotKind::Main), None);
    assert!(!drift.lock().quit_requested);
    // Every rewrapped mismatched identity field (explicitly malformed
    // negatives only) is Dead with a full unchanged snapshot.
    let fields = CloseCore::ready_fixture();
    let (_pipeline, genuine) = genuine_ready(&fields, now);
    let stored = genuine.into_identity();
    for wrong in [
        OpIdentity {
            epoch: stored.epoch.wrapping_add(1),
            ..stored
        },
        OpIdentity {
            op: stored.op.wrapping_add(1),
            ..stored
        },
        OpIdentity {
            phase: ClosePhase::Proof2,
            ..stored
        },
        OpIdentity {
            token: Some(0),
            ..stored
        },
        OpIdentity {
            token: Some(9),
            ..stored
        },
    ] {
        assert!(matches!(
            CloseCore::queue_hide(&fields, ReadyProof::from_identity(wrong), now),
            HideQueueDecision::Dead
        ));
        assert!(matches!(&fields.lock().stage, Stage::Ready(actual) if *actual == stored));
        assert!(fields.lock().expected.is_none());
        assert_eq!(fields.test_slot_stamp(SlotKind::Main), None);
        assert!(!fields.lock().quit_requested);
    }

    // A cancelled token path (matching-token cancel) leaves Idle; the
    // proof is Dead and nothing is granted.
    let cancelled = Arc::new(CloseCore::ready_fixture());
    let (proof, token) = persisted_ready(&cancelled, now);
    assert!(cancelled.cancel_notice(token));
    assert!(matches!(cancelled.lock().stage, Stage::Idle));
    assert!(matches!(
        CloseCore::queue_hide(&cancelled, proof, now),
        HideQueueDecision::Dead
    ));
    assert!(matches!(cancelled.lock().stage, Stage::Idle));
    assert!(!cancelled.lock().quit_requested);
    assert_eq!(cancelled.test_slot_stamp(SlotKind::Main), None);

    // A newer genuine pipeline supersedes the old proof: the old proof is
    // Dead while the new proof genuinely queues.
    let newer = CloseCore::ready_fixture();
    let (_old, old_proof) = genuine_ready(&newer, now);
    assert!(newer.begin_pipeline().is_ok());
    assert!(matches!(newer.lock().stage, Stage::Idle));
    let (_new_pipeline, new_proof) = genuine_ready(&newer, now);
    assert!(matches!(
        CloseCore::queue_hide(&newer, old_proof, now),
        HideQueueDecision::Dead
    ));
    assert!(matches!(&newer.lock().stage, Stage::Ready(_)));
    let (new_reservation, _new_handle, _new_deadline) =
        queued(CloseCore::queue_hide(&newer, new_proof, now));
    assert!(matches!(newer.lock().stage, Stage::MainQueued));
    assert!(newer.test_slot_stamp(SlotKind::Main).is_some());
    drop(new_reservation);
    assert_eq!(newer.test_slot_stamp(SlotKind::Main), None);

    // Terminal: Dead with NO grant fabricated.
    let terminal = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&terminal, now);
    terminal.invalidate_terminal();
    assert!(matches!(
        CloseCore::queue_hide(&terminal, proof, now),
        HideQueueDecision::Dead
    ));
    assert!(terminal.lock().terminal);
    assert!(!terminal.lock().quit_requested);
    assert_eq!(terminal.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn busy_old_main_guard_retains_current_ready_authority_returns_the_proof_and_retries_only_after_the_actual_drop_without_duplicates(
) {
    let now = Instant::now();
    let core = CloseCore::ready_fixture();

    // An OLD raw pipeline's main job physically holds the slot.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (old_job, _old_handle, _old_deadline) =
        CloseCore::reserve_main(&core, &prior, BUDGET, now).expect("the raw slot is free");
    let old_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the old job owns the slot");

    // A genuine newer close reaches Ready on the SAME core; queue_hide is
    // Busy and hands back the sole proof, preserving every authority.
    let (current_pipeline, proof) = genuine_ready(&core, now);
    let proof = busy_proof(CloseCore::queue_hide(&core, proof, now));
    assert!(matches!(&core.lock().stage, Stage::Ready(_)));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    assert!(core.lock().expected.is_none());
    assert!(!core.lock().quit_requested);

    // An immediate retry with the returned proof is Busy again: one proof
    // moves through, no duplicate job is ever created (the raw duplicate
    // reserve on the CURRENT pipeline is Busy on its own occupied slot).
    let proof = busy_proof(CloseCore::queue_hide(&core, proof, now));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    assert!(matches!(
        CloseCore::reserve_main(&core, &current_pipeline, BUDGET, now).err(),
        Some(CloseRefusal::Busy)
    ));

    // Only the ACTUAL drop frees capacity; the retry reserves with a
    // distinct op stamp on the same core (no fresh-core substitution).
    drop(old_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let new_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the retry owns the slot");
    assert_ne!(new_stamp, old_stamp, "the retry is a distinct operation");
    let (epoch, _op, phase, _token) = handle.parts();
    assert_eq!((epoch, phase), (2, ClosePhase::MainQueued));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn caused_queue_admission_exhaustion_grants_quit_once_stale_overflow_input_is_dead_before_arithmetic_and_busy_precedes_exhaustion(
) {
    let now = Instant::now();
    let mut consumed = 0;

    // (a) OP EXHAUSTION: the seeded limit makes the main reservation's own
    // op mint overflow inside this validating transition; one causal
    // grant, terminal, no slot taken, no revival.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    core.seed_counters(1, 1, u64::MAX);
    match CloseCore::queue_hide(&core, proof, now) {
        HideQueueDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        _ => panic!("the caused op exhaustion must grant quit"),
    }
    assert_eq!(consumed, 1);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    assert!(matches!(
        core.begin_close_ask(BUDGET, now),
        AskOutcome::Dead
    ));

    // (b) DEADLINE EXHAUSTION: the accepted exactly-64-step descending-
    // power checked_add boundary is built OUTSIDE any guard on a real
    // owned Instant; the +2s-None precondition FAILS the gate if not
    // obtained (never a skip or pass), under the conditional
    // representable-span premise — no empirical cross-OS claim.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let mut boundary = Instant::now();
    for power in (0..64u32).rev() {
        if let Some(next) = boundary.checked_add(Duration::from_secs(1u64 << power)) {
            boundary = next;
        }
    }
    assert!(
        boundary.checked_add(MAIN_BUDGET).is_none(),
        "the 64-step boundary construction must leave less headroom than the main budget"
    );
    match CloseCore::queue_hide(&core, proof, boundary) {
        HideQueueDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        _ => panic!("the caused deadline exhaustion must grant quit"),
    }
    assert_eq!(consumed, 2);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // (c) STALE OVERFLOW INPUT: a rewrapped stale identity presented at
    // the boundary instant is Dead BEFORE any arithmetic — the terminal
    // and quit latches stay false with the full snapshot untouched.
    let stale_core = CloseCore::ready_fixture();
    let (_pipeline, stale_proof) = genuine_ready(&stale_core, now);
    let stale_identity = stale_proof.into_identity();
    let stale = OpIdentity {
        epoch: stale_identity.epoch.wrapping_add(1),
        ..stale_identity
    };
    assert!(matches!(
        CloseCore::queue_hide(&stale_core, ReadyProof::from_identity(stale), boundary),
        HideQueueDecision::Dead
    ));
    assert!(!stale_core.lock().terminal);
    assert!(!stale_core.lock().quit_requested);
    assert!(matches!(&stale_core.lock().stage, Stage::Ready(actual) if *actual == stale_identity));
    assert!(stale_core.lock().expected.is_none());
    assert_eq!(stale_core.test_slot_stamp(SlotKind::Main), None);

    // (d) BUSY PRECEDENCE: an old held main job plus overflow counters —
    // and an overflowing boundary budget — still answer Busy with the
    // sole proof: the slot check precedes both checked additions.
    let busy = CloseCore::ready_fixture();
    let prior = busy.begin_pipeline().expect("the prior pipeline begins");
    let (old_job, _old_handle, _old_deadline) =
        CloseCore::reserve_main(&busy, &prior, BUDGET, now).expect("the raw slot is free");
    let old_stamp = busy
        .test_slot_stamp(SlotKind::Main)
        .expect("the old job owns the slot");
    let (_pipeline, proof) = genuine_ready(&busy, now);
    busy.seed_counters(2, 1, u64::MAX);
    let _returned_proof = busy_proof(CloseCore::queue_hide(&busy, proof, boundary));
    assert_eq!(busy.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    assert!(!busy.lock().quit_requested);
    assert!(!busy.lock().terminal);
    drop(old_job);
    assert_eq!(busy.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn main_commit_failed_admission_settles_matched_work_once_against_every_gate_and_pending_overlap_without_hide_or_quit(
) {
    let now = Instant::now();

    // Every individual and combined enabled/live/quitting/Pending overlap
    // with admits=false settles the matched work exactly once, with no
    // hide and no quit; the main slot stays held until the real drop.
    for enabled in [false, true] {
        for live in [false, true] {
            for quitting in [false, true] {
                for pending in [false, true] {
                    let core = CloseCore::ready_fixture();
                    let (_pipeline, proof) = genuine_ready(&core, now);
                    let (reservation, handle, _deadline) =
                        queued(CloseCore::queue_hide(&core, proof, now));
                    let watch = core
                        .operation_watch(&handle)
                        .expect("the genuine record is watchable");
                    let stamp = core
                        .test_slot_stamp(SlotKind::Main)
                        .expect("the job holds the slot");
                    assert!(matches!(
                        core.main_commit(
                            watch,
                            MainSamples {
                                admits: false,
                                enabled,
                                live,
                                quitting,
                                recovery_pending: pending,
                            },
                            now,
                        ),
                        MainDecision::Settled
                    ));
                    assert!(core.lock().expected.is_none());
                    assert!(matches!(core.lock().stage, Stage::Idle));
                    assert!(!core.lock().quit_requested);
                    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
                    assert_eq!(core.observe_deadline(&handle), None);
                    // A duplicate commit is Dead and changes nothing.
                    assert!(matches!(
                        core.main_commit(watch, positive_samples(), now),
                        MainDecision::Dead
                    ));
                    assert!(!core.lock().quit_requested);
                    drop(reservation);
                    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
                }
            }
        }
    }
}

#[test]
fn main_commit_definitive_gate_negatives_beat_pending_and_stored_expiry_beats_both_admitting_quit_once(
) {
    let now = Instant::now();
    let mut consumed = 0;

    // Each definitive gate negative WITH recovery_pending still grants the
    // one-shot quit: definitive negatives beat Pending.
    for (enabled, live, quitting) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let core = CloseCore::ready_fixture();
        let (_pipeline, proof) = genuine_ready(&core, now);
        let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
        let watch = core.operation_watch(&handle).expect("watch");
        let stamp = core
            .test_slot_stamp(SlotKind::Main)
            .expect("the job holds the slot");
        match core.main_commit(watch, pending_samples_with(enabled, live, quitting), now) {
            MainDecision::Quit(grant) => consume_quit(grant, &mut consumed),
            other => panic!("the definitive gate negative must grant quit, got {other:?}"),
        }
        assert!(core.lock().quit_requested);
        assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
        drop(reservation);
        assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    }
    assert_eq!(consumed, 3);

    // Stored expiry at equality beats both the failed permit and Pending:
    // one grant, later commit/expire Dead, owner/slot retained.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert_eq!(deadline, now + MAIN_BUDGET);
    let watch = core.operation_watch(&handle).expect("watch");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    match core.main_commit(
        watch,
        MainSamples {
            admits: false,
            enabled: false,
            live: false,
            quitting: true,
            recovery_pending: true,
        },
        deadline,
    ) {
        MainDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("expiry at equality must beat both, got {other:?}"),
    }
    assert_eq!(consumed, 4);
    assert!(core.lock().quit_requested);
    assert!(matches!(
        core.main_commit(watch, positive_samples(), deadline),
        MainDecision::Dead
    ));
    assert!(matches!(core.expire(watch, deadline), ExpiryDecision::Dead));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn main_commit_pending_holds_exact_stamp_deadline_and_slot_across_fresh_attempts_then_hide_settles_once_only(
) {
    let now = Instant::now();
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let watch = core.operation_watch(&handle).expect("watch");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    let expected_before = core.lock().expected.expect("the main expectation");

    // Three fresh Held attempts keep the exact stamp, expected operation,
    // original deadline and stage; Held never frees capacity.
    for attempt in 0..3u32 {
        let attempt_now = now + Duration::from_millis(10 * u64::from(attempt));
        assert!(matches!(
            core.main_commit(watch, pending_samples(), attempt_now),
            MainDecision::Held
        ));
        assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
        let expected_after = core.lock().expected.expect("still held");
        assert_eq!(expected_after.identity, expected_before.identity);
        assert_eq!(expected_after.deadline, expected_before.deadline);
        assert!(matches!(core.lock().stage, Stage::MainQueued));
        assert_eq!(core.observe_deadline(&handle), Some(Some(deadline)));
    }
    assert!(!core.lock().quit_requested);

    // A prior Held authorizes nothing: the next commit with NEW samples
    // (admits=false) settles the matched work.
    assert!(matches!(
        core.main_commit(watch, failed_samples(), now),
        MainDecision::Settled
    ));
    assert!(core.lock().expected.is_none());
    assert!(matches!(core.lock().stage, Stage::Idle));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // Separate core: Hide settles once; a duplicate commit is Dead; the
    // physical slot is retained until the actual drop.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let watch = core.operation_watch(&handle).expect("watch");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(matches!(
        core.main_commit(watch, positive_samples(), now),
        MainDecision::Hide
    ));
    assert!(core.lock().expected.is_none());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    assert!(matches!(
        core.main_commit(watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn main_commit_and_genuine_expire_race_one_settlement_timer_first_callback_first_and_cancellation_between_observation_and_commit_wins(
) {
    let now = Instant::now();
    let mut consumed = 0;

    // (i) HELD STAYS LIVE: before-deadline Held keeps the record and its
    // watch live — expire is NotDue before the original deadline, Quit
    // once at it, and Dead only afterwards. Held is NOT a settlement, and
    // the main slot stays held throughout.
    let held = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&held, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&held, proof, now));
    let watch = held.operation_watch(&handle).expect("watch");
    let stamp = held
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(matches!(
        held.main_commit(watch, pending_samples(), now),
        MainDecision::Held
    ));
    assert!(matches!(held.expire(watch, now), ExpiryDecision::NotDue));
    match held.expire(watch, deadline) {
        ExpiryDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the due watch must grant once, got {other:?}"),
    }
    assert_eq!(consumed, 1);
    assert!(held.lock().quit_requested);
    assert_eq!(held.test_slot_stamp(SlotKind::Main), Some(stamp));
    // Everything later is Dead: one settlement total.
    assert!(matches!(held.expire(watch, deadline), ExpiryDecision::Dead));
    assert!(matches!(
        held.main_commit(watch, positive_samples(), deadline),
        MainDecision::Dead
    ));
    drop(reservation);
    assert_eq!(held.test_slot_stamp(SlotKind::Main), None);

    // (ii) HIDE SETTLES: the same shape with all-positive samples — the
    // record is consumed before the deadline, so the later expire is Dead.
    // Side-by-side contrast with (i): Hide consumed, Held live.
    let hidden = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&hidden, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&hidden, proof, now));
    let watch = hidden.operation_watch(&handle).expect("watch");
    assert!(matches!(
        hidden.main_commit(watch, positive_samples(), now),
        MainDecision::Hide
    ));
    assert!(matches!(hidden.expire(watch, now), ExpiryDecision::Dead));
    drop(reservation);
    assert_eq!(hidden.test_slot_stamp(SlotKind::Main), None);

    // (iii) TIMER-FIRST: the timer's expiry grants once; the later commit
    // is stale Dead.
    let timer_first = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&timer_first, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&timer_first, proof, now));
    let watch = timer_first.operation_watch(&handle).expect("watch");
    match timer_first.expire(watch, deadline) {
        ExpiryDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the timer must grant once, got {other:?}"),
    }
    assert_eq!(consumed, 2);
    assert!(matches!(
        timer_first.main_commit(watch, positive_samples(), now),
        MainDecision::Dead
    ));
    drop(reservation);
    assert_eq!(timer_first.test_slot_stamp(SlotKind::Main), None);

    // (iv) CALLBACK-FIRST: the callback's own stored-deadline expiry grants
    // once (equality included); the later timer observes Dead.
    let callback_first = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&callback_first, now);
    let (reservation, handle, deadline) =
        queued(CloseCore::queue_hide(&callback_first, proof, now));
    let watch = callback_first.operation_watch(&handle).expect("watch");
    match callback_first.main_commit(watch, positive_samples(), deadline) {
        MainDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the callback's expiry must grant once, got {other:?}"),
    }
    assert_eq!(consumed, 3);
    assert!(matches!(
        callback_first.expire(watch, deadline),
        ExpiryDecision::Dead
    ));
    drop(reservation);
    assert_eq!(callback_first.test_slot_stamp(SlotKind::Main), None);

    // (v) CANCELLATION BETWEEN OBSERVATION AND FINAL COMMIT WINS: the
    // matching-token cancel (token path) and the pipeline invalidate
    // (tokenless seen path) each make the commit Dead with no fabricated
    // timeout; the slot stays held until the real drop.
    let cancel = Arc::new(CloseCore::ready_fixture());
    let (proof, token) = persisted_ready(&cancel, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&cancel, proof, now));
    let watch = cancel.operation_watch(&handle).expect("watch");
    let stamp = cancel
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(cancel.cancel_notice(token));
    assert!(matches!(
        cancel.main_commit(watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert_eq!(cancel.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(cancel.test_slot_stamp(SlotKind::Main), None);

    let invalidate = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&invalidate, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&invalidate, proof, now));
    let watch = invalidate.operation_watch(&handle).expect("watch");
    let stamp = invalidate
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(invalidate.invalidate(&pipeline));
    assert!(matches!(
        invalidate.main_commit(watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert_eq!(invalidate.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(invalidate.test_slot_stamp(SlotKind::Main), None);
    // (vi) Late duplicate callbacks after any settlement are Dead —
    // asserted by the tails of (i), (iii) and (iv) above.
}

#[test]
fn stale_old_watch_during_same_nonterminal_cores_new_genuine_main_queued_is_dead_and_liveness_follows_actual_owner_disposal(
) {
    let now = Instant::now();

    // (i) Old genuine token-path MainQueued; its watch is derived BEFORE
    // anything supersedes it (derive-before-drift).
    let core = Arc::new(CloseCore::ready_fixture());
    let (proof, token) = persisted_ready(&core, now);
    let (old_reservation, old_handle, old_deadline) =
        queued(CloseCore::queue_hide(&core, proof, now));
    let old_watch = core
        .operation_watch(&old_handle)
        .expect("the old watch derives early");
    let old_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the old owner holds the slot");

    // (ii) The old MainQueued is cancelled nonterminally BEFORE its final
    // commit; the OLD OWNER'S SLOT STAYS HELD (cancellation frees nothing).
    // The old watch and a late old commit are Dead, preserving state.
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    assert!(matches!(
        core.main_commit(old_watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert!(matches!(
        core.expire(old_watch, old_deadline),
        ExpiryDecision::Dead
    ));
    assert!(!core.lock().quit_requested);

    // (iii) A NEW genuine pipeline on the SAME core reaches Ready; the
    // retained old owner makes queue_hide Busy and returns the sole proof.
    let (_new_pipeline, new_proof) = genuine_ready(&core, now);
    let new_proof = busy_proof(CloseCore::queue_hide(&core, new_proof, now));
    assert!(matches!(&core.lock().stage, Stage::Ready(_)));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(old_stamp));
    assert!(!core.lock().quit_requested);

    // (iv) ONLY the actual old-owner disposal frees capacity; the returned
    // proof then queues the NEW MainQueued with a distinct op stamp. The
    // old watch remains Dead while the new watch works, before and after
    // the drop, with the full newer state preserved.
    drop(old_reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    let (new_reservation, new_handle, _new_deadline) =
        queued(CloseCore::queue_hide(&core, new_proof, now));
    let new_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the new owner holds the slot");
    assert_ne!(new_stamp, old_stamp, "the retry is a distinct operation");
    let new_watch = core
        .operation_watch(&new_handle)
        .expect("the new watch works");
    assert!(matches!(
        core.main_commit(old_watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert!(matches!(
        core.expire(old_watch, old_deadline),
        ExpiryDecision::Dead
    ));
    assert!(core.lock().expected.is_some());

    // (v) The newer owner is retained across a Held attempt: exact record,
    // stage and slot all unchanged; Held never settles or invalidates.
    assert!(matches!(
        core.main_commit(new_watch, pending_samples(), now),
        MainDecision::Held
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(new_stamp));
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    assert!(core.lock().expected.is_some());
    assert!(!core.lock().quit_requested);

    // (vi) The REAL superseding transition of the live Held MainQueued
    // record is a successful raw begin_pipeline: it resets the stage to
    // Idle and clears the expected operation while the newer physical
    // owner STAYS retained.
    assert!(core.begin_pipeline().is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(new_stamp));
    assert!(!core.lock().quit_requested);

    // (vii) The THIRD genuine pipeline reaches Ready; the retained newer
    // owner makes queue_hide Busy; only the actual newer-owner drop frees
    // capacity for the retry, whose guard then releases the slot.
    let (_third_pipeline, third_proof) = genuine_ready(&core, now);
    let third_proof = busy_proof(CloseCore::queue_hide(&core, third_proof, now));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(new_stamp));
    drop(new_reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    {
        let (_reservation, _handle, _deadline) =
            queued(CloseCore::queue_hide(&core, third_proof, now));
        assert!(core.test_slot_stamp(SlotKind::Main).is_some());
    }
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // (viii) Row 18: reentrant invalidation committed between the
    // guard-free observation and the final commit makes that commit Dead,
    // with the slot retained until the real drop.
    let (pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let watch = core.operation_watch(&handle).expect("watch");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(core.invalidate(&pipeline));
    assert!(matches!(
        core.main_commit(watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn genuine_main_queued_reset_matrix_reachable_replacers_reset_while_refused_dead_and_noop_calls_preserve_it(
) {
    let now = Instant::now();
    let mut resets = 0;

    // (1) begin_pipeline succeeds and resets; the main slot stays held.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert!(core.begin_pipeline().is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(core.lock().expected.is_none());
    assert!(core.test_slot_stamp(SlotKind::Main).is_some());
    resets += 1;
    drop(reservation);

    // (2) raw issue succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert!(core
        .issue(&pipeline, ClosePhase::Proof1, Some(BUDGET), now)
        .is_ok());
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);

    // (3) reserve_persist succeeds and resets under its own real slot.
    let core = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let (_persist_job, _persist_handle) =
        CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);

    // (4) the raw reserved admission with the genuine handle and Main kind
    // succeeds and resets — the raw plumbing behavior the policy refines.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, now),
        SettleOutcome::Current
    );
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);

    // (5) cancel_notice with the retained token succeeds and resets.
    let core = Arc::new(CloseCore::ready_fixture());
    let (proof, token) = persisted_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);

    // (6) invalidate of the current pipeline succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    assert!(core.invalidate(&pipeline));
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);

    // (7) close_terminally succeeds and resets.
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, _handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    core.invalidate_terminal();
    assert!(matches!(core.lock().stage, Stage::Idle));
    resets += 1;
    drop(reservation);
    assert_eq!(resets, 7);

    // Refused/Dead/no-op calls preserve the genuine MainQueued record:
    // reserve_main is structurally Busy on its own occupied slot, raw
    // settle cannot match a reserved expectation, mint_notice is
    // idempotent and NOT a resetter, and wrong-kind admission is Dead.
    let core = CloseCore::ready_fixture();
    let (pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let op = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, BUDGET, now).err(),
        Some(CloseRefusal::Busy)
    );
    assert_eq!(core.settle(&handle, now), SettleOutcome::Dead);
    let minted = core.mint_notice(&pipeline).expect("raw mint");
    assert_eq!(core.mint_notice(&pipeline), Ok(minted));
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Persist, now),
        SettleOutcome::Dead
    );
    assert!(matches!(core.lock().stage, Stage::MainQueued));
    assert!(core.lock().expected.is_some());
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(op));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn main_commit_terminal_states_never_revive_and_unchanged_dead_is_distinct_from_matched_settlement_with_one_quit_effect_ever(
) {
    let now = Instant::now();
    let mut consumed = 0;

    // The expiry quit latches once; every later commit/expiry is Dead with
    // no second grant; no explicit event and no fresh ask ever revives the
    // terminal core (one effect ever, across pipelines).
    let core = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let watch = core.operation_watch(&handle).expect("watch");
    match core.main_commit(watch, positive_samples(), deadline) {
        MainDecision::Quit(grant) => consume_quit(grant, &mut consumed),
        other => panic!("the expiry must grant once, got {other:?}"),
    }
    assert_eq!(consumed, 1);
    assert!(core.lock().quit_requested);
    assert!(core.lock().terminal);
    assert!(matches!(
        core.main_commit(watch, positive_samples(), deadline),
        MainDecision::Dead
    ));
    assert!(matches!(core.expire(watch, deadline), ExpiryDecision::Dead));
    assert_eq!(consumed, 1);
    assert!(core.invalidate_quit().is_none());
    assert!(matches!(
        core.begin_close_ask(BUDGET, now),
        AskOutcome::Dead
    ));
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);

    // A rewrapped stale proof after terminal is Dead (queue_hide side):
    // no grant, terminal unchanged.
    let terminal = CloseCore::ready_fixture();
    let (_pipeline, proof) = genuine_ready(&terminal, now);
    let identity = proof.into_identity();
    terminal.invalidate_terminal();
    assert!(matches!(
        CloseCore::queue_hide(&terminal, ReadyProof::from_identity(identity), now),
        HideQueueDecision::Dead
    ));
    assert!(terminal.lock().terminal);
    assert!(!terminal.lock().quit_requested);

    // Unchanged Dead is distinct from matched Settled: the stale ask watch
    // (derived BEFORE supersession) is Dead that leaves every fact
    // untouched, while the matched Settled consumes exactly that work once.
    let dead_core = CloseCore::ready_fixture();
    let (_pipeline, ask_handle, _ask_deadline) = asked(dead_core.begin_close_ask(BUDGET, now));
    let ask_watch = dead_core
        .operation_watch(&ask_handle)
        .expect("the ask watch derives early");
    let began = ticket(dead_core.begin_sample(ask_handle, now));
    let proof = match dead_core.commit_sample(began, proved(true), now) {
        ProofDecision::Ready(proof) => proof,
        other => panic!("expected Ready, got {other:?}"),
    };
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&dead_core, proof, now));
    let stamp = dead_core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");
    assert!(matches!(
        dead_core.main_commit(ask_watch, positive_samples(), now),
        MainDecision::Dead
    ));
    assert!(dead_core.lock().expected.is_some());
    assert!(matches!(dead_core.lock().stage, Stage::MainQueued));
    assert_eq!(dead_core.test_slot_stamp(SlotKind::Main), Some(stamp));
    assert!(!dead_core.lock().quit_requested);
    let current_watch = dead_core
        .operation_watch(&handle)
        .expect("the current watch works");
    assert!(matches!(
        dead_core.main_commit(current_watch, failed_samples(), now),
        MainDecision::Settled
    ));
    assert!(dead_core.lock().expected.is_none());
    assert!(matches!(dead_core.lock().stage, Stage::Idle));
    assert_eq!(dead_core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(reservation);
    assert_eq!(dead_core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn owned_payload_drop_reenters_guard_free_and_main_slot_retains_through_logical_settlement_until_actual_disposal_without_envelope_claims(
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
            // retained main slot is observable. This proves guard-free
            // destruction, reentrancy and slot retention only — never
            // production envelope pairing or native hide/focus/exit.
            assert!(!self.core.invalidate(&self.stale));
            assert!(self.core.test_slot_stamp(SlotKind::Main).is_some());
        }
    }

    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    // A prior pipeline becomes genuinely stale once the close begins.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (_pipeline, proof) = genuine_ready(&core, now);
    let (reservation, handle, _deadline) = queued(CloseCore::queue_hide(&core, proof, now));
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the job holds the slot");

    // The logical Hide keeps the physical slot: settle the matched work
    // and the job remains owned until actual disposal.
    let watch = core.operation_watch(&handle).expect("watch");
    assert!(matches!(
        core.main_commit(watch, positive_samples(), now),
        MainDecision::Hide
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));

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
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}
