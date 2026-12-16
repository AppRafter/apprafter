// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1185's focused execute cases over the ONE recording rig: a valid
//! confirm re-verifies through the prepare's own gates and sends EXACTLY
//! ONE guarded status patch carrying the JUST-RE-VERIFIED uid and
//! resourceVersion; every moved world — wrong target, replaced plan, any
//! rewrite since the review (a moved resourceVersion), a phase no longer
//! the literal pending one, a vanished plan, a cancel — sends ZERO writes;
//! a 409 guard conflict, a pre-commit denial, a lost reply (answered by ONE
//! exact readback, never a re-send) and a door-refused write are each their
//! distinct typed fact; and no arm anywhere claims the controller executed
//! the migration. An unscripted write PANICS; no timing, no polling, no
//! cluster, no subprocess.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::super::{prepare_migration_approval, ApprovePrepared, NoMigrationApproval};
use super::{
    execute_migration_approval, MigrationApprovalFact, MigrationApproveExecuted,
    NoMigrationApprovalExecution,
};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{
    FakeKube, FakeReply, KubeApprovalPatched, KubeErrorKind, KubeGet, KubeList, KubeMigrationWrite,
    KubeRejectionPatched, KubeScope, KubeVersion,
};
use crate::target_ref::TargetRef;

/// A target that exists in a scratch store at resolution time — exactly how
/// a desktop tab binds its target. A second name below is the OTHER target,
/// for the wrong-target refusal.
fn target_ref(name: &str) -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: name.into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

/// The EXACT point GET the re-verification makes (the prepare's own read,
/// run again at the write's door).
fn plan_get() -> KubeGet<'static> {
    KubeGet {
        resource: "migrationplan",
        name: Some("shop-1"),
        scope: KubeScope::Namespace("shop"),
    }
}

/// The reviewed plan as the exact GET answers it. `uid`/`rv` are the
/// identity; `phase` is the plan's actual recorded phase (`None` leaves
/// `status` absent).
fn plan_object(uid: &str, rv: &str, phase: Option<&str>) -> Value {
    let mut plan = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "MigrationPlan",
        "metadata": {
            "name": "shop-1",
            "namespace": "shop",
            "uid": uid,
            "resourceVersion": rv,
            "creationTimestamp": "2026-10-16T09:00:00Z"
        },
        "spec": {
            "scope": { "type": "app" },
            "risks": { "classification": "data-migration" }
        }
    });
    if let Some(phase) = phase {
        plan["status"]["phase"] = json!(phase);
    }
    plan
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

/// The confirmed plan, prepared FOR REAL over `reads` — never hand-built,
/// so the payload is exactly what a caller holds after the confirm.
fn prepared(reads: &FakeKube, target: &TargetRef) -> super::super::ApprovePlanPayload {
    match prepare_migration_approval(reads, target, "shop", "shop-1", &CancellationToken::new())
        .expect("the confirm's prepare read failed")
    {
        ApprovePrepared::Ready { plan, .. } => plan.payload,
        other => panic!("expected a ready review, got {other:?}"),
    }
}

fn into_plan(
    payload: super::super::ApprovePlanPayload,
) -> crate::op::Plan<super::super::ApprovePlanPayload> {
    crate::op::Plan {
        class: crate::op::PlanClass::Bounded,
        title: "test".to_string(),
        changes: Vec::new(),
        payload,
    }
}

/// One recorded write with its full requested identity.
#[derive(Debug, Clone)]
struct PatchCall {
    name: String,
    namespace: String,
    uid: String,
    resource_version: String,
}

