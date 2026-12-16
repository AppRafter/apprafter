// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1121's focused execute cases over the ONE recording rig: a valid
//! confirm sends EXACTLY ONE guarded sparse release apply carrying the
//! JUST-RE-VERIFIED uid and resourceVersion (the fake's answer moves its
//! resourceVersion between the confirm's prepare and the execute's
//! re-verification, and the write must carry the fresh one); every moved-
//! world refusal — wrong target, replaced registration, replaced CR, moved
//! pin (including a secret that redacts identically on the wire), moved or
//! vanished or newly appearing tag, a same-name Update co-claim, extra pin-
//! manager fields, a bundle grown ambiguous, a drifted sole default — and
//! every cancel sends ZERO writes; a genuinely absent pin is the honest
//! already-unpinned answer with zero writes, never a successful release;
//! and a 403, a late-replacement conflict, a lost answer and a door-refused
//! write are each their distinct typed fact with NO retry. The material
//! comparison runs over the PRIVATE payload values, never the redacted wire
//! text. An unscripted write PANICS; no timing, no polling, no cluster, no
//! subprocess.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::super::{prepare_unpin, NoUnpinPlan, UnpinPlanPayload, UnpinPrepared};
use super::{execute_unpin, NoUnpinExecution, UnpinExecuted, UnpinReleaseFact};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    workload_cr_managed_fields_args, FakeKube, FakeReply, KubeGet, KubePinReleased, KubeScope,
    KubeUnpinWrite,
};
use crate::rollup::ARGOCD_NAMESPACE;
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
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

/// The EXACT registration GET the re-verification makes (the prepare's own
/// read, run again at the write's door).
fn reg_get() -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

/// The EXACT managed-fields CR read the re-verification makes.
fn cr_read_argv(name: &str, namespace: &str) -> Vec<String> {
    workload_cr_managed_fields_args(name, namespace)
}

/// The visible managed registration: uid/rv carried, the pinned apps
/// project, and the caller's `status.resources`.
fn registration(uid: &str, rv: &str, resources: Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "shop-prod",
            "namespace": "argocd",
            "uid": uid,
            "resourceVersion": rv,
            "labels": { "apprafter.io/managed-by": "apprafter" }
        },
        "spec": {
            "project": "apps",
            "source": { "targetRevision": "main" },
            "destination": { "namespace": "shop", "server": "https://cluster.example" }
        },
        "status": { "resources": resources }
    })
}

/// One `apprafter.io/Application` workload entry of `status.resources[]`.
fn workload_entry(name: &str, namespace: Option<&str>) -> Value {
    let mut entry = json!({
        "group": "apprafter.io",
        "kind": "Application",
        "name": name,
        "version": "v1alpha1"
    });
    if let Some(ns) = namespace {
        entry["namespace"] = json!(ns);
    }
    entry
}

/// One managedFields entry — the pin manager's MAIN-resource `Apply` entry
/// (the exact triple the release apply acts as), carrying the `.` self
/// markers on every map the sparse document names plus the two pin keys.
fn pin_manager_entry() -> Value {
    json!({
        "manager": "apprafter-cli-pin",
        "operation": "Apply",
        "fieldsV1": {
            "f:metadata": { "f:annotations": {
                ".": {},
                "f:apprafter.io/image-pin": {},
                "f:apprafter.io/image-pinned-at": {},
            }}
        }
    })
}

/// The pin manager's own fields one level wider — an entry claiming a pin
/// annotation through a MAIN-resource non-Apply operation BESIDE the valid
/// `Apply` entry: the release apply cannot relinquish this one, and the
/// fresh review must refuse it.
fn update_co_claim_entry() -> Value {
    json!({
        "manager": "apprafter-cli-pin",
        "operation": "Update",
        "fieldsV1": {
            "f:metadata": { "f:annotations": {
                "f:apprafter.io/image-pin": {},
            }}
        }
    })
}

