// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Real owned-core fixtures for the Notice consumer's readiness (WI-953):
//! every fixture drives the actual [`CloseCore`] through the real
//! registration transitions — `prepare_registration`,
//! `ready_registration`, `revoke_registration`, `retire_readiness_page` —
//! and the real policy entry points, asserting on the owned transitions.
//! The closed gates on a fresh (consumer-less) core, the atomic
//! replacement of a registration's close authority, stale id fencing,
//! page retirement, permanent exhaustion and the terminal latch are
//! pinned here against the same leaf the production shell and native
//! root share.

use std::time::{Duration, Instant};

use crate::tray::close_core::policy::AskOutcome;
use crate::tray::close_core::{CloseCore, CloseRefusal, Pipeline, ReadinessTransition};

/// Unwraps an expected successful prepare into the minted id.
fn prepared(prepare: Result<(u32, ReadinessTransition), CloseRefusal>) -> u32 {
    match prepare {
        Ok((id, _)) => id,
        Err(refusal) => panic!("unexpected readiness refusal: {refusal:?}"),
    }
}

/// Unwraps an expected successful ask into its pipeline (the Proof1
/// operation's identity is left to the other fixture suites).
fn asked(outcome: AskOutcome) -> Pipeline {
    match outcome {
        AskOutcome::Asked { pipeline, .. } => pipeline,
        AskOutcome::Quit(_) => panic!("unexpected quit grant"),
        AskOutcome::Dead => panic!("unexpected dead ask"),
    }
}

#[test]
fn a_fresh_core_has_no_consumer_and_a_fresh_ask_quits_exactly_once() {
    let core = CloseCore::new();
    assert!(!core.consumer_ready(), "a fresh core has no consumer");
    // A fresh user-event ask with no ready consumer uses the existing
    // one-shot causal quit grant; the latch refuses every later ask.
    let first = core.begin_close_ask(Duration::from_secs(2), Instant::now());
    assert!(
        matches!(first, AskOutcome::Quit(_)),
        "the unready fresh ask admits the causal quit: {first:?}"
    );
    let second = core.begin_close_ask(Duration::from_secs(2), Instant::now());
    assert!(
        matches!(second, AskOutcome::Dead),
        "the latched quit answers later asks Dead: {second:?}"
    );
    assert!(!core.consumer_ready());
}

#[test]
fn prepare_mints_checked_ids_and_only_the_current_id_readies() {
    let core = CloseCore::new();
    let (id, transition) = core.prepare_registration().expect("a fresh core prepares");
    assert_eq!(id, 1, "ids start at one; zero is never minted");
    assert!(!transition.released, "nothing to release yet");
    assert!(!transition.pipeline_killed, "no pipeline to kill yet");
    assert!(!core.consumer_ready(), "a prepared registration is unready");
    assert!(!core.ready_registration(0), "zero is never minted");
    assert!(
        !core.ready_registration(2),
        "a foreign id grants nothing: only id 1 is current"
    );
    assert!(
        core.ready_registration(id),
        "the current registration of the current generation readies"
    );
    assert!(core.consumer_ready());
    assert!(
        core.ready_registration(id),
        "ready is idempotent for the already-ready current id"
    );
    assert!(core.consumer_ready());
}

#[test]
fn replacement_retires_the_old_registration_authority_atomically() {
    let core = CloseCore::ready_fixture();
    let pipeline = asked(core.begin_close_ask(Duration::from_secs(2), Instant::now()));
    let token = core
        .mint_notice(&pipeline)
        .expect("the live pipeline mints its notice");
    // The successor's prepare: the old pipeline AND its retained notice
    // token are invalidated under the SAME guard that installs the
    // unready successor — nothing of the old consumer can act for it.
    let (successor, transition) = core.prepare_registration().expect("a live core prepares");
    assert!(transition.released, "the old registration was released");
    assert!(transition.pipeline_killed, "the old pipeline was killed");
    assert!(
        core.retained_notice(token.request_id()).is_none(),
        "the old notice token is no longer retained"
    );
    assert!(successor > 1, "ids are never reused");
    assert!(!core.consumer_ready(), "the successor starts unready");
    assert!(
        core.ready_registration(successor),
        "the same generation's successor readies after the replacement"
    );
    assert!(core.consumer_ready());
    // A page retirement with nothing current kills no pipeline but still
    // bumps the generation and fences the successor's id for good.
    assert_eq!(
        core.retire_readiness_page(),
        false,
        "nothing else was current"
    );
    assert!(!core.consumer_ready());
    assert!(!core.ready_registration(successor));
}

