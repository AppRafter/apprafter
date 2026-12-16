// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The capability policy's own proofs (WI-910), pure: portable typed
//! facts only — no bus, no spawn, no clock, no window, no store, no
//! zbus, and no executor beyond the boxed ready futures of the test
//! seam. The supervisor correction's named regressions: pending and
//! SecondInstance never spawn nor obtain check tickets; proof requires
//! the eligible lifecycle and stop is terminal; foreign tickets with
//! deliberately matching counters fail; superseded and replayed answers
//! are rejected while a fresh proof replaces; every current
//! negative/unknown proof invalidates a live permit; the cached
//! capability stays honest across ownership, stop and unimplemented;
//! one fresh close request grants at most one permit and refresh proofs
//! never mint one; a loss kills a permit already queued for hide;
//! repeated recovery/loss keeps demanding the reveal; and the honest
//! default seam works through a `dyn` object with an owned presentation.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apprafter_desktop_ipc::TrayCapability;

/// Minimal portable executor for the ready-future test seam (avoids Linux-only `futures-lite`).
fn block_on<F: Future>(fut: F) -> F::Output {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut fut = std::pin::pin!(fut);
    match fut.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(out) => out,
        std::task::Poll::Pending => panic!("ready-future test seam returned Pending"),
    }
}

use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::icon::{render, BaseImage};
use crate::tray::model::{Badge, TrayView};
use crate::tray::policy::{
    CloseCheck, NativeSeam, Ownership, Permit, Policy, PreflightFact, ProofFact, Spawn,
    SpawnPermit, UnimplementedSeam,
};
use crate::tray::policy_seam::CheckOrigin;

/// The preflight answer that may let a spawn begin.
fn host_ready() -> PreflightFact {
    PreflightFact::HostReady
}

/// The one proof that counts: this process's own item registered.
fn proved() -> ProofFact {
    ProofFact::Proved
}

/// A policy that owns the tray: the only state a spawn may ever be
/// granted in. Its identity is its own, minted at construction.
fn primary() -> Policy {
    let mut policy = Policy::new();
    policy.set_ownership(Ownership::Primary);
    policy
}

/// A confirmed primary whose one spawn attempt is spent: the only state
/// that may run checks at all.
fn spawner() -> Policy {
    let mut policy = primary();
    assert_eq!(policy.admit_spawn(&host_ready()), SpawnPermit::Granted);
    policy
}

/// The fresh requested close check's permit: minted only through a real
/// close ticket and a proved fact.
fn granted_permit(policy: &mut Policy) -> Permit {
    let ticket = policy
        .close_check_requested()
        .expect("an eligible close check");
    let reply = policy.proof(ticket, proved());
    assert!(reply.accepted, "{reply:?}");
    reply
        .permit
        .expect("a fresh close check's proved fact delivers the permit")
}

/// Answers the one outstanding check with a fresh mint, when eligible.
fn ask_and_prove(policy: &mut Policy, fact: ProofFact) -> crate::tray::policy::ProofReply {
    let ticket = policy
        .close_check_requested()
        .expect("an eligible close check");
    policy.proof(ticket, fact)
}

/// An owned portable presentation, rendered pure: a 2×2 emblem over no
/// badge, the Lock item eligible.
fn presentation() -> Presentation {
    let base = BaseImage::new(2, 2, &[7; 16]).expect("a 2×2 base is valid");
    Presentation::new(
        TrayView {
            title: "AppRafter".into(),
            status_line: "no pending approvals".into(),
            tooltip_body: Vec::new(),
            badge: Badge::default(),
        },
        Arc::new(render(&base, &Badge::default())),
        LockMenu::Eligible,
    )
}

/// A canned seam behind the same contract: it records the presentation
/// it was handed and answers one fixed fact — faking no bus, service,
/// clock, window or store, because there is nothing here to fake them
/// with.
struct TestSeam {
    cached: TrayCapability,
    fact: ProofFact,
    presentation_seen: Mutex<bool>,
}

impl NativeSeam for TestSeam {
    fn set_presentation(&self, _presentation: Presentation) {
        *self.presentation_seen.lock().unwrap() = true;
    }

    fn cached_capability(&self) -> TrayCapability {
        self.cached.clone()
    }

