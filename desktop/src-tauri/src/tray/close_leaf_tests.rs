// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real one-guard composition fixtures for the extracted close-leaf
//! helpers (WI-941, R1): every fixture acquires the actual leaf guard on
//! an owned [`CloseCore`] and composes `LeafState::begin_pipeline` with
//! `LeafState::issue` exactly as a future policy transaction would —
//! no shadow transition model, no fabricated leaf state, no threads, no
//! sleeps and no clock fabrication beyond the caller's own monotonic
//! samples. Results are inspected through the public module API only
//! after the guard is released.

use std::time::{Duration, Instant};

use super::{CloseCore, ClosePhase, CloseRefusal, OpHandle, Pipeline, SettleOutcome};

#[test]
fn leaf_guard_composes_begin_and_bounded_proof1_issue_with_exact_identity_deadline_and_one_shot_settlement(
) {
    let core = CloseCore::new();
    let now = Instant::now();
    let budget = Duration::from_secs(2);

    // Compose begin + bounded Proof1 issue under ONE leaf guard.
    let (pipeline, handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let handle = leaf
            .issue(&pipeline, ClosePhase::Proof1, Some(budget), now)
            .expect("a fresh core admits the composed issue");
        (pipeline, handle)
    };

    // Full minted pipeline/handle identity, checked after release.
    assert_eq!(pipeline, Pipeline { epoch: 1 });
    assert_eq!(handle.parts(), (1, 1, ClosePhase::Proof1, None));

    // The exact stored deadline, observed without consuming it.
    assert_eq!(core.observe_deadline(&handle), Some(Some(now + budget)));

    // Ordinary one-shot settlement; a second sample of the same
    // identity finds nothing left.
    assert_eq!(core.settle(&handle, now), SettleOutcome::Current);
    assert_eq!(core.settle(&handle, now), SettleOutcome::Dead);

    // Composing begin + issue again under one guard invalidates the
    // prior operation: the old handle is dead, the renewed one current.
    let (renewed, renewed_handle) = {
        let mut leaf = core.lock();
        let pipeline = leaf.begin_pipeline().expect("a renewed pipeline begins");
        let handle = leaf
            .issue(&pipeline, ClosePhase::Proof1, Some(budget), now)
            .expect("the renewed pipeline issues");
        (pipeline, handle)
    };
    assert_eq!(renewed, Pipeline { epoch: 2 });
    assert_eq!(renewed_handle.parts(), (2, 2, ClosePhase::Proof1, None));
    assert_eq!(core.settle(&handle, now), SettleOutcome::Dead);
    assert_eq!(core.settle(&renewed_handle, now), SettleOutcome::Current);
}

#[test]
fn leaf_guard_composed_begin_and_issue_at_op_exhaustion_closes_authority_and_future_admission() {
    let core = CloseCore::new();
    // Seed op exhaustion through the existing test API BEFORE locking.
    core.seed_counters(0, 0, u64::MAX);
    let now = Instant::now();

    // Compose begin + issue under one guard: the checked op mint
    // overflows and the helper closes admission terminally.
    let (pipeline, issue_result) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("seeded epoch zero begins once");
        let issue_result = leaf.issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(Duration::from_secs(1)),
            now,
        );
        (pipeline, issue_result)
    };

    // Inspect the results OUTSIDE the guard: the overflow refused with
    // `Closed`, the just-minted pipeline's new authority is cleared,
    // nothing old or new settles, and future public admission stays
    // terminally closed.
    assert_eq!(issue_result, Err(CloseRefusal::Closed));
    assert_eq!(core.mint_notice(&pipeline), Err(CloseRefusal::Closed));
    assert!(!core.invalidate(&pipeline));
    assert_eq!(
        core.settle(
            &OpHandle::malformed(1, u64::MAX, ClosePhase::Proof1, None),
            now
        ),
        SettleOutcome::Dead
    );
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(
        core.issue(&pipeline, ClosePhase::Proof1, None, now),
        Err(CloseRefusal::Closed)
    );
}

#[test]
fn leaf_guard_issue_with_max_budget_overflows_the_stored_deadline_and_kills_valid_operations() {
    let core = CloseCore::new();
    let now = Instant::now();

    // Begin, admit one bounded operation, then call the actual issue
    // helper with Duration::MAX under the same guard: the checked
    // deadline arithmetic overflows and the helper closes admission
    // terminally instead of stamping an unusable deadline.
    let (valid, overflow_result) = {
        let mut leaf = core.lock();
        let pipeline = leaf
            .begin_pipeline()
            .expect("a fresh core admits a pipeline");
        let valid = leaf
            .issue(
                &pipeline,
                ClosePhase::Proof1,
                Some(Duration::from_secs(1)),
                now,
            )
            .expect("the bounded first issue is admitted");
        let overflow_result = leaf.issue(&pipeline, ClosePhase::Proof2, Some(Duration::MAX), now);
        (valid, overflow_result)
    };

    // No wrapped or aliased deadline was stamped: nothing is stored
    // under the previously valid identity or the identity the
    // overflowed issue would have minted, and the previously valid
    // operation settles dead.
    assert_eq!(overflow_result, Err(CloseRefusal::Closed));
    assert_eq!(core.observe_deadline(&valid), None);
    assert_eq!(core.settle(&valid, now), SettleOutcome::Dead);
    let would_be = OpHandle::malformed(1, 2, ClosePhase::Proof2, None);
    assert_eq!(core.observe_deadline(&would_be), None);
    assert_eq!(core.settle(&would_be, now), SettleOutcome::Dead);

    // Admission stays closed for every later public call.
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(
        core.issue(&Pipeline { epoch: 1 }, ClosePhase::Proof2, None, now),
        Err(CloseRefusal::Closed)
    );
}