/// The recording substitute of the [`KubeMigrationWrite`] seam — the ONE
/// narrow DI seam this slice keeps, never a parallel manager: the READS go
/// to a real [`FakeKube`] (swappable, so the world can move between the
/// confirm's prepare and the execute's re-verification, and so the lost
/// reply's readback has its own answer), the WRITE is recorded with its
/// full requested identity before the queued verdict answers, and an
/// unscripted write PANICS.
struct ApprovalRig {
    reads: FakeKube,
    journal: Mutex<Vec<String>>,
    patches: Mutex<Vec<PatchCall>>,
    verdicts: Mutex<VecDeque<CoreResult<KubeApprovalPatched>>>,
    /// The answers a readback GET takes, in order, once a patch has been
    /// dispatched — the world the write left, staged per answer so a lost
    /// reply's ONE readback can differ from the world the review read
    /// (`Ok(None)` a gone plan, `Err` a failed read among them).
    readbacks: Mutex<VecDeque<CoreResult<Option<Value>>>>,
    /// The token to cancel once `after` reads have been journaled — the
    /// deterministic mid-re-verification cancel (no timing, no polling).
    cancel_after_read: Mutex<Option<(usize, CancellationToken)>>,
}

impl ApprovalRig {
    fn new(reads: FakeKube) -> Self {
        Self {
            reads,
            journal: Mutex::new(Vec::new()),
            patches: Mutex::new(Vec::new()),
            verdicts: Mutex::new(VecDeque::new()),
            readbacks: Mutex::new(VecDeque::new()),
            cancel_after_read: Mutex::new(None),
        }
    }

    fn queue(&self, verdict: CoreResult<KubeApprovalPatched>) {
        self.verdicts.lock().unwrap().push_back(verdict);
    }

    fn stage_readback(&self, answer: CoreResult<Option<Value>>) {
        self.readbacks.lock().unwrap().push_back(answer);
    }

    fn patches(&self) -> Vec<PatchCall> {
        self.patches.lock().unwrap().clone()
    }

    fn trace(&self) -> Vec<String> {
        self.journal.lock().unwrap().clone()
    }

    fn note_read(&self) {
        let mut journal = self.journal.lock().unwrap();
        journal.push("read".to_string());
        let count = journal.len();
        if let Some((after, token)) = self.cancel_after_read.lock().unwrap().clone() {
            if count == after {
                token.cancel();
            }
        }
    }

    fn executed(
        &self,
        target: &TargetRef,
        plan: crate::op::Plan<super::super::ApprovePlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<MigrationApproveExecuted> {
        execute_migration_approval(self, target, plan, cancel)
    }

    fn assert_zero_writes(&self) {
        assert!(self.patches().is_empty(), "{:?}", self.patches());
    }
}

impl crate::kube::Kube for ApprovalRig {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        let v = self.reads.server_version(cancel);
        self.note_read();
        v
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        // A GET after the write is the lost reply's ONE readback: it
        // answers from its own staged queue — the world the write left,
        // never the world the review read.
        if !self.patches.lock().unwrap().is_empty() {
            if let Some(answer) = self.readbacks.lock().unwrap().pop_front() {
                self.note_read();
                return answer;
            }
        }
        let v = self.reads.get(q, cancel);
        self.note_read();
        v
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        let v = self.reads.list(q, cancel);
        self.note_read();
        v
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        let v = self.reads.raw(path, cancel);
        self.note_read();
        v
    }
}

impl KubeMigrationWrite for ApprovalRig {
    fn patch_plan_approval(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeApprovalPatched> {
        self.patches.lock().unwrap().push(PatchCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
        });
        self.journal.lock().unwrap().push("patch".to_string());
        self.verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("a patch was dispatched with no scripted verdict")
    }

