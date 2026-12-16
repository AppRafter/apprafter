// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1114's focused execute cases over the ONE recording rig: a valid
//! confirm sends EXACTLY ONE write — the Git arm's conditional patch or the
//! pin arm's guarded apply — carrying the JUST-REVERIFIED uid and
//! resourceVersion (the fake's answer moves its resourceVersion between the
//! confirm and the execute, and the write must carry the fresh one); every
//! moved-world refusal — wrong target, replaced registration, switched arm,
//! changed history/previous, changed current revision, changed scope
//! membership or measurability, changed pin ownership, a pin manager that
//! owns extra fields — and every cancel sends ZERO writes; a reordered
//! tracked set is NOT a divergence; and a conflicted, lost or not-attempted
//! write is its typed fact with NO retry. The pin fixtures carry the
//! standard FieldsV1 `.` self markers (the production shape) beside the pin
//! keys: the sparse-apply guard must accept them and refuse only a REAL
//! extra field. An unscripted write PANICS; no timing, no polling, no
//! cluster, no subprocess.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{
    execute_rollback, NoRollbackExecution, PinApplyFact, RevisionPatchFact, RollbackExecuted,
};
use crate::apps::rollback::prepare::{prepare_rollback, NoRollbackPlan, RollbackRequest};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    workload_cr_managed_fields_args, FakeKube, FakeReply, KubeGet, KubePinApplied,
    KubeRevisionPatched, KubeRollback, KubeRollbackWrite, KubeScope,
};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// A canonical digest the explicit-digest cases pin to.
const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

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

/// The EXACT registration GET the prepare makes (confirm and re-verify
/// alike).
fn reg_get() -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

/// The EXACT managed-fields CR read the pin makes.
fn cr_read_argv() -> Vec<String> {
    workload_cr_managed_fields_args("api", "shop")
}

/// The visible managed registration: uid/rv carried, the pinned apps
/// project, `targetRevision`, a three-entry history (previous = `bbbbbbb`)
/// and the caller's `status.resources`.
fn reg(uid: &str, rv: &str, resources: Value, target_revision: &str, history: Value) -> Value {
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
            "source": { "targetRevision": target_revision },
            "destination": { "namespace": "shop", "server": "https://cluster.example" }
        },
        "status": { "resources": resources, "history": history }
    })
}

fn history(revisions: &[&str]) -> Value {
    Value::Array(
        revisions
            .iter()
            .enumerate()
            .map(|(i, r)| json!({ "id": i + 1, "revision": r }))
            .collect(),
    )
}

/// The default inventory: two workloads, both placed in `shop`.
fn two_workloads() -> Value {
    json!([
        { "group": "apprafter.io", "kind": "Application", "name": "api", "namespace": "shop",
          "version": "v1alpha1" },
        { "group": "apprafter.io", "kind": "Application", "name": "web", "namespace": "shop",
          "version": "v1alpha1" }
    ])
}

/// The workload's AppRafter Application CR: resolved/retained image facts
/// the classifier reads, and `managed` as the ACTUAL `metadata.managedFields`
/// (`Value::Null` leaves the key absent).
fn pin_cr(uid: &str, rv: &str, previous: Option<&str>, managed: Value) -> Value {
    let mut image = json!({ "resolved": "ghcr.io/acme/web:latest",
                            "tag": "ghcr.io/acme/web:latest" });
    if let Some(prev) = previous {
        image["previous"] = json!({ "resolved": prev, "tag": "ghcr.io/acme/web:latest" });
    }
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": "api", "namespace": "shop", "uid": uid, "resourceVersion": rv },
        "status": { "phase": "Ready", "image": image }
    });
    if !managed.is_null() {
        cr["metadata"]["managedFields"] = managed;
    }
    cr
}

/// The pin manager's entries EXACTLY as the apiserver writes them after OUR
/// pin apply: the empty `.` self markers on the maps the sparse document
/// names, beside the two pin keys — the production shape that must NOT read
/// as a prunable field.
fn pin_marker_managed() -> Value {
    json!([
        { "manager": "apprafter-cli-pin", "operation": "Apply", "fieldsV1": {
            "f:metadata": { "f:annotations": {
                ".": {},
                "f:apprafter.io/image-pin": {},
                "f:apprafter.io/image-pinned-at": {},
            }}
        }}
    ])
}