/// The workload's AppRafter Application CR: the pin annotation, the tag the
/// workload resumes following, and `managed` as the ACTUAL
/// `metadata.managedFields` (`Value::Null` leaves the key absent).
fn workload_cr(uid: &str, rv: &str, pin: Value, tag: Option<&str>, managed: Value) -> Value {
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "web",
            "namespace": "shop",
            "uid": uid,
            "resourceVersion": rv
        },
        "status": { "phase": "Ready" }
    });
    if !pin.is_null() {
        cr["metadata"]["annotations"] = json!({ "apprafter.io/image-pin": pin });
    }
    if let Some(tag) = tag {
        cr["status"]["image"] = json!({ "tag": tag });
    }
    if !managed.is_null() {
        cr["metadata"]["managedFields"] = managed;
    }
    cr
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

/// The confirmed plan, prepared FOR REAL over `reads` — never hand-built,
/// so the payload is exactly what a caller holds after the confirm.
fn prepared(reads: &FakeKube, target: &TargetRef, pick: Option<&str>) -> UnpinPlanPayload {
    match prepare_unpin(reads, target, "shop-prod", pick, &CancellationToken::new())
        .expect("the confirm's prepare read failed")
    {
        UnpinPrepared::Ready { plan, .. } => plan.payload,
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

fn into_plan(payload: UnpinPlanPayload) -> crate::op::Plan<UnpinPlanPayload> {
    crate::op::Plan {
        class: crate::op::PlanClass::Bounded,
        title: "test".to_string(),
        changes: Vec::new(),
        payload,
    }
}

/// One recorded write with its full requested identity.
#[derive(Debug, Clone)]
struct UnpinCall {
    name: String,
    namespace: String,
    uid: String,
    resource_version: String,
}

/// The recording substitute of the [`KubeUnpinWrite`] seam — the ONE narrow
/// DI seam this slice keeps, never a parallel manager: the READS go to a
/// real [`FakeKube`] (swappable, so the world can move between the
/// confirm's prepare and the execute's re-verification), the WRITE is
/// recorded with its full requested identity before the queued verdict
/// answers, and an unscripted write PANICS.
struct UnpinRig {
    reads: FakeKube,
    journal: Mutex<Vec<String>>,
    unpins: Mutex<Vec<UnpinCall>>,
    verdicts: Mutex<VecDeque<CoreResult<KubePinReleased>>>,
    /// The token to cancel once `after` reads have been journaled — the
    /// deterministic mid-re-verification cancel (no timing, no polling).
    cancel_after_read: Mutex<Option<(usize, CancellationToken)>>,
}

impl UnpinRig {
    fn new(reads: FakeKube) -> Self {
        Self {
            reads,
            journal: Mutex::new(Vec::new()),
            unpins: Mutex::new(Vec::new()),
            verdicts: Mutex::new(VecDeque::new()),
            cancel_after_read: Mutex::new(None),
        }
    }

    fn queue(&self, verdict: CoreResult<KubePinReleased>) {
        self.verdicts.lock().unwrap().push_back(verdict);
    }

    fn unpins(&self) -> Vec<UnpinCall> {
        self.unpins.lock().unwrap().clone()
    }

    fn trace(&self) -> Vec<String> {
        self.journal.lock().unwrap().clone()
    }

    /// Every read call the inner fake answered, in order — the argv-level
    /// audit the journal cannot give (the CR read rides the
    /// `rollback_reads` seam straight to the fake, exactly as it rides the
    /// real transport).
    fn read_calls(&self) -> Vec<Vec<String>> {
        self.reads.calls()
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
        plan: crate::op::Plan<UnpinPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<UnpinExecuted> {
        execute_unpin(self, target, plan, cancel)
    }

    fn assert_zero_writes(&self) {
        assert!(self.unpins().is_empty(), "{:?}", self.unpins());
    }
}

impl crate::kube::Kube for UnpinRig {
    fn rollback_reads(&self) -> Option<&dyn crate::kube::KubeRollback> {
        Some(&self.reads)
    }

    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<crate::kube::KubeVersion> {
        let v = self.reads.server_version(cancel);
        self.note_read();
        v
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let v = self.reads.get(q, cancel);
        self.note_read();
        v
    }

    fn list(
        &self,
        q: &crate::kube::KubeList<'_>,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<Value>> {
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

impl KubeUnpinWrite for UnpinRig {
    fn apply_workload_unpin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubePinReleased> {
        self.unpins.lock().unwrap().push(UnpinCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
        });
        self.journal.lock().unwrap().push("unpin".to_string());
        self.verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("an unpin was dispatched with no scripted verdict")
    }
}

fn unwrap_refused(outcome: UnpinExecuted) -> NoUnpinExecution {
    match outcome {
        UnpinExecuted::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The shared happy world: a sole workload `web` in `shop`, its CR pinned
/// and properly owned, the tag recorded. `cr_rv` is the answer's
/// resourceVersion — the second rig below swaps it to prove the write
/// carries the FRESH one.
fn happy_reads(cr_rv: &str) -> FakeKube {
    FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                cr_rv,
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry()]),
            )),
        )
}

// ---- the valid confirm: exactly ONE write, the FRESH guards ----

/// A confirmed explicit pick re-verifies and sends exactly ONE release: the
/// trace is read, read, unpin — nothing else — and the document's guards
/// carry the FRESH uid and resourceVersion the re-verification answered
/// (the fake's CR moved 3010 → 3050 between the confirm and the execute),
/// with the pin value and tag unchanged.
#[test]
fn a_confirmed_selected_workload_sends_exactly_one_freshly_guarded_release() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3050"));
    rig.queue(Ok(KubePinReleased::Released));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        UnpinExecuted::Released {
            application,
            target,
            workload,
            namespace,
            release,
        } => {
            assert_eq!(application, "shop-prod");
            // The receipt names the run's own target (WI-1168).
            assert_eq!(target.as_deref(), Some("cluster-x"));
            assert_eq!(workload, "web");
            assert_eq!(namespace, "shop");
            assert_eq!(release, UnpinReleaseFact::Requested);
        }
        other => panic!("expected Released, got {other:?}"),
    }
    let calls = rig.unpins();
    assert_eq!(calls.len(), 1, "exactly one write: {:?}", calls);
    assert_eq!(calls[0].name, "web");
    assert_eq!(calls[0].namespace, "shop");
    assert_eq!(calls[0].uid, "cr-uid-web");
    assert_eq!(
        calls[0].resource_version, "3050",
        "the FRESH resourceVersion"
    );
    assert_eq!(rig.trace(), ["read", "unpin"], "{:?}", rig.trace());
    assert_eq!(
        rig.read_calls(),
        [reg_get().args(), cr_read_argv("web", "shop")],
        "exactly the two re-verification GETs: {:?}",
        rig.read_calls()
    );
}