    fn patch_plan_rejection(
        &self,
        _name: &str,
        _namespace: &str,
        _uid: &str,
        _resource_version: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeRejectionPatched> {
        unreachable!("unexpected rejection patch on ApprovalRig")
    }
}

fn unwrap_refused(outcome: MigrationApproveExecuted) -> NoMigrationApprovalExecution {
    match outcome {
        MigrationApproveExecuted::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The shared happy world: the exact plan, pending, at its identity.
fn happy_reads(uid: &str, rv: &str) -> FakeKube {
    FakeKube::new().on_get(
        &plan_get(),
        out(&plan_object(uid, rv, Some("pending-approval"))),
    )
}

// ---- the valid confirm: exactly ONE write, the FRESH guards ----

/// A confirmed approval re-verifies and sends exactly ONE guarded status
/// patch: the trace is read, patch — nothing else — and the patch carries
/// the FRESH uid and resourceVersion the re-verification answered, with the
/// receipt naming the reviewed address, the run's own target, and the
/// write's fact `recorded` — the phase write CONFIRMED, and never a claim
/// that the controller executed anything.
#[test]
fn a_confirmed_approval_sends_exactly_one_freshly_guarded_patch() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    // The world has not moved since the review: the fresh identity IS the
    // held one, and the patch binds it.
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    rig.queue(Ok(KubeApprovalPatched::Recorded));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    let wire = serde_json::to_string(&outcome).unwrap();
    match outcome {
        MigrationApproveExecuted::Patched {
            target: run_target,
            namespace,
            name,
            approval,
        } => {
            assert_eq!(run_target.as_deref(), Some("cluster-x"));
            assert_eq!((namespace.as_str(), name.as_str()), ("shop", "shop-1"));
            assert_eq!(approval, MigrationApprovalFact::Recorded);
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    let calls = rig.patches();
    assert_eq!(calls.len(), 1, "exactly one write: {:?}", calls);
    assert_eq!(calls[0].name, "shop-1");
    assert_eq!(calls[0].namespace, "shop");
    assert_eq!(calls[0].uid, "uid-shop-1");
    assert_eq!(calls[0].resource_version, "420");
    assert_eq!(rig.trace(), ["read", "patch"], "{:?}", rig.trace());
    assert_eq!(
        rig.reads.calls(),
        [plan_get().args()],
        "exactly the one re-verification GET: {:?}",
        rig.reads.calls()
    );
    // The receipt's wire: the write's fact and the reviewed address, and
    // nowhere a claim of controller execution.
    assert!(wire.contains("\"approval\":\"recorded\""), "{wire}");
    assert!(
        !wire.contains("executing") && !wire.contains("completed"),
        "{wire}"
    );
}

// ---- every moved world sends ZERO writes ----

/// A plan rewritten since the review — the same uid, a moved
/// resourceVersion: any write, spec or status — is refused before any
/// write, and the caller prepares anew.
#[test]
fn a_rewrite_since_the_review_sends_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "421"));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert!(
        matches!(
            unwrap_refused(outcome),
            NoMigrationApprovalExecution::NoLongerAsReviewed { ref namespace, ref name }
                if namespace == "shop" && name == "shop-1"
        ),
        "a stale review is never executed"
    );
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
}

/// A same-named REPLACEMENT — a different uid — authorizes approving
/// nothing: refused before any write, even though its phase reads pending.
#[test]
fn a_same_named_replacement_sends_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-replaced", "420"));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert!(matches!(
        unwrap_refused(outcome),
        NoMigrationApprovalExecution::NoLongerAsReviewed { .. }
    ));
    rig.assert_zero_writes();
}

/// A plan whose fresh phase is no longer the literal pending one — decided
/// between the review and the confirm — refuses through the prepare's own
/// gate, with the observed value riding, and sends zero writes. A MISSING
/// phase is not pending either: no observed value rides.
#[test]
fn a_plan_no_longer_pending_refuses_with_what_it_now_records() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    // Decided: approved.
    let decided = plan_object("uid-shop-1", "420", Some("approved"));
    let reads = FakeKube::new().on_get(&plan_get(), out(&decided));
    let rig = ApprovalRig::new(reads);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match unwrap_refused(outcome) {
        NoMigrationApprovalExecution::ReviewRefused {
            why: NoMigrationApproval::NotPending { observed, .. },
        } => assert_eq!(observed.as_deref(), Some("approved")),
        other => panic!("expected not_pending with the observed phase, got {other:?}"),
    }
    rig.assert_zero_writes();
    // The status record gone entirely: refused, no observed value.
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let reads = FakeKube::new().on_get(&plan_get(), out(&plan_object("uid-shop-1", "420", None)));
    let rig = ApprovalRig::new(reads);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match unwrap_refused(outcome) {
        NoMigrationApprovalExecution::ReviewRefused {
            why: NoMigrationApproval::NotPending { observed, .. },
        } => assert_eq!(observed, None),
        other => panic!("expected not_pending with no observed value, got {other:?}"),
    }
    rig.assert_zero_writes();
}

