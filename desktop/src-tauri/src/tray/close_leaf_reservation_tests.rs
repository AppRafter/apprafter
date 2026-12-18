// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real one-guard composition fixtures for the extracted notice and
//! physical reservation leaf helpers (WI-942, R2): every fixture
//! acquires the actual leaf guard on an owned [`CloseCore`] and composes
//! `LeafState::begin_pipeline` with `LeafState::mint_notice`,
//! `LeafState::reserve_persist` and `LeafState::reserve_main` exactly as
//! a future policy transaction would — no shadow transition model, no
//! fabricated leaf state or fake reservation stamps, no threads, no
//! sleeps and no clock fabrication beyond the caller's own monotonic
//! samples. Owning guards are built only from the helpers' genuine
//! successful stamps, and results are inspected through the public
//! module API after the guard is released.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    CloseCore, ClosePhase, CloseRefusal, MainReservation, PersistReservation, SettleOutcome,
    SlotKind,
};

#[test]
fn leaf_reserve_guard_composes_begin_mint_and_persist_with_full_identity_admission_and_actual_drop_release(
) {
    let core = CloseCore::new();
    let now = Instant::now();

    // Compose begin + idempotent mint + reserve_persist under ONE leaf
    // guard; only the (stamp, handle) data leaves the block — the leaf
    // creates no Arc-owning reservation.
    let (pipeline, token, stamp, handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let first = leaf.mint_notice(&pipeline).expect("the first token mints");
        let second = leaf
            .mint_notice(&pipeline)
            .expect("the retained token is re-returned idempotently");
        assert_eq!(
            first, second,
            "mint_notice is idempotent within one pipeline"
        );
        let (stamp, handle) = leaf
            .reserve_persist(&pipeline)
            .expect("the persist slot is free");
        (pipeline, second, stamp, handle)
    };

    // Full minted identity after release: the retained token is copied
    // FROM the leaf into the issued Persisting operation, and the
    // returned stamp is the exact successful physical-slot stamp.
    assert_eq!(
        handle.parts(),
        (1, 1, ClosePhase::Persisting, Some(token.token))
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));

    // Blocking persistence carries no invented wall-time promise.
    assert_eq!(core.observe_deadline(&handle), Some(None));

    // The primitive settle boundary never admits a required-slot
    // operation; only the full handle/token/required-slot reserved
    // admission does, exactly once.
    assert_eq!(core.settle(&handle, now), SettleOutcome::Dead);
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Persist, now),
        SettleOutcome::Current
    );
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Persist, now),
        SettleOutcome::Dead,
        "reserved admission is one-shot"
    );

    // Neither settlement nor pipeline invalidation releases the
    // physical capacity; only the real guard's actual drop does.
    assert!(
        core.invalidate(&pipeline),
        "the current pipeline invalidates"
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));
    let reservation = PersistReservation {
        core: Arc::clone(&core),
        stamp,
    };
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}

#[test]
fn leaf_reserve_guard_composes_begin_mint_and_main_with_exact_once_stamped_deadline_and_real_drop_release(
) {
    let core = CloseCore::new();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    // Compose begin + mint + reserve_main under ONE leaf guard; the
    // helper returns only (stamp, handle, deadline) data.
    let (token, stamp, handle, deadline) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (stamp, handle, deadline) = leaf
            .reserve_main(&pipeline, budget, now)
            .expect("the main slot is free");
        (token, stamp, handle, deadline)
    };

    // Returned stamp/identity: the stamp is the minted operation and
    // the identity carries the minted token with the MainQueued phase.
    assert_eq!(
        handle.parts(),
        (1, 1, ClosePhase::MainQueued, Some(token.token))
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));

    // The deadline is stamped exactly once from the supplied sample and
    // budget, stable under repeated observation.
    assert_eq!(deadline, now + budget);
    assert_eq!(core.observe_deadline(&handle), Some(Some(deadline)));
    assert_eq!(core.observe_deadline(&handle), Some(Some(deadline)));

    // One-shot reserved admission; the slot is retained until the real
    // guard's actual drop.
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, now),
        SettleOutcome::Current
    );
    assert_eq!(
        core.admit_reserved(&handle, SlotKind::Main, now),
        SettleOutcome::Dead
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));
    let reservation = MainReservation {
        core: Arc::clone(&core),
        stamp,
    };
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn leaf_reserve_helper_persist_busy_with_held_slot_precedes_exhaustion_until_actual_drop() {
    let core = CloseCore::new();
    let _now = Instant::now();

    // Hold the persist slot through the real helper under one guard.
    let (pipeline, stamp, handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let _token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (stamp, handle) = leaf
            .reserve_persist(&pipeline)
            .expect("the persist slot is free");
        (pipeline, stamp, handle)
    };

    // Seed the op counter to exhaustion so the next helper call faces
    // an occupied kind slot AND would-be op arithmetic at once.
    core.seed_counters(1, 1, u64::MAX);

    // The second helper call is refused Busy: the occupied kind slot is
    // checked before any arithmetic, so the exhausted counter is never
    // reached and the legitimate expectation is retained untouched.
    let busy = {
        let mut leaf = core.lock();
        leaf.reserve_persist(&pipeline).err()
    };
    assert_eq!(busy, Some(CloseRefusal::Busy));
    assert_eq!(
        core.observe_deadline(&handle),
        Some(None),
        "the busy refusal left the legitimate expectation untouched"
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(stamp));

    // Actual disposal of the real guard built from the genuine stamp
    // frees the kind slot; the retry then reaches the old-order
    // arithmetic, which genuinely exhausts and closes terminally.
    let reservation = PersistReservation {
        core: Arc::clone(&core),
        stamp,
    };
    drop(reservation);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    let exhausted = {
        let mut leaf = core.lock();
        leaf.reserve_persist(&pipeline).err()
    };
    assert_eq!(exhausted, Some(CloseRefusal::Closed));

    // The terminal result kills logical work and future admission.
    assert_eq!(core.observe_deadline(&handle), None);
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(
        CloseCore::reserve_persist(&core, &pipeline).err(),
        Some(CloseRefusal::Closed)
    );
}