/// An unnamed pick on a sole bundle re-verifies the SAME sole default and
/// releases it — no second workload read, no re-guess.
#[test]
fn a_confirmed_sole_default_reverifies_and_releases_without_a_pick() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, None);
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Ok(KubePinReleased::Released));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert!(matches!(
        outcome,
        UnpinExecuted::Released {
            release: UnpinReleaseFact::Requested,
            ..
        }
    ));
    let calls = rig.unpins();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "web");
    assert_eq!(calls[0].uid, "cr-uid-web");
}

// ---- the refusals that send ZERO writes ----

/// A plan prepared on another target refuses BEFORE any read: one access
/// never writes on another target's cluster.
#[test]
fn a_plan_from_another_target_refuses_before_any_read() {
    let held = prepared(&happy_reads("3010"), &target_ref("cluster-x"), Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    let outcome = rig
        .executed(
            &target_ref("cluster-y"),
            into_plan(held),
            &CancellationToken::new(),
        )
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::WrongTarget {
            expected: "cluster-y".to_string(),
            carried: "cluster-x".to_string(),
        }
    );
    assert_eq!(rig.trace(), Vec::<String>::new());
    rig.assert_zero_writes();
}

/// A same-named RECREATED registration (its apiserver uid moved) authorizes
/// releasing nothing: the fresh review may even answer Ready — the uid
/// comparison refuses it.
#[test]
fn a_replaced_registration_refuses_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-OTHER",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry()]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "shop-prod".to_string(),
        }
    );
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
    assert_eq!(
        rig.read_calls(),
        [reg_get().args(), cr_read_argv("web", "shop")],
        "both re-verification GETs ran, no follow-up: {:?}",
        rig.read_calls()
    );
}