    fn fresh_close_check(
        &self,
        _budget: Duration,
    ) -> Pin<Box<dyn Future<Output = CloseCheck> + Send>> {
        Box::pin(std::future::ready(CloseCheck {
            fact: self.fact,
            permit: None,
            origin: CheckOrigin::Current,
        }))
    }

    fn admits(&self, _permit: &Permit) -> bool {
        false
    }

    fn stop_request(&self) {}
}

#[test]
fn pending_and_second_instance_never_spawn_nor_check() {
    let mut pending = Policy::new();
    assert_eq!(pending.ownership(), Ownership::PrimaryPending);
    assert_eq!(
        pending.admit_spawn(&host_ready()),
        SpawnPermit::Denied,
        "pending cannot spend the attempt"
    );
    pending.refresh_requested();
    assert!(
        pending.take_refresh().is_none(),
        "pending obtains no refresh ticket"
    );
    assert!(
        pending.close_check_requested().is_none(),
        "pending obtains no close ticket"
    );

    // The ineligible-era ask was consumed with its denial: it cannot
    // bypass eligibility once the confirmed primary arrives.
    pending.set_ownership(Ownership::Primary);
    assert!(
        pending.take_refresh().is_none(),
        "a retained ask must not bypass the Primary-only rule"
    );
    assert_eq!(pending.spawn(), Spawn::NotAttempted, "nothing was spent");

    let mut second = Policy::new();
    second.set_ownership(Ownership::SecondInstance);
    assert_eq!(second.admit_spawn(&host_ready()), SpawnPermit::Denied);
    second.refresh_requested();
    assert!(second.take_refresh().is_none());
    assert!(second.close_check_requested().is_none());
}

#[test]
fn retries_are_free_before_the_spawn_and_one_attempt_survives_fail_and_stop() {
    let mut policy = primary();
    // A missing watcher, a missing host or an unknown fact may retry:
    // nothing is spent.
    assert_eq!(
        policy.admit_spawn(&PreflightFact::NoWatcher),
        SpawnPermit::Retry
    );
    assert_eq!(
        policy.admit_spawn(&PreflightFact::NoHost),
        SpawnPermit::Retry
    );
    assert_eq!(
        policy.admit_spawn(&PreflightFact::Unknown {
            reason: "the probe did not finish in its time"
        }),
        SpawnPermit::Retry
    );
    assert_eq!(policy.spawn(), Spawn::NotAttempted, "retries spent nothing");

    // The one attempt is spent; after it, no fact respawns — not a
    // host-ready preflight again, not a loss, not a stop, not a shutdown.
    assert_eq!(policy.admit_spawn(&host_ready()), SpawnPermit::Granted);
    assert_eq!(policy.spawn(), Spawn::AttemptSpent);
    policy.loss();
    assert_eq!(policy.admit_spawn(&host_ready()), SpawnPermit::Denied);
    policy.stop_requested();
    assert_eq!(policy.admit_spawn(&host_ready()), SpawnPermit::Denied);
    assert_eq!(
        policy.spawn(),
        Spawn::AttemptSpent,
        "exactly one attempt, ever"
    );
}

#[test]
fn proof_requires_the_eligible_lifecycle_and_stop_is_terminal() {
    // Confirmed primary but pre-spawn: no ticket can exist, so no proof
    // can promote anything — eligibility is checked at minting too.
    let mut early = primary();
    assert!(
        early.close_check_requested().is_none(),
        "pre-spawn: no close ticket"
    );
    assert!(
        early.take_refresh().is_none(),
        "pre-spawn: no refresh ticket"
    );

    // Ownership lost between mint and reply: the late proof is dead and
    // promotes nothing; the cache already says the new owner honestly.
    let mut policy = spawner();
    let ticket = policy
        .close_check_requested()
        .expect("eligible close check");
    policy.set_ownership(Ownership::SecondInstance);
    let reply = policy.proof(ticket, proved());
    assert!(!reply.accepted, "a proof past its lifecycle is rejected");
    assert!(reply.permit.is_none());
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unavailable {
            reason: "another instance owns the tray".into(),
        },
        "the stale proof never restores Available"
    );

    // A stop between mint and reply is terminal: the late proof is
    // rejected, and no spawn, refresh or close is ever granted again.
    let mut policy = spawner();
    let ticket = policy
        .close_check_requested()
        .expect("eligible close check");
    policy.stop_requested();
    let reply = policy.proof(ticket, proved());
    assert!(!reply.accepted, "stop is terminal for outstanding proofs");
    assert!(reply.permit.is_none());
    assert_eq!(policy.admit_spawn(&host_ready()), SpawnPermit::Denied);
    policy.refresh_requested();
    assert!(
        policy.take_refresh().is_none(),
        "stopped: never probes again"
    );
    assert!(
        policy.close_check_requested().is_none(),
        "stopped: never checks again"
    );
}