#[test]
fn leaf_reserve_helper_main_busy_precedes_overflow_deadline_then_wrapper_retry_returns_unique_owning_guard(
) {
    let core = CloseCore::new();
    let now = Instant::now();

    // Hold the main slot through the real helper, then call the same
    // helper again under the same guard with a would-overflow budget:
    // the occupied kind slot is checked before the deadline
    // arithmetic, so the answer is Busy and the legitimate stored
    // deadline is untouched.
    let (pipeline, stamp, handle, deadline) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let _token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (stamp, handle, deadline) = leaf
            .reserve_main(&pipeline, Duration::from_secs(2), now)
            .expect("the main slot is free");
        let busy = leaf.reserve_main(&pipeline, Duration::MAX, now);
        assert_eq!(busy.err(), Some(CloseRefusal::Busy));
        (pipeline, stamp, handle, deadline)
    };

    // The legitimate expectation retained its exact once-stamped
    // deadline and its slot still owns the original stamp.
    assert_eq!(core.observe_deadline(&handle), Some(Some(deadline)));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(stamp));

    // Actual disposal of the real guard built from the genuine stamp
    // releases the slot; the wrapper retry then reaches the deadline
    // arithmetic, which genuinely overflows and closes terminally.
    drop(MainReservation {
        core: Arc::clone(&core),
        stamp,
    });
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
    assert_eq!(
        CloseCore::reserve_main(&core, &pipeline, Duration::MAX, now).err(),
        Some(CloseRefusal::Closed)
    );
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));

    // On a fresh core the public wrapper still returns unique owning
    // guards after an actual drop: the retry mints a new stamp, a
    // stale release of the old stamp cannot erase the new occupant,
    // and the new guard admits exactly once until its own drop.
    let core = CloseCore::new();
    let pipeline = core
        .begin_pipeline()
        .expect("a fresh core admits a pipeline");
    let (first, first_handle, _first_deadline) =
        CloseCore::reserve_main(&core, &pipeline, Duration::from_secs(1), now)
            .expect("the main slot is free");
    let first_stamp = first_handle.parts().1;
    drop(first);
    let (second, second_handle, second_deadline) =
        CloseCore::reserve_main(&core, &pipeline, Duration::from_secs(1), now)
            .expect("the dropped slot admits a fresh unique owning guard");
    let second_stamp = second_handle.parts().1;
    assert_ne!(first_stamp, second_stamp, "each wrapper guard is unique");
    assert_eq!(second_stamp, 2);
    assert_eq!(second_deadline, now + Duration::from_secs(1));
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(second_stamp));
    assert!(
        !core.test_release_stamp(SlotKind::Main, first_stamp),
        "a stale release cannot erase the newer occupant"
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(second_stamp));
    assert_eq!(
        core.admit_reserved(&second_handle, SlotKind::Main, now),
        SettleOutcome::Current
    );
    drop(second);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn leaf_reserve_token_exhaustion_while_opposite_kind_main_guard_held_preserves_occupancy_until_disposal(
) {
    let core = CloseCore::new();
    let now = Instant::now();

    // Hold a real main guard through the helper while the token
    // exhaustion is exercised through the mint helper.
    let (main_stamp, main_handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let _token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (main_stamp, main_handle, _deadline) = leaf
            .reserve_main(&pipeline, Duration::from_secs(2), now)
            .expect("the main slot is free");
        (main_stamp, main_handle)
    };
    let main_guard = MainReservation {
        core: Arc::clone(&core),
        stamp: main_stamp,
    };

    // A fresh pipeline re-opens token minting; the seeded counter makes
    // the next checked mint overflow terminally instead of aliasing.
    core.seed_counters(1, u32::MAX, 1);
    let (renewed, exhausted) = {
        let mut leaf = core.lock();
        let renewed = leaf.begin_pipeline().expect("the renewed pipeline begins");
        let exhausted = leaf.mint_notice(&renewed).err();
        (renewed, exhausted)
    };
    assert_eq!(exhausted, Some(CloseRefusal::Closed));

    // The terminal result kills logical work: no new admission, no
    // invalidation, and every settlement of the held job is dead.
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert!(!core.invalidate(&renewed));
    assert_eq!(core.observe_deadline(&main_handle), None);
    assert_eq!(core.settle(&main_handle, now), SettleOutcome::Dead);

    // ...but the held opposite-kind guard's occupancy is preserved,
    // and only its actual disposal releases the slot.
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(main_stamp));
    drop(main_guard);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn leaf_reserve_op_exhaustion_while_opposite_kind_main_guard_held_preserves_occupancy_until_disposal(
) {
    let core = CloseCore::new();
    let now = Instant::now();

    // Hold a real main guard through the helper while the op
    // exhaustion is exercised through the persist reserve helper.
    let (main_stamp,) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let _token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (main_stamp, _main_handle, _deadline) = leaf
            .reserve_main(&pipeline, Duration::from_secs(2), now)
            .expect("the main slot is free");
        (main_stamp,)
    };
    let main_guard = MainReservation {
        core: Arc::clone(&core),
        stamp: main_stamp,
    };

    // A fresh pipeline then fails the reserve helper's checked op mint
    // terminally — the persist slot was free, so the arithmetic is
    // genuinely reached and closes admission instead of aliasing.
    core.seed_counters(1, 1, u64::MAX);
    let (renewed, exhausted) = {
        let mut leaf = core.lock();
        let renewed = leaf.begin_pipeline().expect("the renewed pipeline begins");
        let exhausted = leaf.reserve_persist(&renewed).err();
        (renewed, exhausted)
    };
    assert_eq!(exhausted, Some(CloseRefusal::Closed));

    // The terminal result kills logical work while the held
    // opposite-kind guard's occupancy is preserved; only its actual
    // disposal releases the slot.
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), Some(main_stamp));
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(
        CloseCore::reserve_persist(&core, &renewed).err(),
        Some(CloseRefusal::Closed)
    );
    drop(main_guard);
    assert_eq!(core.test_slot_stamp(SlotKind::Main), None);
}