/// A same-named replaced workload CR (its uid moved) is refused, never
/// released over.
#[test]
fn a_replaced_cr_refuses_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-OTHER",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry()]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "web".to_string(),
        }
    );
    rig.assert_zero_writes();
}

/// A pin that moved after the review is a changed material fact — compared
/// through the PRIVATE payload values, never the redacted wire text: these
/// two pins redact to the same `<redacted>` on the scope, and still refuse.
#[test]
fn a_pin_whose_secret_changed_under_an_identical_redaction_refuses() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa?token=OTHER"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry()]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "web".to_string(),
        }
    );
    rig.assert_zero_writes();
}

/// A plainly moved pin refuses with zero writes.
#[test]
fn a_moved_pin_refuses_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:bbb"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry()]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "web".to_string(),
        }
    );
    rig.assert_zero_writes();
}

/// The tag as reviewed is part of the confirmation — a moved tag, a
/// vanished one and a newly appearing one each refuse with zero writes
/// (`None` staying `None` is the only unchanged shape).
#[test]
fn a_moved_vanished_or_newly_appearing_tag_refuses_with_zero_writes() {
    for (held_tag, fresh_tag, label) in [
        (
            Some("ghcr.io/acme/web:latest"),
            Some("ghcr.io/acme/web:v2"),
            "moved",
        ),
        (Some("ghcr.io/acme/web:latest"), None, "vanished"),
        (None, Some("ghcr.io/acme/web:v2"), "appeared"),
    ] {
        let target = target_ref("cluster-x");
        let held = prepared(&reads_with_tag(held_tag), &target, Some("web"));
        let rig = UnpinRig::new(reads_with_tag(fresh_tag));
        let outcome = rig
            .executed(&target, into_plan(held), &CancellationToken::new())
            .expect("the execute errored");
        assert_eq!(
            unwrap_refused(outcome),
            NoUnpinExecution::NoLongerAsReviewed {
                about: "web".to_string(),
            },
            "{label}"
        );
        rig.assert_zero_writes();
    }
}

/// The happy world with the CR's tag bent: everything else identical.
fn reads_with_tag(tag: Option<&str>) -> FakeKube {
    FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa"),
                tag,
                json!([pin_manager_entry()]),
            )),
        )
}

/// A same-name MAIN `Update` entry claiming the pin annotation BESIDE the
/// manager's own matching `Apply` entry appears after the confirm: the
/// fresh review refuses (`UnrelinquishablePin`) and nothing is written —
/// the release apply could not relinquish that entry's claim.
#[test]
fn a_same_name_update_co_claim_refuses_through_the_review_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("ghcr.io/acme/web:latest"),
                json!([pin_manager_entry(), update_co_claim_entry()]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::ReviewRefused {
            why: NoUnpinPlan::UnrelinquishablePin {
                workload: "web".to_string(),
            },
        }
    );
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
    assert_eq!(
        rig.read_calls(),
        [reg_get().args(), cr_read_argv("web", "shop")],
        "both re-verification GETs ran, no follow-up: {:?}",
        rig.read_calls()
    );
}