/// The pin manager owning a REAL extra field — the sparse apply would prune
/// it, so the executor refuses.
fn pin_manager_extra_field() -> Value {
    let mut fields = pin_marker_managed();
    fields[0]["fieldsV1"]["f:spec"] = json!({ "f:somethingElse": {} });
    fields
}

/// An Argo-CD-shaped manager owning the pin annotation.
fn argo_pin_managed() -> Value {
    json!([
        { "manager": "argocd-application-controller", "operation": "Update", "fieldsV1": {
            "f:metadata": { "f:annotations": {
                ".": {},
                "f:apprafter.io/image-pin": {},
            }}
        }}
    ])
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

fn req(to: Option<&str>, workload: Option<&str>) -> RollbackRequest {
    RollbackRequest {
        to: to.map(str::to_string),
        workload: workload.map(str::to_string),
    }
}

/// One recorded write with its full requested identity.
#[derive(Debug, Clone)]
struct PatchCall {
    name: String,
    uid: String,
    resource_version: String,
    revision: String,
}

#[derive(Debug, Clone)]
struct PinCall {
    name: String,
    namespace: String,
    uid: String,
    resource_version: String,
    reference: String,
    at: String,
}

/// The recording substitute of the [`KubeRollbackWrite`] seam — the ONE
/// narrow DI seam this slice keeps, never a parallel manager: the READS go
/// to a real [`FakeKube`] (swappable, so the world can move between the
/// confirm's prepare and the execute's re-verification), every WRITE is
/// recorded with its full requested identity before the queued verdict
/// answers, and an unscripted write PANICS.
struct RollbackRig {
    reads: FakeKube,
    journal: Mutex<Vec<String>>,
    patches: Mutex<Vec<PatchCall>>,
    pins: Mutex<Vec<PinCall>>,
    patch_verdicts: Mutex<VecDeque<CoreResult<KubeRevisionPatched>>>,
    pin_verdicts: Mutex<VecDeque<CoreResult<KubePinApplied>>>,
    /// The token to cancel once `after` reads have been journaled — the
    /// deterministic mid-re-verification cancel (no timing, no polling).
    cancel_after_read: Mutex<Option<(usize, CancellationToken)>>,
}

impl RollbackRig {
    fn new(reads: FakeKube) -> Self {
        Self {
            reads,
            journal: Mutex::new(Vec::new()),
            patches: Mutex::new(Vec::new()),
            pins: Mutex::new(Vec::new()),
            patch_verdicts: Mutex::new(VecDeque::new()),
            pin_verdicts: Mutex::new(VecDeque::new()),
            cancel_after_read: Mutex::new(None),
        }
    }

    /// The world moves: the fresh re-verification answers from a DIFFERENT
    /// fake than the confirm's prepare did.
    fn swap_reads(&mut self, reads: FakeKube) {
        self.reads = reads;
    }

    fn queue_patch(&self, verdict: CoreResult<KubeRevisionPatched>) {
        self.patch_verdicts.lock().unwrap().push_back(verdict);
    }

    fn queue_pin(&self, verdict: CoreResult<KubePinApplied>) {
        self.pin_verdicts.lock().unwrap().push_back(verdict);
    }

    fn patches(&self) -> Vec<PatchCall> {
        self.patches.lock().unwrap().clone()
    }

    fn pins(&self) -> Vec<PinCall> {
        self.pins.lock().unwrap().clone()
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

    /// The confirmed plan, prepared FOR REAL over this rig's own reads —
    /// never hand-built, so the payload is exactly what a caller holds.
    fn prepared(
        &self,
        target: &TargetRef,
        selected: &str,
        request: RollbackRequest,
    ) -> crate::op::Plan<super::super::prepare::RollbackPlanPayload> {
        match prepare_rollback(self, target, selected, request, &CancellationToken::new())
            .expect("the prepare read failed")
        {
            crate::apps::rollback::prepare::RollbackPrepared::Ready { plan, .. } => *plan,
            other => panic!("expected a ready plan, got {other:?}"),
        }
    }

    fn executed(
        &self,
        target: &TargetRef,
        plan: crate::op::Plan<super::super::prepare::RollbackPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RollbackExecuted> {
        execute_rollback(self, target, plan, cancel)
    }

    fn assert_zero_writes(&self) {
        assert!(self.patches().is_empty(), "{:?}", self.patches());
        assert!(self.pins().is_empty(), "{:?}", self.pins());
    }
}

impl crate::kube::Kube for RollbackRig {
    fn rollback_reads(&self) -> Option<&dyn KubeRollback> {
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

impl KubeRollbackWrite for RollbackRig {
    fn patch_registration_target_revision(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        revision: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeRevisionPatched> {
        self.patches.lock().unwrap().push(PatchCall {
            name: name.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
            revision: revision.to_string(),
        });
        self.journal.lock().unwrap().push("patch".to_string());
        self.patch_verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("a patch was dispatched with no scripted verdict")
    }

    fn apply_workload_pin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        reference: &str,
        at: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubePinApplied> {
        self.pins.lock().unwrap().push(PinCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
            reference: reference.to_string(),
            at: at.to_string(),
        });
        self.journal.lock().unwrap().push("pin".to_string());
        self.pin_verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("a pin was dispatched with no scripted verdict")
    }
}

fn unwrap_refused(outcome: RollbackExecuted) -> NoRollbackExecution {
    match outcome {
        RollbackExecuted::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The shared happy Git world: an explicit `--to bbbbbbb` needs only the
/// registration GET. `rv` is the answer's resourceVersion — the second rig
/// below swaps it to prove the write carries the FRESH one.
fn git_rig(rv: &str) -> RollbackRig {
    RollbackRig::new(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            rv,
            two_workloads(),
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ))
}

/// The shared happy pin world: an explicit digest needs the registration
/// GET and the ONE managed-fields CR read, whose managedFields carry the
/// standard `.` self markers beside the pin keys.
fn pin_rig(cr_rv: &str) -> RollbackRig {
    RollbackRig::new(
        FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(
                cr_read_argv(),
                out(&pin_cr("cr-uid-api", cr_rv, None, pin_marker_managed())),
            ),
    )
}

/// A confirmed Git rollback re-verifies fresh (the registration's
/// resourceVersion moved between the confirm and the execute) and sends
/// EXACTLY ONE conditional patch carrying the FRESH identity — no pin, no
/// second write, the requested revision as reviewed.
#[test]
fn a_confirmed_git_rollback_sends_exactly_one_patch_with_the_fresh_identity() {
    let target = target_ref("cluster-x");
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    // The world moved: the registration's resourceVersion is now "102".
    rig.swap_reads(git_rig("102").reads);
    rig.queue_patch(Ok(KubeRevisionPatched::Patched));
    let outcome = rig
        .executed(&target, plan, &CancellationToken::new())
        .expect("the execute failed");
    match &outcome {
        RollbackExecuted::GitRevision {
            application,
            target,
            namespace,
            from,
            to,
            at,
            patch,
        } => {
            assert_eq!(
                (application.as_str(), from.as_str(), to.as_str()),
                ("shop-prod", "main", "bbbbbbb")
            );
            // The receipt names the run's own scope (WI-1168): the target it
            // acted on, and the one fixed namespace the patch addresses.
            assert_eq!(target.as_str(), "cluster-x");
            assert_eq!(namespace.as_str(), "argocd");
            assert_eq!(patch, &RevisionPatchFact::Requested);
            let stamp = chrono::DateTime::parse_from_rfc3339(at).expect("the run timestamp parses");
            assert_eq!(stamp.offset().local_minus_utc(), 0, "the stamp is UTC");
        }
        other => panic!("expected the Git outcome, got {other:?}"),
    }
    let patches = rig.patches();
    assert_eq!(patches.len(), 1, "exactly one write: {:?}", patches);
    assert_eq!(
        (
            patches[0].name.as_str(),
            patches[0].uid.as_str(),
            patches[0].resource_version.as_str(),
            patches[0].revision.as_str()
        ),
        ("shop-prod", "argocd-uid-shop-prod", "102", "bbbbbbb"),
        "the patch carries the FRESH uid/rv, never the confirmation-time rv"
    );
    // No cross-mode action: the Git arm never asks the pin write.
    assert!(rig.pins().is_empty());
    // Order: the confirming prepare's read, the re-verification's read,
    // then the one patch.
    assert_eq!(rig.trace(), vec!["read", "read", "patch"]);
    // The outcome wire carries no identity facts.
    let wire = serde_json::to_string(&outcome).unwrap();
    assert!(
        !wire.contains("uid") && !wire.contains("resourceVersion"),
        "{wire}"
    );
}

/// A confirmed pin rollback re-verifies fresh (the CR's resourceVersion
/// moved) and sends EXACTLY ONE guarded apply under the pin manager with
/// the ONE UTC stamp — the standard `.` self markers in the fresh answer
/// are the production shape and refuse NOTHING.
#[test]
fn a_confirmed_pin_rollback_sends_exactly_one_apply_with_the_fresh_identity() {
    let target = target_ref("cluster-x");
    let mut rig = pin_rig("300");
    let plan = rig.prepared(
        &target,
        "shop-prod",
        req(Some(&format!("sha256:{HEX}")), None),
    );
    rig.swap_reads(pin_rig("301").reads);
    rig.queue_pin(Ok(KubePinApplied::Pinned));
    let outcome = rig
        .executed(&target, plan, &CancellationToken::new())
        .expect("the execute failed");
    let at = match &outcome {
        RollbackExecuted::ImagePin {
            application,
            target,
            workload,
            namespace,
            current,
            reference,
            at,
            pin,
        } => {
            assert_eq!(
                (application.as_str(), workload.as_str(), namespace.as_str()),
                ("shop-prod", "api", "shop")
            );
            // The receipt names the run's own target (WI-1168).
            assert_eq!(target.as_str(), "cluster-x");
            assert_eq!(current, "ghcr.io/acme/web:latest");
            assert_eq!(reference.as_str(), format!("ghcr.io/acme/web@sha256:{HEX}"));
            assert_eq!(pin, &PinApplyFact::Pinned);
            at.clone()
        }
        other => panic!("expected the pin outcome, got {other:?}"),
    };
    let stamp = chrono::DateTime::parse_from_rfc3339(&at).expect("the stamp parses");
    assert_eq!(stamp.offset().local_minus_utc(), 0, "the stamp is UTC");
    let pins = rig.pins();
    assert_eq!(pins.len(), 1, "exactly one write: {:?}", pins);
    assert_eq!(
        (
            pins[0].name.as_str(),
            pins[0].namespace.as_str(),
            pins[0].uid.as_str(),
            pins[0].resource_version.as_str()
        ),
        ("api", "shop", "cr-uid-api", "301"),
        "the apply carries the FRESH uid/rv"
    );
    assert_eq!(
        pins[0].reference.as_str(),
        format!("ghcr.io/acme/web@sha256:{HEX}")
    );
    assert_eq!(pins[0].at, at, "the annotation carries the run's ONE stamp");
    // No cross-mode action: the pin arm never asks the patch.
    assert!(rig.patches().is_empty());
}

/// A reordered tracked set is STILL the reviewed set: the execute runs.
#[test]
fn a_reordered_tracked_set_is_still_the_reviewed_set() {
    let target = target_ref("cluster-x");
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    let reordered = json!([
        { "group": "apprafter.io", "kind": "Application", "name": "web", "namespace": "shop",
          "version": "v1alpha1" },
        { "group": "apprafter.io", "kind": "Application", "name": "api", "namespace": "shop",
          "version": "v1alpha1" }
    ]);
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            reordered,
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    rig.queue_patch(Ok(KubeRevisionPatched::Patched));
    let outcome = rig
        .executed(&target, plan, &CancellationToken::new())
        .expect("the execute failed");
    match outcome {
        RollbackExecuted::GitRevision { patch, .. } => {
            assert_eq!(patch, RevisionPatchFact::Requested)
        }
        other => panic!("a reorder must not refuse, got {other:?}"),
    }
    assert_eq!(rig.patches().len(), 1);
}

/// Every moved-world refusal sends ZERO writes — the table names the world
/// that moved and the refusal it must read as.
#[test]
fn the_world_moving_between_review_and_confirm_sends_no_writes() {
    let target = target_ref("cluster-x");
    let other_target = target_ref("cluster-y");

    // (a) The plan was prepared for another access: refused before any read.
    let rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    let reads_before = rig.trace().len();
    match unwrap_refused(
        rig.executed(&other_target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::WrongTarget { expected, carried } => {
            assert_eq!(
                (expected.as_str(), carried.as_str()),
                ("cluster-y", "cluster-x")
            );
        }
        other => panic!("expected WrongTarget, got {other:?}"),
    }
    assert_eq!(
        rig.trace().len(),
        reads_before,
        "the wrong target read something"
    );
    rig.assert_zero_writes();

    // (b) The registration was replaced under the same name.
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "recreated-uid",
            "101",
            two_workloads(),
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (c) The bare request's history answer moved: the fresh prepare picks a
    // DIFFERENT previous revision, and the review's answer is gone.
    let mut rig = RollbackRig::new(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            json!([]),
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    let plan = rig.prepared(&target, "shop-prod", req(None, None));
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            json!([]),
            "main",
            history(&["aaaaaaa", "ccccccc", "ddddddd"]),
        )),
    ));
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (d) The arm switched: a retained digest APPEARED, so the bare request
    // now classifies as a pin — never switch Git→pin at execute.
    let bare_cr =
        |managed: Value, previous: Option<&str>| pin_cr("cr-uid-api", "300", previous, managed);
    let mut rig = RollbackRig::new(
        FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(cr_read_argv(), out(&bare_cr(pin_marker_managed(), None))),
    );
    let plan = rig.prepared(&target, "shop-prod", req(None, None));
    rig.swap_reads(
        FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(
                cr_read_argv(),
                out(&bare_cr(
                    pin_marker_managed(),
                    Some("ghcr.io/acme/web@sha256:aaa"),
                )),
            ),
    );
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (e) The measured scope lost a workload — the set moved.
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                     "namespace": "shop", "version": "v1alpha1" }]),
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (f) Measured became unmeasured: Unknown is not Measured, even with the
    // same names.
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            Value::Null,
            "main",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (g) The registration's current revision moved — the review's `from`
    // is gone (and the fresh prepare refuses the no-op when it equals the
    // target, which is ReviewRefused, covered by the prepare's own tests).
    let mut rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    rig.swap_reads(FakeKube::new().on_get(
        &reg_get(),
        out(&reg(
            "argocd-uid-shop-prod",
            "101",
            two_workloads(),
            "release-9",
            history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
        )),
    ));
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (h) A pin annotation was DISOWNED since the review (the pin manager's
    // ownership measured away): the pin facts moved.
    let mut rig = pin_rig("300");
    let plan = rig.prepared(
        &target,
        "shop-prod",
        req(Some(&format!("sha256:{HEX}")), None),
    );
    rig.swap_reads(
        FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(
                cr_read_argv(),
                out(&pin_cr("cr-uid-api", "300", None, json!([]))),
            ),
    );
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::NoLongerAsReviewed { about } => assert_eq!(about, "api"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (i) A pin annotation became Git-OWNED: the fresh prepare refuses, and
    // the execute reports it as the review refusal it is.
    let mut rig = pin_rig("300");
    let plan = rig.prepared(
        &target,
        "shop-prod",
        req(Some(&format!("sha256:{HEX}")), None),
    );
    rig.swap_reads(
        FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(
                cr_read_argv(),
                out(&pin_cr("cr-uid-api", "300", None, argo_pin_managed())),
            ),
    );
    match unwrap_refused(
        rig.executed(&target, plan, &CancellationToken::new())
            .unwrap(),
    ) {
        NoRollbackExecution::ReviewRefused { why } => assert_eq!(
            why,
            NoRollbackPlan::GitOwnedPin {
                workload: "api".to_string()
            }
        ),
        other => panic!("expected ReviewRefused, got {other:?}"),
    }
    rig.assert_zero_writes();

    // (j) The pin manager owns a REAL extra field — either read saw it — so
    // the sparse apply would prune it: refuse, never emit.
    for (held, fresh) in [
        (pin_manager_extra_field(), pin_marker_managed()),
        (pin_marker_managed(), pin_manager_extra_field()),
    ] {
        let mut rig = pin_rig("300");
        // The held side's CR carries `held`; the fresh side's, `fresh`.
        let held_reads = FakeKube::new()
            .on_get(
                &reg_get(),
                out(&reg(
                    "argocd-uid-shop-prod",
                    "101",
                    json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                             "namespace": "shop", "version": "v1alpha1" }]),
                    "main",
                    history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                )),
            )
            .on(
                cr_read_argv(),
                out(&pin_cr("cr-uid-api", "300", None, held)),
            );
        let held_rig = RollbackRig::new(held_reads);
        let plan = held_rig.prepared(
            &target,
            "shop-prod",
            req(Some(&format!("sha256:{HEX}")), None),
        );
        rig.swap_reads(held_rig.reads);
        rig.swap_reads(
            FakeKube::new()
                .on_get(
                    &reg_get(),
                    out(&reg(
                        "argocd-uid-shop-prod",
                        "101",
                        json!([{ "group": "apprafter.io", "kind": "Application", "name": "api",
                                 "namespace": "shop", "version": "v1alpha1" }]),
                        "main",
                        history(&["aaaaaaa", "bbbbbbb", "ccccccc"]),
                    )),
                )
                .on(
                    cr_read_argv(),
                    out(&pin_cr("cr-uid-api", "300", None, fresh)),
                ),
        );
        match unwrap_refused(
            rig.executed(&target, plan, &CancellationToken::new())
                .unwrap(),
        ) {
            NoRollbackExecution::PinManagerOwnsOtherFields { workload } => {
                assert_eq!(workload, "api");
            }
            other => panic!("expected PinManagerOwnsOtherFields, got {other:?}"),
        }
        rig.assert_zero_writes();
    }
}