#[test]
fn leaf_reserve_deadline_exhaustion_while_opposite_kind_persist_guard_held_preserves_occupancy_until_disposal(
) {
    let core = CloseCore::new();
    let now = Instant::now();

    // Hold a real persist guard through the helper while the deadline
    // exhaustion is exercised through the main reserve helper.
    let (persist_stamp, persist_handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let _token = leaf.mint_notice(&pipeline).expect("the token mints");
        let (persist_stamp, persist_handle) = leaf
            .reserve_persist(&pipeline)
            .expect("the persist slot is free");
        (persist_stamp, persist_handle)
    };
    let persist_guard = PersistReservation {
        core: Arc::clone(&core),
        stamp: persist_stamp,
    };

    // A fresh pipeline then fails the main helper's checked deadline
    // arithmetic terminally — the main slot was free, so the overflow
    // is genuinely reached and closes admission instead of stamping an
    // unusable budget.
    core.seed_counters(1, 1, 1);
    let (renewed, exhausted) = {
        let mut leaf = core.lock();
        let renewed = leaf.begin_pipeline().expect("the renewed pipeline begins");
        let exhausted = leaf.reserve_main(&renewed, Duration::MAX, now).err();
        (renewed, exhausted)
    };
    assert_eq!(exhausted, Some(CloseRefusal::Closed));

    // The terminal result kills logical work while the held
    // opposite-kind guard's occupancy is preserved; only its actual
    // disposal releases the slot.
    assert_eq!(core.observe_deadline(&persist_handle), None);
    assert_eq!(
        core.admit_reserved(&persist_handle, SlotKind::Persist, now),
        SettleOutcome::Dead
    );
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), Some(persist_stamp));
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(
        CloseCore::reserve_main(&core, &renewed, Duration::MAX, now).err(),
        Some(CloseRefusal::Closed)
    );
    drop(persist_guard);
    assert_eq!(core.test_slot_stamp(SlotKind::Persist), None);
}