/// A plan vanished from its exact address between the review and the
/// confirm refuses through the prepare's own gate and sends zero writes.
#[test]
fn a_vanished_plan_refuses_and_sends_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let reads = FakeKube::new().on_get(
        &plan_get(),
        FakeReply::Fail {
            exit: 1,
            stderr:
                "Error from server (NotFound): migrationplans.apprafter.io \"shop-1\" not found"
                    .to_string(),
        },
    );
    let rig = ApprovalRig::new(reads);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert!(matches!(
        unwrap_refused(outcome),
        NoMigrationApprovalExecution::ReviewRefused {
            why: NoMigrationApproval::Missing { .. }
        }
    ));
    rig.assert_zero_writes();
}

/// A plan carried from another connection is refused before any read — one
/// access never writes on another target's cluster — and the wrong-world
/// fake is never asked at all.
#[test]
fn a_wrong_target_plan_refuses_before_any_read() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    let outcome = rig
        .executed(
            &target_ref("cluster-y"),
            into_plan(held),
            &CancellationToken::new(),
        )
        .expect("the execute errored");
    assert!(matches!(
        unwrap_refused(outcome),
        NoMigrationApprovalExecution::WrongTarget { expected, carried }
            if expected == "cluster-y" && carried == "cluster-x"
    ));
    rig.assert_zero_writes();
    assert!(rig.trace().is_empty(), "{:?}", rig.trace());
}

/// A cancel that lands mid-re-verification gets no write even when the read
/// SUCCEEDED — the deterministic seam, no timing, no polling.
#[test]
fn a_cancel_during_the_reverification_sends_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    let token = CancellationToken::new();
    *rig.cancel_after_read.lock().unwrap() = Some((1, token.clone()));
    let error = rig
        .executed(&target, into_plan(held), &token)
        .expect_err("a cancel that landed mid-re-verification is the typed error");
    assert!(
        matches!(error, crate::error::CoreError::Cancelled),
        "{error:?}"
    );
    rig.assert_zero_writes();
}

// ---- the write's verdicts: each its own typed fact, no retry ----

/// A definitive 409 — the identity guards caught a replacement racing in
/// after the freshness read — is the conflicted fact: exactly ONE write,
/// never retried, never re-sent name-only.
#[test]
fn a_guard_conflict_is_the_conflicted_fact_with_no_retry() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    rig.queue(Ok(KubeApprovalPatched::Conflict));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(approval, MigrationApprovalFact::Conflict)
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1, "never retried: {:?}", rig.patches());
    assert_eq!(rig.trace(), ["read", "patch"], "{:?}", rig.trace());
}

/// A DEFINITIVE denied patch — the apiserver's own 403 Status reason — is
/// the refused fact with the classified kind alone: the write DENIAL,
/// surfaced, exactly ONE write, no retry, no server text.
#[test]
fn a_denied_patch_is_the_refused_fact_with_its_kind_and_no_retry() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    rig.queue(Ok(KubeApprovalPatched::Refused {
        kind: KubeErrorKind::Forbidden,
    }));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(rig.patches().len(), 1);
    let wire = serde_json::to_string(&outcome).unwrap();
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(
                approval,
                MigrationApprovalFact::Refused {
                    kind: KubeErrorKind::Forbidden
                }
            );
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert!(wire.contains("\"kind\":\"forbidden\""), "{wire}");
}