/// A cancel that landed before the execute is the typed error: nothing was
/// read BY THE EXECUTE, nothing written.
#[test]
fn a_pre_cancelled_execute_reads_nothing_and_writes_nothing() {
    let target = target_ref("cluster-x");
    let rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    let reads_before = rig.trace().len();
    let cancel = CancellationToken::new();
    cancel.cancel();
    match rig.executed(&target, plan, &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert_eq!(
        rig.trace().len(),
        reads_before,
        "the execute read something"
    );
    rig.assert_zero_writes();
}

/// A cancel that lands during the re-verification gets NO write even when
/// the reads succeeded (B84): the fresh reads held, the write never ran.
#[test]
fn a_cancel_during_reverification_gets_no_write() {
    let target = target_ref("cluster-x");
    let rig = git_rig("101");
    let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
    let token = CancellationToken::new();
    *rig.cancel_after_read.lock().unwrap() = Some((2, token.clone()));
    match rig.executed(&target, plan, &token) {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    rig.assert_zero_writes();
}

/// The write's own verdicts end the run truthfully, ONE call, NO retry: a
/// definitive conflict is the guards refusing; a lost reply is Unknown;
/// a pre-dispatch door refusal is NotAttempted — and no arm claims the
/// rollout completed.
#[test]
fn the_write_verdicts_stop_without_retry() {
    for verdict in ["conflict", "unknown", "not_attempted", "refused"] {
        let target = target_ref("cluster-x");
        let rig = git_rig("101");
        let plan = rig.prepared(&target, "shop-prod", req(Some("bbbbbbb"), None));
        match verdict {
            "conflict" => rig.queue_patch(Ok(KubeRevisionPatched::Conflict)),
            "unknown" => rig.queue_patch(Ok(KubeRevisionPatched::Unknown)),
            "refused" => rig.queue_patch(Ok(KubeRevisionPatched::Refused {
                kind: crate::kube::KubeErrorKind::Forbidden,
            })),
            _ => rig.queue_patch(Err(CoreError::Cancelled)),
        }
        let outcome = rig
            .executed(&target, plan, &CancellationToken::new())
            .expect("the execute failed");
        let patch = match outcome {
            RollbackExecuted::GitRevision { patch, .. } => patch,
            other => panic!("expected the Git outcome, got {other:?}"),
        };
        match (verdict, patch) {
            ("conflict", RevisionPatchFact::Conflict)
            | ("unknown", RevisionPatchFact::Unknown)
            | ("not_attempted", RevisionPatchFact::NotAttempted) => {}
            ("refused", RevisionPatchFact::Refused { kind }) => {
                assert_eq!(kind, crate::kube::KubeErrorKind::Forbidden);
            }
            (v, f) => panic!("({v}): expected the {v} fact, got {f:?}"),
        }
        assert_eq!(rig.patches().len(), 1, "({verdict}) the write was retried");
        assert!(rig.pins().is_empty(), "({verdict}) a cross-mode write ran");
    }
}
