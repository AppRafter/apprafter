// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the R3 same-leaf policy state and quit
//! admission (WI-943): every fixture drives the actual [`CloseCore`]
//! through the real policy entry points and raw leaf plumbing with
//! supplied monotonic instants, the existing `seed_counters` API and
//! actual owning guards — no fabricated stage, mark or slot state, no
//! sleeps and no shadow transition model. The stage, mark and latch
//! reads inspect the real private leaf; every runtime case that needs a
//! later policy transition (nonempty write mark, `Sampling`, `Ready`,
//! `Persisting`, `MainQueued` entries) stays explicitly deferred to
//! R4-R6 and is never manufactured here.

use std::time::{Duration, Instant};

use super::{AskOutcome, QuitGrant, Stage};
use crate::tray::close_core::{
    CloseCore, ClosePhase, CloseRefusal, NoticeToken, OpHandle, Pipeline, SettleOutcome, SlotKind,
};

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
/// counter proves the move happened, and dropping the grant performs no
/// effect and resets no latch (no app/native call lives in this slice).
fn consume_quit(_grant: QuitGrant, counter: &mut u32) {
    *counter += 1;
}

#[test]
fn fresh_asks_carry_full_proof1_identity_exact_deadline_and_stage_then_a_second_ask_supersedes_and_the_stale_first_settles_dead(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    // The first fresh ask returns the full actual Proof1 identity.
    let (pipeline, handle, deadline) = asked(core.begin_close_ask(budget, now));
    assert_eq!(pipeline, Pipeline { epoch: 1 });
    assert_eq!(handle.parts(), (1, 1, ClosePhase::Proof1, None));
    assert_eq!(deadline, now + budget);
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(core.observe_deadline(&handle), Some(Some(now + budget)));

    // A second fresh ask supersedes the first handle and advances the
    // real epoch and op counters.
    let renewed_at = Instant::now();
    let (renewed, renewed_handle, renewed_deadline) =
        asked(core.begin_close_ask(budget, renewed_at));
    assert_eq!(renewed, Pipeline { epoch: 2 });
    assert_eq!(renewed_handle.parts(), (2, 2, ClosePhase::Proof1, None));
    assert_eq!(renewed_deadline, renewed_at + budget);
    assert!(matches!(core.lock().stage, Stage::Proof1));

    // Raw settlement of the stale first operation is Dead and leaves
    // the new Proof1 expectation and stage intact.
    assert_eq!(core.settle(&handle, renewed_at), SettleOutcome::Dead);
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(
        core.observe_deadline(&renewed_handle),
        Some(Some(renewed_at + budget))
    );
    assert_eq!(
        core.settle(&renewed_handle, renewed_at),
        SettleOutcome::Current
    );
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.lock().write_admitted, None);
    assert!(!core.lock().quit_requested);
}

#[test]
fn successful_raw_replacers_and_clearers_reset_continuation_while_mint_notice_preserves_it() {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    // A fresh ask establishes the Proof1 continuation; the raw
    // idempotent mint_notice is not a resetter and preserves it.
    let (pipeline, _handle, _deadline) = asked(core.begin_close_ask(budget, now));
    assert!(matches!(core.lock().stage, Stage::Proof1));
    let token = core.mint_notice(&pipeline).expect("token mints");
    assert!(matches!(core.lock().stage, Stage::Proof1));

    // Matching cancel clears the continuation on success.
    assert!(core.cancel_notice(token));
    assert!(matches!(core.lock().stage, Stage::Idle));

    // A fresh ask again; a successful raw begin_pipeline resets it.
    let (_second, _second_handle, _second_deadline) = asked(core.begin_close_ask(budget, now));
    assert!(matches!(core.lock().stage, Stage::Proof1));
    let next = core.begin_pipeline().expect("a raw begin replaces the ask");
    assert!(matches!(core.lock().stage, Stage::Idle));

    // A successful raw issue replaces and resets it again.
    let issued = core
        .issue(&next, ClosePhase::Proof1, Some(budget), now)
        .expect("the raw issue succeeds");
    assert!(matches!(core.lock().stage, Stage::Idle));

    // Unreserved settlement resets on the Current path...
    assert_eq!(core.settle(&issued, now), SettleOutcome::Current);
    assert!(matches!(core.lock().stage, Stage::Idle));

    // ...and on the Expired path, which is equally a successful
    // raw settlement.
    let expired_handle = core
        .issue(&next, ClosePhase::Proof1, Some(budget), now)
        .expect("the replacement issues");
    let deadline = now + budget;
    assert_eq!(
        core.settle(&expired_handle, deadline),
        SettleOutcome::Expired { deadline },
        "the expired settlement carries the stored deadline"
    );
    assert!(matches!(core.lock().stage, Stage::Idle));

    // A fresh ask once more; ordinary invalidate clears on success.
    let (third, _third_handle, _third_deadline) = asked(core.begin_close_ask(budget, now));
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert!(core.invalidate(&third));
    assert!(matches!(core.lock().stage, Stage::Idle));

    // A real terminal close clears continuation; a repeated
    // already-terminal close is a no-op that still carries no quit
    // authority and no grant.
    core.invalidate_terminal();
    assert!(matches!(core.lock().stage, Stage::Idle));
    core.invalidate_terminal();
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert!(!core.lock().quit_requested);
    assert_eq!(core.lock().write_admitted, None);
}