/// A lost reply is the honest uncertain fact, answered by ONE exact
/// readback — the plan as it stands NOW rides as the observation (`approved`
/// means the write DID land; `pending-approval` means it did not), the
/// observation is never folded into the write's verdict, and the patch is
/// NEVER re-sent.
#[test]
fn a_lost_reply_answers_uncertain_with_one_exact_readback_and_no_resend() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    // (a) The readback shows the write LANDED: uncertain, observed
    // `approved`, the resourceVersion the write itself moved.
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&plan_object("uid-shop-1", "420", Some("pending-approval"))),
    );
    let rig = ApprovalRig::new(reads);
    rig.queue(Ok(KubeApprovalPatched::Unknown));
    rig.stage_readback(Ok(Some(plan_object("uid-shop-1", "421", Some("approved")))));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(
                approval,
                MigrationApprovalFact::Unknown {
                    observed_phase: Some("approved".into())
                }
            );
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1, "never re-sent: {:?}", rig.patches());
    // The trace: the re-verification read, the write, the ONE readback.
    assert_eq!(rig.trace(), ["read", "patch", "read"], "{:?}", rig.trace());

    // (b) The readback shows the write did NOT land: uncertain, observed
    // `pending-approval` — the later observation, clearly a reading.
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&plan_object("uid-shop-1", "420", Some("pending-approval"))),
    );
    let rig = ApprovalRig::new(reads);
    rig.queue(Ok(KubeApprovalPatched::Unknown));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(
                approval,
                MigrationApprovalFact::Unknown {
                    observed_phase: Some("pending-approval".into())
                }
            );
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1);

    // (c) The readback itself answers nothing usable — the read fails: the
    // uncertainty stands with the observation OMITTED from the wire.
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&plan_object("uid-shop-1", "420", Some("pending-approval"))),
    );
    let rig = ApprovalRig::new(reads);
    rig.queue(Ok(KubeApprovalPatched::Unknown));
    rig.stage_readback(Err(crate::error::CoreError::Kube {
        kind: KubeErrorKind::Forbidden,
        detail: "the readback itself was denied".into(),
    }));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(rig.patches().len(), 1);
    let wire = serde_json::to_string(&outcome).unwrap();
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(
                approval,
                MigrationApprovalFact::Unknown {
                    observed_phase: None
                }
            );
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert!(!wire.contains("observedPhase"), "{wire}");
    assert_eq!(rig.patches().len(), 1);

    // (d) The readback answers a REPLACED plan: not this plan's phase —
    // the observation stays omitted, the uncertainty stands.
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let mut replaced = plan_object("uid-replaced", "999", Some("approved"));
    replaced["metadata"]["name"] = json!("shop-1");
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&plan_object("uid-shop-1", "420", Some("pending-approval"))),
    );
    let rig = ApprovalRig::new(reads);
    rig.queue(Ok(KubeApprovalPatched::Unknown));
    rig.stage_readback(Ok(Some(replaced)));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(
                approval,
                MigrationApprovalFact::Unknown {
                    observed_phase: None
                }
            );
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1);
}

/// A write refused at the transport's door (a cancel that landed first, a
/// refused tempfile) is the not-attempted fact — provably nothing ran, so
/// no readback is owed.
#[test]
fn a_door_refused_write_is_the_not_attempted_fact_with_no_readback() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("uid-shop-1", "420"), &target);
    let rig = ApprovalRig::new(happy_reads("uid-shop-1", "420"));
    rig.queue(Err(crate::error::CoreError::Cancelled));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        MigrationApproveExecuted::Patched { approval, .. } => {
            assert_eq!(approval, MigrationApprovalFact::NotAttempted);
        }
        other => panic!("expected Patched, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1);
    assert_eq!(
        rig.trace(),
        ["read", "patch"],
        "no readback owed: {:?}",
        rig.trace()
    );
}
