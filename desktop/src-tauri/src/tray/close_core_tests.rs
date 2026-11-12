// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real module-API fixtures for the dormant close core (WI-938, S1a1):
//! every fixture drives the actual [`CloseCore`] leaf through its
//! begin/mint/issue/settle/observe/cancel/invalidate paths — no shadow
//! transition model, no fabricated leaf state, no threads, no clock
//! fabrication beyond the caller's own monotonic samples. Malformed
//! handles and direct counter seeding exist only for negative
//! validation (independent identity perturbation and checked
//! exhaustion boundaries), never to stage state the real API cannot
//! reach.

use std::time::{Duration, Instant};

use super::{CloseCore, ClosePhase, CloseRefusal, NoticeToken, OpHandle, SettleOutcome};

/// A budget safely beyond every fixture's real waiting time, so an
/// unexpired deadline stays unexpired for the whole fixture.
const FUTURE_BUDGET: Duration = Duration::from_secs(60);

/// Issues a Proof1 operation with a minted token and a future budget —
/// the standard still-current fixture operation.
fn current_operation<'core>(core: &'core CloseCore, pipeline: &super::Pipeline) -> OpHandle {
    core.mint_notice(pipeline).expect("token mints");
    core.issue(
        pipeline,
        ClosePhase::Proof1,
        Some(FUTURE_BUDGET),
        Instant::now(),
    )
    .expect("operation issues")
}

#[test]
fn new_pipeline_rejects_old_completion_without_explicit_invalidate() {
    let core = CloseCore::new();
    let old = core.begin_pipeline().expect("the first pipeline begins");
    let old_operation = current_operation(&core, &old);

    let fresh = core.begin_pipeline().expect("the second pipeline begins");

    assert_eq!(
        core.settle(&old_operation, Instant::now()),
        SettleOutcome::Dead,
        "the new pipeline alone must reject the old completion"
    );
    assert_eq!(core.mint_notice(&old), Err(CloseRefusal::NoPipeline));
    assert_eq!(
        core.issue(&old, ClosePhase::Proof2, None, Instant::now()),
        Err(CloseRefusal::NoPipeline)
    );
    let fresh_operation = core
        .issue(
            &fresh,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the fresh pipeline issues");
    assert_eq!(
        core.settle(&fresh_operation, Instant::now()),
        SettleOutcome::Current
    );
}

#[test]
fn ordinary_invalidation_kills_current_and_expected_but_stays_open() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let operation = current_operation(&core, &pipeline);

    assert!(
        core.invalidate(&pipeline),
        "the matching pipeline invalidates"
    );
    assert_eq!(core.settle(&operation, Instant::now()), SettleOutcome::Dead);
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(core.mint_notice(&pipeline), Err(CloseRefusal::NoPipeline));
    assert!(
        !core.cancel_notice(token),
        "the stale token matches nothing"
    );

    let superseded = core.begin_pipeline().expect("the core stays open");
    let younger = core.begin_pipeline().expect("a further pipeline begins");
    assert!(
        !core.invalidate(&superseded),
        "a non-current pipeline changes nothing"
    );
    let still = core
        .issue(
            &younger,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the genuinely current pipeline still issues");
    assert_eq!(core.settle(&still, Instant::now()), SettleOutcome::Current);
}

#[test]
fn terminal_invalidation_rejects_all_new_work_and_settlement() {
    let core = CloseCore::new();
    assert_eq!(
        core.settle(
            &OpHandle::malformed(0, 0, ClosePhase::Proof1, None),
            Instant::now()
        ),
        SettleOutcome::Dead,
        "an empty core matches nothing"
    );

    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::MainQueued,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("operation issues");

    core.invalidate_terminal();

    assert_eq!(core.settle(&operation, Instant::now()), SettleOutcome::Dead);
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
    assert_eq!(core.mint_notice(&pipeline), Err(CloseRefusal::Closed));
    assert_eq!(
        core.issue(&pipeline, ClosePhase::Proof1, None, Instant::now()),
        Err(CloseRefusal::Closed)
    );
    assert!(!core.cancel_notice(token), "a closed core matches no token");
    assert!(
        !core.invalidate(&pipeline),
        "a closed core invalidates nothing"
    );
    core.invalidate_terminal();
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Dead,
        "terminal invalidation is idempotent and keeps everything dead"
    );
}