#[test]
fn a_foreign_ticket_with_a_matching_sequence_is_rejected() {
    let mut one = spawner();
    let foreign = one.close_check_requested().expect("one mints sequence 0");

    // The second controller's own first ticket would carry the same
    // sequence number: the minted counters match by construction — the
    // identities cannot.
    let mut other = spawner();
    assert!(
        other.close_check_requested().is_some(),
        "other mints its own sequence 0"
    );
    let reply = other.proof(foreign, proved());
    assert!(
        !reply.accepted,
        "a foreign ticket is rejected however its counters match"
    );
    assert!(reply.permit.is_none());

    // The wedged outstanding ticket cannot wedge the controller: the
    // next close request supersedes it and works.
    let own = one
        .close_check_requested()
        .expect("supersedes the lost ticket");
    let reply = one.proof(own, proved());
    assert!(reply.accepted, "the controller's own live ticket works");
    assert!(reply.permit.is_some());
}

#[test]
fn superseded_era_results_never_restore_and_a_fresh_proof_replaces() {
    let mut policy = spawner();

    // The ticket is minted in one era; a loss moves the era; a newer
    // request supersedes the stale-era ticket, whose late proved answer
    // is rejected whole — it restores nothing.
    let stale = policy
        .close_check_requested()
        .expect("eligible close check");
    policy.loss();
    let fresh = policy
        .close_check_requested()
        .expect("a newer request supersedes the stale-era ticket");
    let reply = policy.proof(fresh, proved());
    assert!(reply.accepted, "the fresh proof is accepted");
    assert!(reply.permit.is_some(), "the fresh close proof delivers");

    // The stale ticket arriving now — from the superseded era and after
    // the newer check was already consumed — is an out-of-order replay:
    // rejected again, taking nothing away.
    let reply = policy.proof(stale, proved());
    assert!(!reply.accepted, "the out-of-order stale ticket is rejected");
    assert!(reply.permit.is_none());
    assert_eq!(
        *policy.capability(),
        TrayCapability::Available,
        "the replay takes nothing away"
    );
    assert!(
        policy.close_check_requested().is_some(),
        "the check path stands untouched by the replay"
    );
}

#[test]
fn every_current_negative_or_unknown_fact_invalidates_the_live_permit() {
    let mut policy = spawner();
    for fact in [
        ProofFact::NoWatcher,
        ProofFact::NoHost,
        ProofFact::ItemMissing,
        ProofFact::Unknown {
            reason: "the session bus did not answer the check",
        },
    ] {
        // A live permit from the previous fresh check stands.
        let permit = granted_permit(&mut policy);
        assert!(policy.admits(&permit), "{fact:?}: the live permit stands");

        // The next current honest answer is accepted — and kills it.
        let reply = ask_and_prove(&mut policy, fact);
        assert!(
            reply.accepted,
            "{fact:?}: a current honest answer is accepted"
        );
        assert!(
            reply.permit.is_none(),
            "{fact:?}: no permit for a non-proof"
        );
        assert!(
            !policy.admits(&permit),
            "{fact:?}: the standing permit is invalidated at once"
        );
        let want = match fact {
            ProofFact::NoWatcher => TrayCapability::Unavailable {
                reason: "the tray watcher is gone".into(),
            },
            ProofFact::NoHost => TrayCapability::Unavailable {
                reason: "the tray host is gone".into(),
            },
            ProofFact::ItemMissing => TrayCapability::Unavailable {
                reason: "the tray item did not prove registration".into(),
            },
            ProofFact::Unknown { reason } => TrayCapability::Unknown {
                reason: Some(reason.into()),
            },
            ProofFact::Proved => unreachable!("not in this loop"),
        };
        assert_eq!(*policy.capability(), want, "{fact:?}: honest cache words");
        assert!(
            policy.take_reveal(),
            "{fact:?}: losing a live tray demands the reveal"
        );
        assert!(!policy.take_reveal(), "each demand is taken once");
    }
}