/// The pin manager grew a claim on a field beyond the two annotations: the
/// fresh review refuses (`ExtraPinManagerFields`) and nothing is written —
/// the sparse apply would prune that field too.
#[test]
fn extra_pin_manager_fields_refuse_through_the_review_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let mut widened = pin_manager_entry();
    widened["fieldsV1"]["f:spec"] = json!({ "f:somethingElse": {} });
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("ghcr.io/acme/web:latest"),
                json!([widened]),
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::ReviewRefused {
            why: NoUnpinPlan::ExtraPinManagerFields {
                workload: "web".to_string(),
            },
        }
    );
    rig.assert_zero_writes();
}

/// A bundle that GREW after the confirm turns an unnamed sole pick into an
/// ambiguity: the fresh review refuses (`AmbiguousWorkload`) before any CR
/// read and nothing is written — never a first-of-many pick.
#[test]
fn a_bundle_grown_ambiguous_refuses_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, None);
    let fresh_world = FakeKube::new().on_get(
        &reg_get(),
        out(&registration(
            "argocd-uid-shop-prod",
            "101",
            json!([
                workload_entry("web", Some("shop")),
                workload_entry("api", Some("shop")),
            ]),
        )),
    );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::ReviewRefused {
            why: NoUnpinPlan::AmbiguousWorkload {
                candidates: vec!["web".to_string(), "api".to_string()],
            },
        }
    );
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
}

/// A genuinely absent pin at the fresh read is the honest ALREADY-UNPINNED
/// answer — zero writes, never a successful release.
#[test]
fn a_genuinely_absent_pin_is_already_unpinned_with_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                Value::Null,
                None,
                Value::Null,
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        outcome,
        UnpinExecuted::AlreadyUnpinned {
            application: "shop-prod".to_string(),
            target: Some("cluster-x".to_string()),
            workload: "web".to_string(),
            namespace: "shop".to_string(),
        }
    );
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
    assert_eq!(
        rig.read_calls(),
        [reg_get().args(), cr_read_argv("web", "shop")],
        "both re-verification GETs ran, no follow-up: {:?}",
        rig.read_calls()
    );
}

/// A sole default that drifted to a DIFFERENT workload (whose CR has no
/// pin) is a changed selection, not a no-op for somebody else's CR: the
/// fresh `AlreadyUnpinned` names another workload, and the execute refuses
/// instead of reporting it.
#[test]
fn a_drifted_sole_default_is_a_changed_selection_not_a_noop() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, None);
    let api_cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "api",
            "namespace": "shop",
            "uid": "cr-uid-api",
            "resourceVersion": "3010"
        }
    });
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("api", Some("shop"))]),
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&api_cr));
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "web".to_string(),
        }
    );
    rig.assert_zero_writes();
}

// ---- the no-pin observation must belong to the REVIEWED identities ----

/// A same-name REPLACED registration whose fresh CR carries no pin is a
/// changed world, never the already-unpinned no-op for the replacement's
/// object: refused, zero writes.
#[test]
fn a_replaced_registrations_no_pin_observation_is_not_a_noop() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-OTHER",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                Value::Null,
                None,
                Value::Null,
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "shop-prod".to_string(),
        }
    );
    rig.assert_zero_writes();
    assert_eq!(
        rig.read_calls(),
        [reg_get().args(), cr_read_argv("web", "shop")],
        "no follow-up read: {:?}",
        rig.read_calls()
    );
}

/// A same-name REPLACED workload CR (its uid moved, the pin gone) is
/// refused, never reported as the reviewed workload's no-op: zero writes.
#[test]
fn a_replaced_crs_no_pin_observation_is_not_a_noop() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-OTHER",
                "3010",
                Value::Null,
                None,
                Value::Null,
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::NoLongerAsReviewed {
            about: "web".to_string(),
        }
    );
    rig.assert_zero_writes();
}