#[test]
fn independent_epoch_op_phase_token_mismatches_cannot_settle_current() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let operation = current_operation(&core, &pipeline);
    let (epoch, op, phase, token) = operation.parts();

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
            core.settle(wrong, Instant::now()),
            SettleOutcome::Dead,
            "an independently wrong {field} cannot settle the current operation"
        );
        assert_eq!(
            core.observe_deadline(wrong),
            None,
            "an independently wrong {field} observes nothing"
        );
    }
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Current,
        "the real expected operation is untouched by every mismatch"
    );
}

#[test]
fn equal_epoch_phase_token_retry_supersedes_the_older_operation() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let first = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the first operation issues");
    let retry = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the equal retry issues");

    assert_ne!(
        first.parts().1,
        retry.parts().1,
        "every issue mints a distinct operation number"
    );
    assert_eq!(
        core.settle(&first, Instant::now()),
        SettleOutcome::Dead,
        "the equal epoch/phase/token retry supersedes the older operation"
    );
    assert_eq!(core.settle(&retry, Instant::now()), SettleOutcome::Current);
}

#[test]
fn late_proof1_completion_is_dead_after_proof2_was_issued() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let proof1 = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("proof1 issues");
    let proof2 = core
        .issue(
            &pipeline,
            ClosePhase::Proof2,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("proof2 issues");

    assert_eq!(
        core.settle(&proof1, Instant::now()),
        SettleOutcome::Dead,
        "a late Proof1 completion cannot settle the Proof2 expectation"
    );
    assert_eq!(core.settle(&proof2, Instant::now()), SettleOutcome::Current);
}

#[test]
fn minted_token_is_idempotent_and_retained_across_operations() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let first = core.mint_notice(&pipeline).expect("the token mints");
    let again = core.mint_notice(&pipeline).expect("the remint answers");
    assert_eq!(first, again, "minting twice returns the same nonzero token");

    let proof1 = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("proof1 issues");
    let persisting = core
        .issue(
            &pipeline,
            ClosePhase::Persisting,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("persisting issues");
    let proof2 = core
        .issue(&pipeline, ClosePhase::Proof2, None, Instant::now())
        .expect("proof2 issues");
    for handle in [&proof1, &persisting, &proof2] {
        assert_eq!(
            handle.parts().3,
            Some(first.token),
            "every operation copies the same retained token from the leaf"
        );
    }
    assert_eq!(
        core.mint_notice(&pipeline)
            .expect("the retained token re-answers"),
        first,
        "minting after operations stays idempotent"
    );

    assert!(
        core.cancel_notice(first),
        "the retained token still cancels after every operation"
    );
    assert_eq!(core.settle(&proof2, Instant::now()), SettleOutcome::Dead);
    assert_eq!(core.mint_notice(&pipeline), Err(CloseRefusal::NoPipeline));
}

#[test]
fn unknown_zero_and_stale_token_cancellation_affects_nothing() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let superseded = current_operation(&core, &pipeline);

    assert!(
        !core.cancel_notice(NoticeToken::malformed(0)),
        "zero never matches"
    );
    assert!(
        !core.cancel_notice(NoticeToken::malformed(token.token + 1)),
        "an unknown token matches nothing"
    );

    let quiet = core.begin_pipeline().expect("a further pipeline begins");
    let no_notice = core
        .issue(
            &quiet,
            ClosePhase::MainQueued,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the no-notice operation issues");
    assert_eq!(
        no_notice.parts().3,
        None,
        "without a mint the operation copies no token from the leaf"
    );
    assert!(
        !core.cancel_notice(NoticeToken::malformed(0)),
        "zero never kills the no-notice path"
    );
    assert_eq!(
        core.settle(&no_notice, Instant::now()),
        SettleOutcome::Current
    );
    assert!(
        !core.cancel_notice(token),
        "the superseded pipeline's stale token matches nothing"
    );
    assert_eq!(
        core.settle(&superseded, Instant::now()),
        SettleOutcome::Dead,
        "the stale operation was superseded by the newer pipeline, not cancelled"
    );
}