#[test]
fn the_cached_capability_stays_honest_across_ownership_stop_and_unimplemented() {
    // Ownership loss: an Available cache must drop with the permit.
    let mut policy = spawner();
    policy.refresh_requested();
    let permit = granted_permit(&mut policy);
    policy.set_ownership(Ownership::SecondInstance);
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unavailable {
            reason: "another instance owns the tray".into(),
        },
        "an ownership loss never leaves a stale Available cache"
    );
    assert!(
        !policy.admits(&permit),
        "the permit died with the ownership"
    );
    assert!(
        policy.take_reveal(),
        "the live tray's loss demands the reveal"
    );
    assert!(
        policy.close_check_requested().is_none(),
        "a second instance never checks"
    );

    // A stop says its own words, and nothing is granted ever again.
    let mut policy = spawner();
    let permit = granted_permit(&mut policy);
    policy.stop_requested();
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unavailable {
            reason: "the tray was stopped".into(),
        },
        "a stop never leaves a stale Available cache"
    );
    assert!(!policy.admits(&permit), "the permit died with the stop");
    assert!(policy.close_check_requested().is_none());
    policy.refresh_requested();
    assert!(policy.take_refresh().is_none());

    // An unimplemented platform maps to Unknown, never Unsupported, and
    // invalidates like any terminal fact.
    let mut policy = spawner();
    let permit = granted_permit(&mut policy);
    policy.platform_unimplemented("macos");
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unknown {
            reason: Some("the tray backend for macos is not implemented yet".into()),
        },
        "\"not implemented\" stays unknown; it is not \"impossible\""
    );
    assert!(!policy.admits(&permit), "the permit died with the fact");
    assert!(policy.take_reveal(), "a live tray lost to the fact reveals");
}

#[test]
fn a_fresh_close_check_grants_one_permit_and_refresh_proofs_never_mint_one() {
    let mut policy = spawner();

    // The coalesced refresh makes the tray available — and mints no
    // permit: cached success is informational, never a hide permission.
    policy.refresh_requested();
    let ticket = policy
        .take_refresh()
        .expect("the refresh batch earns a ticket");
    let reply = policy.proof(ticket, proved());
    assert!(reply.accepted);
    assert_eq!(*policy.capability(), TrayCapability::Available);
    assert!(
        reply.permit.is_none(),
        "a refresh proof never delivers a permit"
    );
    assert!(
        policy.close_check_requested().is_some(),
        "and the fresh close check is the only path to one"
    );

    // Each fresh requested close check delivers at most one permit, in
    // its own reply; the next close needs the next check.
    for _ in 0..2 {
        let ticket = policy
            .close_check_requested()
            .expect("eligible close check");
        let reply = policy.proof(ticket, proved());
        assert!(reply.accepted);
        let permit = reply
            .permit
            .expect("the fresh close check's proved fact delivers");
        assert!(policy.admits(&permit));
    }
}

#[test]
fn a_loss_invalidates_a_permit_already_queued_for_hide() {
    let mut policy = spawner();
    let permit = granted_permit(&mut policy);
    assert!(policy.admits(&permit), "queued and valid");

    // The watcher dies while the permit sits queued for the hide.
    policy.loss();
    assert!(
        !policy.admits(&permit),
        "the queued permit is refused at the immediate validation"
    );
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unavailable {
            reason: "the tray watcher was lost".into(),
        }
    );
    assert!(
        policy.take_reveal(),
        "the queued hide's tray was lost: reveal"
    );

    // Recovery stays observable: a fresh check re-proves at the new era.
    let ticket = policy
        .close_check_requested()
        .expect("eligible close check");
    let reply = policy.proof(ticket, proved());
    assert!(reply.accepted, "the fresh proof restores");
    assert!(
        reply.permit.is_some(),
        "a fresh close check delivers again after recovery"
    );
}