#[test]
fn reserved_settlement_resets_continuation_and_retains_physical_ownership_until_actual_guard_drop()
{
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // A real persist reservation: the reset happens on the successful
    // reserved settlement while the physical slot stays occupied.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (prior_job, prior_handle) =
        CloseCore::reserve_persist(&core, &prior).expect("the persist slot is free");
    let prior_stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reserve owns the persist slot");
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(
        core.admit_reserved(&prior_handle, SlotKind::Persist, now),
        SettleOutcome::Current,
        "the genuine reserved settlement admits once"
    );
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(prior_stamp));
    drop(prior_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);

    // The main slot behaves the same on a fresh pipeline.
    let next = core.begin_pipeline().expect("a fresh pipeline begins");
    let (main_job, main_handle, _main_deadline) =
        CloseCore::reserve_main(&core, &next, Duration::from_secs(2), now)
            .expect("the main slot is free");
    let main_stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the reserve owns the main slot");
    assert_eq!(
        core.admit_reserved(&main_handle, SlotKind::Main, now),
        SettleOutcome::Current,
        "the genuine main settlement admits once"
    );
    assert!(matches!(core.lock().stage, Stage::Idle));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(main_stamp));
    drop(main_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn stale_pipeline_malformed_handle_and_token_refusals_preserve_the_current_proof1_and_admit_it_later(
) {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    let (_pipeline, genuine, deadline) = asked(core.begin_close_ask(budget, now));
    assert!(matches!(core.lock().stage, Stage::Proof1));

    // A stale pipeline is refused and changes nothing.
    assert!(!core.invalidate(&Pipeline { epoch: 999 }));
    assert_eq!(
        core.settle(&OpHandle::malformed(9, 9, ClosePhase::Proof2, Some(7)), now),
        SettleOutcome::Dead,
        "a malformed identity settles Dead"
    );
    assert!(!core.cancel_notice(NoticeToken::malformed(0)));
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(core.observe_deadline(&genuine), Some(Some(deadline)));

    // The genuine handle still admits once after every refusal.
    assert_eq!(core.settle(&genuine, now), SettleOutcome::Current);
    assert!(matches!(core.lock().stage, Stage::Idle));
}

#[test]
fn wrong_kind_and_busy_retained_slot_refusals_preserve_full_state_for_the_genuine_handle() {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    // A retained slot from a prior pipeline stays physically owned.
    let prior = core.begin_pipeline().expect("the prior pipeline begins");
    let (prior_job, _prior_handle) =
        CloseCore::reserve_persist(&core, &prior).expect("the persist slot is free");
    let prior_stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reserve owns the persist slot");

    // A fresh ask on a new pipeline is genuinely current Proof1.
    let (pipeline, genuine, deadline) = asked(core.begin_close_ask(budget, now));
    assert!(matches!(core.lock().stage, Stage::Proof1));

    // The retained slot makes the raw reservation Busy; the refusal
    // preserves the full ask state and the physical ownership.
    assert_eq!(
        CloseCore::reserve_persist(&core, &pipeline).err(),
        Some(CloseRefusal::Busy),
        "the retained slot stays busy"
    );
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(core.observe_deadline(&genuine), Some(Some(deadline)));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(prior_stamp));

    // The unreserved ask is the wrong reserved kind for admission.
    assert_eq!(
        core.admit_reserved(&genuine, SlotKind::Main, now),
        SettleOutcome::Dead,
        "the unreserved Proof1 never admits through a reserved kind"
    );
    assert!(matches!(core.lock().stage, Stage::Proof1));
    assert_eq!(core.observe_deadline(&genuine), Some(Some(deadline)));

    // The genuine handle still settles once, resetting continuation.
    assert_eq!(core.settle(&genuine, now), SettleOutcome::Current);
    assert!(matches!(core.lock().stage, Stage::Idle));

    drop(prior_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn epoch_exhaustion_caused_inside_begin_close_ask_grants_quit_once_and_retains_a_real_persist_slot()
{
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // A real occupied persist slot exists before the transition.
    let pipeline = core.begin_pipeline().expect("the first pipeline begins");
    let (persist_job, _persist_handle) =
        CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reserve owns the persist slot");

    // Seed the checked exhaustion through the existing test API BEFORE
    // entering the ask transition.
    core.seed_counters(u64::MAX, 0, 1);
    let grant = match core.begin_close_ask(Duration::from_secs(2), now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the caused epoch exhaustion grants quit, got {other:?}"),
    };
    let mut consumed = 0;
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 1);

    // The one-shot latch: every later ask or event has no authority.
    assert!(matches!(
        core.begin_close_ask(Duration::from_secs(2), now),
        AskOutcome::Dead
    ));
    assert!(core.invalidate_quit().is_none());
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert!(core.lock().quit_requested);

    // The real occupied slot is retained until the actual guard drops.
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(persist_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn op_exhaustion_caused_inside_begin_close_ask_grants_quit_once_and_retains_a_real_main_slot() {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // A real occupied main slot exists before the transition.
    let pipeline = core.begin_pipeline().expect("the first pipeline begins");
    let (main_job, _main_handle, _main_deadline) =
        CloseCore::reserve_main(&core, &pipeline, Duration::from_secs(2), now)
            .expect("the main slot is free");
    let stamp = core
        .test_slot_stamp(SlotKind::Main)
        .expect("the reserve owns the main slot");

    // Seed op exhaustion before the ask; begin still mints the epoch,
    // then the issue op mint overflows and causes the grant.
    core.seed_counters(1, 0, u64::MAX);
    let grant = match core.begin_close_ask(Duration::from_secs(2), now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the caused op exhaustion grants quit, got {other:?}"),
    };
    let mut consumed = 0;
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 1);

    // The one-shot latch and the retained real slot until drop.
    assert!(matches!(
        core.begin_close_ask(Duration::from_secs(2), now),
        AskOutcome::Dead
    ));
    assert!(core.invalidate_quit().is_none());
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    drop(main_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn deadline_exhaustion_caused_inside_begin_close_ask_grants_quit_once_and_retains_occupied_slots() {
    let core = CloseCore::ready_fixture();
    let now = Instant::now();

    // A real occupied persist slot exists before the transition.
    let pipeline = core.begin_pipeline().expect("the first pipeline begins");
    let (persist_job, _persist_handle) =
        CloseCore::reserve_persist(&core, &pipeline).expect("the persist slot is free");
    let stamp = core
        .test_slot_stamp(SlotKind::Persist)
        .expect("the reserve owns the persist slot");

    // Seed before the ask; the overflowing budget stamp causes the
    // grant inside this one transition.
    core.seed_counters(1, 0, 1);
    let grant = match core.begin_close_ask(Duration::MAX, now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the caused deadline exhaustion grants quit, got {other:?}"),
    };
    let mut consumed = 0;
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 1);
    assert!(matches!(
        core.begin_close_ask(Duration::from_secs(2), now),
        AskOutcome::Dead
    ));
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    drop(persist_job);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn fresh_terminal_ask_explicit_quit_and_owner_loss_events_share_one_lifetime_latch_granting_once() {
    let now = Instant::now();
    let budget = Duration::from_secs(2);
    let mut consumed = 0;

    // Ordering A: a fresh terminal ask is itself the first close event.
    let fresh = CloseCore::ready_fixture();
    fresh.invalidate_terminal();
    assert!(!fresh.lock().quit_requested);
    let grant_a = match fresh.begin_close_ask(budget, now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the fresh terminal ask grants quit, got {other:?}"),
    };
    consume_quit(grant_a, &mut consumed);
    assert_eq!(consumed, 1);
    assert!(fresh.invalidate_quit().is_none());
    assert!(matches!(
        fresh.begin_close_ask(budget, now),
        AskOutcome::Dead
    ));

    // Ordering B: the explicit Quit event grants before any ask.
    let explicit = CloseCore::ready_fixture();
    let grant_b = explicit
        .invalidate_quit()
        .expect("the fresh explicit event grants once");
    consume_quit(grant_b, &mut consumed);
    assert_eq!(consumed, 2);
    assert!(matches!(
        explicit.begin_close_ask(budget, now),
        AskOutcome::Dead
    ));
    assert!(explicit.invalidate_quit().is_none());

    // Ordering C: an OwnerLoss-equivalent explicit event with a live
    // ask grants the same single latch and clears logical authority.
    let loss = CloseCore::ready_fixture();
    let (_pipeline, handle, _deadline) = asked(loss.begin_close_ask(budget, now));
    let grant_c = loss
        .invalidate_quit()
        .expect("the owner loss event grants once");
    consume_quit(grant_c, &mut consumed);
    assert_eq!(consumed, 3);
    assert_eq!(loss.settle(&handle, now), SettleOutcome::Dead);
    assert!(matches!(
        loss.begin_close_ask(budget, now),
        AskOutcome::Dead
    ));
    assert!(loss.invalidate_quit().is_none());
}

#[test]
fn raw_exhaustion_and_terminal_invalidation_grant_nothing_then_a_later_fresh_event_grants_once() {
    let now = Instant::now();
    let budget = Duration::from_secs(2);
    let mut consumed = 0;

    // Raw epoch exhaustion closes admission without any quit mark.
    let epoch_core = CloseCore::ready_fixture();
    epoch_core.seed_counters(u64::MAX, 0, 0);
    assert_eq!(epoch_core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert!(!epoch_core.lock().quit_requested);
    assert!(matches!(epoch_core.lock().stage, Stage::Idle));
    let grant = match epoch_core.begin_close_ask(budget, now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the fresh event grants once, got {other:?}"),
    };
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 1);
    assert!(epoch_core.invalidate_quit().is_none());

    // Raw deadline overflow marks no quit either.
    let deadline_core = CloseCore::ready_fixture();
    let pipeline = deadline_core
        .begin_pipeline()
        .expect("the first pipeline begins");
    assert_eq!(
        deadline_core.issue(&pipeline, ClosePhase::Proof1, Some(Duration::MAX), now),
        Err(CloseRefusal::Closed),
        "the overflowing budget closes admission terminally"
    );
    assert!(!deadline_core.lock().quit_requested);
    assert!(matches!(deadline_core.lock().stage, Stage::Idle));
    let grant = match deadline_core.begin_close_ask(budget, now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the fresh event grants once, got {other:?}"),
    };
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 2);

    // Raw terminal invalidation is not quit authority.
    let terminal_core = CloseCore::ready_fixture();
    terminal_core.invalidate_terminal();
    assert!(!terminal_core.lock().quit_requested);
    let grant = match terminal_core.begin_close_ask(budget, now) {
        AskOutcome::Quit(grant) => grant,
        other => panic!("the fresh event grants once, got {other:?}"),
    };
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 3);

    // Stale raw calls answering Closed after the latch hold no effect
    // authority and mint no second grant; a later fresh event is
    // genuinely fresh — this is not a completion converted to an event.
    let latched = CloseCore::ready_fixture();
    let grant = latched.invalidate_quit().expect("the first event grants");
    consume_quit(grant, &mut consumed);
    assert_eq!(consumed, 4);
    assert_eq!(latched.begin_pipeline(), Err(CloseRefusal::Closed));
    latched.invalidate_terminal();
    assert!(latched.lock().quit_requested);
    assert!(latched.invalidate_quit().is_none());
    assert!(matches!(
        latched.begin_close_ask(budget, now),
        AskOutcome::Dead
    ));
}