#[test]
fn matching_token_cancellation_kills_current_and_expected() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::Proof2,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("operation issues");

    assert!(core.cancel_notice(token), "the matching token cancels");
    assert_eq!(core.settle(&operation, Instant::now()), SettleOutcome::Dead);
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(core.mint_notice(&pipeline), Err(CloseRefusal::NoPipeline));
    assert_eq!(
        core.issue(&pipeline, ClosePhase::Proof2, None, Instant::now()),
        Err(CloseRefusal::NoPipeline)
    );
    let next = core
        .begin_pipeline()
        .expect("the core stays open after cancel");
    assert_ne!(
        pipeline, next,
        "cancellation killed the logical current pipeline"
    );
}

#[test]
fn current_expired_settles_expired_once_and_then_is_dead() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("operation issues");
    let deadline = core
        .observe_deadline(&operation)
        .expect("the current operation is observable")
        .expect("a zero budget stamped a deadline");

    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Expired { deadline },
        "the matching expired current operation settles Expired exactly once"
    );
    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Dead,
        "the second settlement is Dead"
    );
}

#[test]
fn expired_stale_handle_is_dead_while_current_expired_settles_expired() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let stale = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("the stale operation issues");
    let current = core
        .issue(
            &pipeline,
            ClosePhase::Proof2,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("the current operation issues");
    assert_eq!(
        core.observe_deadline(&stale),
        None,
        "the superseded operation observes nothing"
    );
    let deadline = core
        .observe_deadline(&current)
        .expect("the current operation is observable")
        .expect("a zero budget stamped a deadline");

    assert_eq!(
        core.settle(&stale, Instant::now()),
        SettleOutcome::Dead,
        "stale identity wins over its own expiry — no classification before identity"
    );
    assert_eq!(
        core.settle(&current, deadline),
        SettleOutcome::Expired { deadline },
        "the current expired operation still settles Expired once"
    );
}

#[test]
fn timer_first_settles_expired_once_then_callback_is_dead() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::MainQueued,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("operation issues");
    let deadline = core
        .observe_deadline(&operation)
        .expect("the timer observes the admissible operation")
        .expect("a zero budget stamped a deadline");

    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Expired { deadline },
        "the timer's settlement wins"
    );
    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Dead,
        "the callback arriving later is stale — one settlement total"
    );
}

#[test]
fn callback_first_settles_expired_once_then_timer_observes_nothing() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::MainQueued,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("operation issues");
    let deadline = core
        .observe_deadline(&operation)
        .expect("the admissible operation is observable")
        .expect("a zero budget stamped a deadline");

    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Expired { deadline },
        "the callback settles once even when its timer observer never ran"
    );
    assert_eq!(
        core.observe_deadline(&operation),
        None,
        "the later timer observes nothing admissible"
    );
    assert_eq!(core.settle(&operation, deadline), SettleOutcome::Dead);
}

#[test]
fn cancel_between_deadline_observation_and_settlement_wins() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let token = core.mint_notice(&pipeline).expect("token mints");
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::MainQueued,
            Some(Duration::ZERO),
            Instant::now(),
        )
        .expect("operation issues");
    let deadline = core
        .observe_deadline(&operation)
        .expect("the timer detects the passed deadline first")
        .expect("a zero budget stamped a deadline");

    assert!(
        core.cancel_notice(token),
        "the cancellation commits between detection and final settlement"
    );
    assert_eq!(
        core.settle(&operation, deadline),
        SettleOutcome::Dead,
        "the committed cancellation wins the final admission — no fabricated timeout"
    );
}

