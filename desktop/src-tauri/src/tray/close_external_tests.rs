// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The close core's own external-invalidation proofs (WI-948 B1): the
//! genuine same-leaf admission boundary the native loss producers drive.
//! A current pipeline is invalidated — handles go stale, the retained
//! notice token dies, the policy continuation resets — while the core
//! stays OPEN (admission reopens on a fresh epoch, no quit latch, no
//! `QuitGrant`) and every occupied physical slot stays retained until
//! its actual owning guard drops. Terminal and pipeline-less leaves are
//! honest no-ops; the narrow terminal entry is the EXISTING terminal
//! latch with unchanged semantics; the invalidation/settlement race is
//! honest in both orders. Every state readback uses the leaf's real
//! ownership and stamps — no forged authority.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::policy::{AskOutcome, QuitGrant};
use super::{CloseCore, OpHandle, Pipeline, SettleOutcome, SlotKind};

/// A comfortably-far close-ask budget: no fixture races a deadline.
const BUDGET: Duration = Duration::from_secs(120);

/// Opens one genuine close pipeline and returns its parts.
fn opened(core: &CloseCore) -> (Pipeline, OpHandle, Instant) {
    match core.begin_close_ask(BUDGET, Instant::now()) {
        AskOutcome::Asked {
            pipeline,
            handle,
            deadline,
        } => (pipeline, handle, deadline),
        other => panic!("the close ask was admitted, got {other:?}"),
    }
}

#[test]
fn external_invalidation_kills_the_current_pipeline_and_admits_reopen() {
    let core = CloseCore::ready_fixture();
    let (pipeline, handle, _) = opened(&core);

    // The genuine external loss: admitted once, against the current
    // pipeline.
    assert!(
        core.invalidate_external(),
        "a current pipeline is invalidated"
    );
    assert!(!core.invalidate_external(), "the second loss is a no-op");

    // The issued handle is stale: it settles Dead untouched.
    assert_eq!(
        core.settle(&handle, Instant::now()),
        SettleOutcome::Dead,
        "the invalidated pipeline's handle settles Dead"
    );

    // The old pipeline identity is dead, the core is OPEN: admission
    // reopens on a fresh epoch — never a quit shortcut.
    let reopened = core.begin_close_ask(BUDGET, Instant::now());
    assert!(
        matches!(reopened, AskOutcome::Asked { .. }),
        "admission reopens after an external loss, got {reopened:?}"
    );
    if let AskOutcome::Asked {
        pipeline: fresh, ..
    } = reopened
    {
        assert_ne!(
            fresh, pipeline,
            "the reopened pipeline is a genuinely new epoch"
        );
    }

    // No quit authority was minted or consumed by the external loss:
    // the one quit admission is still fully available afterwards.
    let grant: Option<QuitGrant> = core.invalidate_quit();
    assert!(
        grant.is_some(),
        "the external loss never latched quit: the owner still holds it"
    );
}

#[test]
fn external_invalidation_with_no_current_pipeline_is_a_noop() {
    let core = CloseCore::ready_fixture();
    assert!(!core.invalidate_external(), "nothing current: a no-op");
    // The leaf is untouched: admission opens normally afterwards.
    assert!(matches!(
        core.begin_close_ask(BUDGET, Instant::now()),
        AskOutcome::Asked { .. }
    ));
}

#[test]
fn external_invalidation_on_a_terminal_leaf_is_a_noop() {
    let core = CloseCore::ready_fixture();
    let (_, handle, _) = opened(&core);
    // Terminal admission (the owner's own quit event).
    assert!(core.invalidate_quit().is_some(), "the quit grant is minted");

    assert!(
        !core.invalidate_external(),
        "a terminal leaf refuses the ordinary external loss"
    );
    assert_eq!(
        core.settle(&handle, Instant::now()),
        SettleOutcome::Dead,
        "the terminal leaf keeps every handle dead"
    );
    assert!(
        matches!(
            core.begin_close_ask(BUDGET, Instant::now()),
            AskOutcome::Dead
        ),
        "the terminal latch holds: no reopen through the external path"
    );
}

#[test]
fn external_invalidation_retains_occupied_slots_until_actual_disposal() {
    let core = CloseCore::ready_fixture();
    let (pipeline, _, _) = opened(&core);
    let (main_guard, main_op, _) =
        match CloseCore::reserve_main(&core, &pipeline, Duration::from_secs(60), Instant::now()) {
            Ok((guard, handle, deadline)) => (guard, handle, deadline),
            Err(refusal) => panic!("the main reservation was admitted, got {refusal:?}"),
        };

    assert!(core.invalidate_external(), "the loss invalidates admission");
    // Physical occupancy is retained: the actual owner still holds the
    // slot until its guard drops. (The persist kind's identical
    // retention has its own fixture below.)
    assert_eq!(
        core.test_slot_stamp(SlotKind::Main),
        Some(main_op.parts().1),
        "the main slot stays occupied after the external loss"
    );
    // The stale handle settles Dead even while occupancy is retained.
    assert_eq!(core.settle(&main_op, Instant::now()), SettleOutcome::Dead);

    // Only the actual disposal releases the physical kind.
    drop(main_guard);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None, "main freed");

    // And the open core admits again with the slot free.
    assert!(matches!(
        core.begin_close_ask(BUDGET, Instant::now()),
        AskOutcome::Asked { .. }
    ));
}