/// The target identity is checked BEFORE any read, even in a world whose
/// fresh answer would be a no-pin: the no-op observation can never bypass
/// it.
#[test]
fn a_no_pin_world_never_bypasses_the_target_check() {
    let held = prepared(&happy_reads("3010"), &target_ref("cluster-x"), Some("web"));
    let rig = UnpinRig::new(FakeKube::new().on_get(
        &reg_get(),
        out(&registration(
            "argocd-uid-OTHER",
            "101",
            json!([workload_entry("web", Some("shop"))]),
        )),
    ));
    let outcome = rig
        .executed(
            &target_ref("cluster-y"),
            into_plan(held),
            &CancellationToken::new(),
        )
        .expect("the execute errored");
    assert_eq!(
        unwrap_refused(outcome),
        NoUnpinExecution::WrongTarget {
            expected: "cluster-y".to_string(),
            carried: "cluster-x".to_string(),
        }
    );
    assert_eq!(rig.trace(), Vec::<String>::new());
    rig.assert_zero_writes();
}

/// The genuine no-op on the SAME two uids stays the honest answer — a
/// resourceVersion that moved alone is not a divergence — and its PUBLIC
/// shapes are byte-for-byte the accepted no-op: the prepare arm carries
/// the workload and namespace and NOTHING else, the execute arm the
/// application, workload and namespace — no uid, no resourceVersion, no
/// internal envelope, on either wire.
#[test]
fn the_public_noop_shapes_are_unchanged_and_carry_no_identity() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    // Same two uids, moved CR resourceVersion, no pin anywhere.
    let fresh_world = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3050",
                Value::Null,
                None,
                Value::Null,
            )),
        );
    let rig = UnpinRig::new(fresh_world);
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    assert_eq!(
        outcome,
        UnpinExecuted::AlreadyUnpinned {
            application: "shop-prod".to_string(),
            target: Some("cluster-x".to_string()),
            workload: "web".to_string(),
            namespace: "shop".to_string(),
        }
    );
    rig.assert_zero_writes();
    // The PUBLIC prepare arm, serialised: exactly the accepted no-op
    // shape — the private identities the inner result carried never
    // surface.
    let noop_reads = FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(
                "argocd-uid-shop-prod",
                "101",
                json!([workload_entry("web", Some("shop"))]),
            )),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "cr-uid-web",
                "3010",
                Value::Null,
                None,
                Value::Null,
            )),
        );
    let public = prepare_unpin(
        &noop_reads,
        &target,
        "shop-prod",
        Some("web"),
        &CancellationToken::new(),
    )
    .expect("the prepare read failed");
    assert_eq!(
        serde_json::to_string(&public).unwrap(),
        r#"{"prepare":"already_unpinned","workload":"web","namespace":"shop"}"#
    );
    // The PUBLIC execute arm, serialised: exactly the honest no-op, now
    // with the run's own target (WI-1168) — a name and the access's target,
    // still no identity fact.
    assert_eq!(
        serde_json::to_string(&outcome).unwrap(),
        r#"{"unpin":"already_unpinned","application":"shop-prod","target":"cluster-x","workload":"web","namespace":"shop"}"#
    );
}

// ---- the cancels that send ZERO writes ----

/// A cancel that landed before the execute is the typed error — nothing
/// read, nothing dispatched.
#[test]
fn a_pre_cancelled_token_reads_and_writes_nothing() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    let cancel = CancellationToken::new();
    cancel.cancel();
    match rig.executed(&target, into_plan(held), &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert_eq!(rig.trace(), Vec::<String>::new());
    rig.assert_zero_writes();
}