#[test]
fn every_relevant_loss_after_recovery_demands_the_reveal_again() {
    let mut policy = spawner();
    policy.admit_spawn(&host_ready());

    // No tray ever lived: nothing to reveal yet.
    policy.loss();
    assert!(!policy.take_reveal(), "no recovery, no reveal");

    // Fresh recovery, then a loss: the reveal is demanded.
    policy.refresh_requested();
    let ticket = policy.take_refresh().expect("eligible refresh check");
    policy.proof(ticket, proved());
    policy.loss();
    assert!(policy.take_reveal(), "the relevant loss reveals");

    // Fresh recovery again, then another loss: demanded again — never
    // one-shot.
    policy.refresh_requested();
    let ticket = policy.take_refresh().expect("eligible refresh check");
    policy.proof(ticket, proved());
    policy.loss();
    assert!(policy.take_reveal(), "every relevant loss reveals again");
    assert!(!policy.take_reveal(), "each demand is taken once");
}

#[test]
fn refresh_requests_coalesce_into_one_ticket() {
    let mut policy = spawner();
    policy.refresh_requested();
    policy.refresh_requested();
    policy.refresh_requested();
    let first = policy.take_refresh();
    assert!(first.is_some(), "the batch earns one ticket");
    assert!(
        policy.take_refresh().is_none(),
        "coalesced: no second ticket while one runs"
    );

    // A new ask after the check was answered earns a new ticket.
    let ticket = first.expect("the ticket");
    policy.proof(ticket, ProofFact::NoWatcher);
    policy.refresh_requested();
    assert!(
        policy.take_refresh().is_some(),
        "a new batch earns a new ticket"
    );
}

#[test]
fn an_unimplemented_os_maps_unknown_never_unsupported() {
    let mut policy = Policy::new();
    policy.platform_unimplemented("macos");
    assert_eq!(
        *policy.capability(),
        TrayCapability::Unknown {
            reason: Some("the tray backend for macos is not implemented yet".into()),
        },
        "\"not implemented\" stays unknown; it is not \"impossible\""
    );
}

#[test]
fn the_honest_default_seam_works_through_a_dyn_object() {
    // Constructed and called through the dyn object, exactly as the
    // Shell injects it — no generic Shell, no async_trait, no runtime
    // beyond the boxed ready future.
    let seam: Arc<dyn NativeSeam> = Arc::new(UnimplementedSeam::new());
    seam.set_presentation(presentation());
    assert_eq!(
        seam.cached_capability(),
        TrayCapability::Unknown { reason: None },
        "the stand-in starts honest: unknown, not unsupported"
    );
    let check = block_on(seam.fresh_close_check(Duration::from_millis(1)));
    assert!(
        !check.fact.proved(),
        "an unimplemented platform never claims a proof"
    );
    assert!(
        check.permit.is_none(),
        "the honest default never grants a permit"
    );
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the stand-in's own honest refusal is the asked check's settlement"
    );
    seam.stop_request();
    let after = block_on(seam.fresh_close_check(Duration::from_millis(1)));
    assert!(
        !after.fact.proved() && after.permit.is_none(),
        "and after the stop it stays exactly as honest"
    );
    assert_eq!(
        after.origin,
        CheckOrigin::Current,
        "and its provenance stays current for the ask it settles"
    );

    // The same contract behind a canned test seam: the owned
    // presentation reaches the implementor, and the boxed future is the
    // implementor's own.
    let canned = Arc::new(TestSeam {
        cached: TrayCapability::Available,
        fact: proved(),
        presentation_seen: Mutex::new(false),
    });
    let seam: Arc<dyn NativeSeam> = Arc::clone(&canned) as Arc<dyn NativeSeam>;
    seam.set_presentation(presentation());
    assert!(
        *canned.presentation_seen.lock().unwrap(),
        "the owned presentation reached the implementor"
    );
    assert_eq!(
        seam.cached_capability(),
        TrayCapability::Available,
        "the injected cached capability is the cache's word, not the policy's"
    );
    let check = block_on(seam.fresh_close_check(Duration::from_millis(1)));
    assert_eq!(check.fact, proved(), "the canned fact rides the contract");
    assert!(
        check.permit.is_none(),
        "the test seam itself grants nothing — permits come from the policy's proof"
    );
    assert_eq!(
        check.origin,
        CheckOrigin::Current,
        "the canned seam answers the asked check itself"
    );
}