#[test]
fn the_persist_slot_stays_occupied_until_its_own_guard_drops() {
    let core = CloseCore::ready_fixture();
    let (pipeline, _, _) = opened(&core);
    let (persist_guard, persist_op) = match CloseCore::reserve_persist(&core, &pipeline) {
        Ok((guard, handle)) => (guard, handle),
        Err(refusal) => panic!("the persist reservation was admitted, got {refusal:?}"),
    };

    assert!(core.invalidate_external());
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(persist_op.parts().1),
        "the persist slot stays occupied after the external loss"
    );
    assert_eq!(
        core.settle(&persist_op, Instant::now()),
        SettleOutcome::Dead
    );
    drop(persist_guard);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        None,
        "persist freed"
    );
}

#[test]
fn external_invalidation_clears_the_retained_notice_token() {
    let core = CloseCore::ready_fixture();
    let (pipeline, _, _) = opened(&core);
    let token = core
        .mint_notice(&pipeline)
        .expect("the current pipeline mints its notice token");

    assert!(core.invalidate_external());
    // The retained token died with the pipeline: cancelling by it is an
    // honest no-op.
    assert!(
        !core.cancel_notice(token),
        "the invalidated pipeline's notice token is stale"
    );

    // A fresh pipeline mints a fresh token independently.
    let (fresh, _, _) = opened(&core);
    assert!(core.mint_notice(&fresh).is_ok(), "the reopen mints anew");
}

#[test]
fn the_narrow_terminal_entry_keeps_the_existing_terminal_semantics() {
    let core = CloseCore::ready_fixture();
    let (pipeline, _, _) = opened(&core);
    let (persist_guard, persist_op) = match CloseCore::reserve_persist(&core, &pipeline) {
        Ok((guard, op)) => (guard, op),
        Err(refusal) => panic!("the persist reservation was admitted, got {refusal:?}"),
    };
    let _ = pipeline;

    // The narrow entry IS the existing terminal latch.
    core.invalidate_terminal_entry();

    assert!(
        !core.invalidate_external(),
        "the terminal latch refuses the ordinary external loss"
    );
    assert_eq!(
        core.settle(&persist_op, Instant::now()),
        SettleOutcome::Dead,
        "every handle is dead after the terminal entry"
    );
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        Some(persist_op.parts().1),
        "occupancy is retained until the actual guard drops"
    );
    // The existing terminal semantics hold: the first ask on the
    // terminal leaf is itself the quit admission, granted exactly once.
    assert!(
        matches!(
            core.begin_close_ask(BUDGET, Instant::now()),
            AskOutcome::Quit(_)
        ),
        "the terminal entry admits the one quit grant"
    );
    assert!(
        matches!(
            core.begin_close_ask(BUDGET, Instant::now()),
            AskOutcome::Dead
        ),
        "the second ask is honest Dead, never a second grant"
    );
    // Disposal still releases the physical kind after terminal closure.
    drop(persist_guard);
    assert_eq!(
        core.test_slot_stamp(SlotKind::Persist),
        None,
        "persist freed"
    );
}

#[test]
fn external_invalidation_and_settlement_race_is_honest_in_both_orders() {
    let core = CloseCore::ready_fixture();
    let (_, handle, _) = opened(&core);
    let gate = Arc::new(std::sync::Barrier::new(2));
    let racer = {
        let gate = Arc::clone(&gate);
        let core = Arc::clone(&core);
        thread::spawn(move || {
            gate.wait();
            core.invalidate_external()
        })
    };
    gate.wait();
    let settled = core.settle(&handle, Instant::now());
    assert!(
        racer.join().expect("the racer finished"),
        "the pipeline was current at the race: the loss is admitted"
    );
    // Either order is honest: the settlement wins only if it consumed
    // the expectation before the loss cleared it.
    assert!(
        matches!(settled, SettleOutcome::Current | SettleOutcome::Dead),
        "both race orders settle honestly, got {settled:?}"
    );
    // Exactly one invalidation happened; admission reopens afterwards.
    assert!(!core.invalidate_external(), "the loss is one-shot");
    assert!(matches!(
        core.begin_close_ask(BUDGET, Instant::now()),
        AskOutcome::Asked { .. }
    ));
}