#[test]
fn epoch_exhaustion_invalidates_the_valid_operation_and_rejects_future() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let operation = current_operation(&core, &pipeline);

    core.seed_counters(u64::MAX, 0, 0);
    assert_eq!(
        core.begin_pipeline(),
        Err(CloseRefusal::Closed),
        "the checked epoch counter refuses to wrap or alias"
    );
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Dead,
        "exhaustion invalidated the previously valid operation atomically"
    );
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(
        core.issue(&pipeline, ClosePhase::Proof2, None, Instant::now()),
        Err(CloseRefusal::Closed)
    );
}

#[test]
fn token_exhaustion_invalidates_the_valid_operation_and_rejects_future() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    // The no-notice path: the token counter is still reachable exactly
    // when the pipeline has retained no token yet.
    let operation = core
        .issue(
            &pipeline,
            ClosePhase::Proof1,
            Some(FUTURE_BUDGET),
            Instant::now(),
        )
        .expect("the valid no-notice operation issues");

    core.seed_counters(1, u32::MAX, 0);
    assert_eq!(
        core.mint_notice(&pipeline),
        Err(CloseRefusal::Closed),
        "the checked token counter refuses to wrap into zero or an old token"
    );
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Dead,
        "exhaustion invalidated the previously valid operation atomically"
    );
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
}

#[test]
fn op_exhaustion_invalidates_the_valid_operation_and_rejects_future() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let operation = current_operation(&core, &pipeline);

    core.seed_counters(1, 1, u64::MAX);
    assert_eq!(
        core.issue(&pipeline, ClosePhase::Proof2, None, Instant::now()),
        Err(CloseRefusal::Closed),
        "the checked op counter refuses to wrap or alias an old operation"
    );
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Dead,
        "exhaustion invalidated the previously valid operation atomically"
    );
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(core.begin_pipeline(), Err(CloseRefusal::Closed));
}

#[test]
fn deadline_overflow_invalidates_the_valid_operation_and_rejects_future() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let operation = current_operation(&core, &pipeline);

    assert_eq!(
        core.issue(
            &pipeline,
            ClosePhase::Proof2,
            Some(Duration::MAX),
            Instant::now()
        ),
        Err(CloseRefusal::Closed),
        "checked deadline arithmetic refuses an unstampable budget"
    );
    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Dead,
        "deadline exhaustion invalidated the previously valid operation atomically"
    );
    assert_eq!(core.observe_deadline(&operation), None);
    assert_eq!(
        core.issue(
            &pipeline,
            ClosePhase::Proof2,
            Some(FUTURE_BUDGET),
            Instant::now()
        ),
        Err(CloseRefusal::Closed)
    );
}

#[test]
fn deadlines_are_stable_under_repeated_observation() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let operation = current_operation(&core, &pipeline);

    let first = core
        .observe_deadline(&operation)
        .expect("the operation stays observable")
        .expect("a budget stamped a deadline");
    let second = core
        .observe_deadline(&operation)
        .expect("the operation stays observable")
        .expect("a budget stamped a deadline");
    let third = core
        .observe_deadline(&operation)
        .expect("the operation stays observable")
        .expect("a budget stamped a deadline");
    assert_eq!(first, second);
    assert_eq!(second, third, "the once-stamped deadline never moves");

    assert_eq!(
        core.settle(&operation, Instant::now()),
        SettleOutcome::Current,
        "the far deadline stays unexpired"
    );
    assert_eq!(
        core.observe_deadline(&operation),
        None,
        "a settled operation observes nothing"
    );
}

#[test]
fn dropping_a_handle_fabricates_no_cancellation() {
    let core = CloseCore::new();
    let pipeline = core.begin_pipeline().expect("the pipeline begins");
    let (epoch, op, phase, token) = {
        let operation = current_operation(&core, &pipeline);
        operation.parts()
    };
    assert_eq!(
        core.settle(
            &OpHandle::malformed(epoch, op, phase, token),
            Instant::now()
        ),
        SettleOutcome::Current,
        "dropping the handle fabricated no cancellation — the expectation survived"
    );
}