#[test]
fn stale_ready_and_revoke_spare_the_successor() {
    let core = CloseCore::ready_fixture();
    let (successor, _) = core.prepare_registration().expect("a live core prepares");
    assert!(core.ready_registration(successor));
    // Stale ids of the replaced registration: refused without mutation.
    assert!(!core.ready_registration(1), "the stale id cannot ready");
    let stale = core.revoke_registration(1);
    assert!(!stale.released && !stale.pipeline_killed);
    assert!(
        core.consumer_ready(),
        "the successor's readiness survived the stale revoke"
    );
}

#[test]
fn revoking_the_current_registration_clears_readiness_and_kills_the_pipeline() {
    let core = CloseCore::ready_fixture();
    asked(core.begin_close_ask(Duration::from_secs(2), Instant::now()));
    let revoked = core.revoke_registration(1);
    assert!(revoked.released, "the current registration was released");
    assert!(revoked.pipeline_killed, "the live pipeline was killed");
    assert!(!core.consumer_ready());
}

#[test]
fn page_retirement_fences_old_ids_and_the_new_generation_starts_unready() {
    let core = CloseCore::ready_fixture();
    asked(core.begin_close_ask(Duration::from_secs(2), Instant::now()));
    let killed = core.retire_readiness_page();
    assert!(killed, "the live pipeline died with the page");
    assert!(!core.consumer_ready(), "retirement leaves no consumer");
    assert!(
        !core.ready_registration(1),
        "the old id can never ready into the new generation"
    );
    let (fresh, transition) = core.prepare_registration().expect("a live core prepares");
    assert!(fresh > 1, "ids are never reused across generations");
    assert!(!transition.pipeline_killed, "nothing was current");
    assert!(
        !core.ready_registration(1) && core.ready_registration(fresh),
        "only the new generation's current id readies"
    );
    // A second retirement with nothing current kills no pipeline but
    // still retires the generation once and fences the old id again.
    assert!(!core.retire_readiness_page());
    assert!(!core.ready_registration(fresh));
}

#[test]
fn the_terminal_latch_refuses_every_readiness_operation() {
    let core = CloseCore::ready_fixture();
    core.invalidate_terminal_entry();
    assert!(!core.consumer_ready());
    assert!(matches!(
        core.prepare_registration(),
        Err(CloseRefusal::Closed)
    ));
    assert!(!core.ready_registration(1));
    let revoked = core.revoke_registration(1);
    assert!(!revoked.released && !revoked.pipeline_killed);
    assert!(!core.retire_readiness_page(), "already retired: idempotent");
}

#[test]
fn counter_and_generation_exhaustion_close_admission_permanently() {
    // Registration id exhaustion: the counter is seeded at its checked
    // bound; the mint closes the leaf terminally instead of wrapping.
    let core = CloseCore::new();
    core.seed_readiness_counters(1, u32::MAX);
    assert!(matches!(
        core.prepare_registration(),
        Err(CloseRefusal::Closed)
    ));
    assert!(!core.consumer_ready());
    assert!(matches!(
        core.prepare_registration(),
        Err(CloseRefusal::Closed)
    ));
    assert!(!core.retire_readiness_page());

    // Generation exhaustion with a live pipeline: the kill is reported,
    // and the checked bump latches the leaf terminally for good.
    let core = CloseCore::new();
    core.seed_readiness_counters(u64::MAX, 0);
    let id = prepared(core.prepare_registration());
    assert!(core.ready_registration(id));
    asked(core.begin_close_ask(Duration::from_secs(2), Instant::now()));
    assert!(
        core.retire_readiness_page(),
        "the live pipeline was really killed"
    );
    assert!(matches!(
        core.prepare_registration(),
        Err(CloseRefusal::Closed)
    ));
}