/// A cancel that lands between the re-verification's two reads stops the
/// execute with zero writes even though the first read SUCCEEDED.
#[test]
fn a_cancel_during_the_reverification_sends_zero_writes() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    *rig.cancel_after_read.lock().unwrap() = Some((1, CancellationToken::new()));
    let cancel = match &*rig.cancel_after_read.lock().unwrap() {
        Some((_, token)) => token.clone(),
        None => unreachable!(),
    };
    match rig.executed(&target, into_plan(held), &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    rig.assert_zero_writes();
    assert_eq!(rig.trace(), ["read"], "{:?}", rig.trace());
    // The cancelled CR read never completed: only the registration GET was
    // answered.
    assert_eq!(
        rig.read_calls(),
        [reg_get().args()],
        "the cancelled CR read never answered: {:?}",
        rig.read_calls()
    );
}

// ---- the write's typed facts, never a retry ----

/// The apiserver's 403 is its own typed fact: refused before any commit,
/// exactly one write, no retry.
#[test]
fn a_forbidden_write_is_its_typed_fact_never_a_retry() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Ok(KubePinReleased::Refused {
        kind: crate::kube::KubeErrorKind::Forbidden,
    }));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        UnpinExecuted::Released { release, .. } => {
            assert_eq!(
                release,
                UnpinReleaseFact::Refused {
                    kind: crate::kube::KubeErrorKind::Forbidden
                }
            );
        }
        other => panic!("expected Released-with-fact, got {other:?}"),
    }
    assert_eq!(rig.unpins().len(), 1, "no retry after a 403");
}

/// A late replacement the document's guards caught on the wire is the
/// definitive conflict fact: exactly one write, no retry, no re-send.
#[test]
fn a_late_replacement_conflict_is_its_typed_fact_never_a_retry() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Ok(KubePinReleased::Conflict));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        UnpinExecuted::Released { release, .. } => {
            assert_eq!(release, UnpinReleaseFact::Conflict);
        }
        other => panic!("expected Released-with-fact, got {other:?}"),
    }
    assert_eq!(rig.unpins().len(), 1, "no retry after a conflict");
}

/// A lost answer is the truthful unknown: exactly one write, no retry, no
/// claimed completion.
#[test]
fn a_lost_answer_is_unknown_never_a_retry() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Ok(KubePinReleased::Unknown));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        UnpinExecuted::Released { release, .. } => {
            assert_eq!(release, UnpinReleaseFact::Unknown);
        }
        other => panic!("expected Released-with-fact, got {other:?}"),
    }
    assert_eq!(rig.unpins().len(), 1, "no retry after an unknown");
}

/// A write refused at the transport's door — before anything was provably
/// dispatched — is the `NotAttempted` fact, not a verdict from the server.
#[test]
fn a_door_refused_write_is_not_attempted() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Err(CoreError::Kube {
        kind: crate::kube::KubeErrorKind::Other,
        detail: "rollback refused before dispatch: the marker refused".to_string(),
    }));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    match outcome {
        UnpinExecuted::Released { release, .. } => {
            assert_eq!(release, UnpinReleaseFact::NotAttempted);
        }
        other => panic!("expected Released-with-fact, got {other:?}"),
    }
    assert_eq!(rig.unpins().len(), 1);
}

/// The outcome is the honest receipt: names and classified kinds only — no
/// uid, no resourceVersion, no managedFields, no server text ever rides on
/// it.
#[test]
fn the_outcome_carries_no_identity_or_server_text() {
    let target = target_ref("cluster-x");
    let held = prepared(&happy_reads("3010"), &target, Some("web"));
    let rig = UnpinRig::new(happy_reads("3010"));
    rig.queue(Ok(KubePinReleased::Released));
    let outcome = rig
        .executed(&target, into_plan(held), &CancellationToken::new())
        .expect("the execute errored");
    let wire = serde_json::to_string(&outcome).unwrap();
    assert!(!wire.contains("uid"), "uid on the wire: {wire}");
    assert!(
        !wire.contains("resourceVersion"),
        "resourceVersion on the wire: {wire}"
    );
    assert!(
        !wire.contains("managedFields"),
        "managedFields on the wire: {wire}"
    );
    assert!(
        !wire.contains("sha256"),
        "the pin value leaked onto the wire: {wire}"
    );
}
