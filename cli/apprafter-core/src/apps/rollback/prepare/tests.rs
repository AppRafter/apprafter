// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1112's prepare tests over [`FakeKube`]: the exact GETs and CALL ORDER
//! (the registration in `argocd` at the pinned `apps` visibility; the pin's
//! ONE managed-fields CR read), the explicit Git branch that never reads a
//! workload CR, the widening refusals at both CLI sites, single vs ambiguous
//! multi, retained digest vs previous history, absent vs denied on the CR
//! read, the no-op and ownership refusals from ACTUAL managed fields, wrong
//! object identity, and the pre-cancelled token that reads nothing. Both
//! ready scopes are pinned (Git all vs one pin), and the wire carries
//! neither uid, resourceVersion, managedFields nor a raw repo URL — the
//! identities ride the `#[serde(skip)]` payload alone. No cluster, no
//! subprocess, no clock — and zero mutations: nothing on this path can
//! write, and the call record proves it.

use serde_json::{json, Value};

use super::{
    prepare_rollback, NoRollbackPlan, RollbackObject, RollbackPrepared, RollbackRequest,
    RollbackScope, TrackedWorkloads,
};
use crate::apps::restart::prepare::ObjectIdentity;
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    kube_error_kind, workload_cr_managed_fields_args, FakeKube, FakeReply, KubeErrorKind, KubeGet,
    KubeScope,
};
use crate::op::{ChangeAction, PlanClass};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// A canonical digest the explicit-digest cases pin to.
const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A target that exists in a scratch store at resolution time — exactly how
/// a desktop tab binds its target. The name is deliberately distinct from
/// every fixture string below, so a wire that leaked the target could be
/// caught by substring.
fn target_ref() -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: "cluster-x".into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, "cluster-x").unwrap()
}

/// The EXACT registration GET the prepare must make: `get
/// application.argoproj.io <name> -n argocd -o json` — argv equality against
/// the fake's record proves resource, namespace, name and the absence of any
/// CLI-default (no `-A`, no bare `get`) in one fact.
fn registration_get_argv(name: &str) -> Vec<String> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
    .args()
}

/// The EXACT managed-fields CR read the pin makes.
fn cr_read_argv(name: &str, namespace: &str) -> Vec<String> {
    workload_cr_managed_fields_args(name, namespace)
}

/// The visible managed registration the desktop's selected row names: the
/// managed label, the pinned apps project, the destination namespace, the
/// caller's `status.resources`, a three-entry history (previous =
/// `bbbbbbb`) and a current `targetRevision` of `main`.
fn registration(resources: Value, overrides: Option<Value>) -> Value {
    let mut app = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "shop-prod",
            "namespace": "argocd",
            "uid": "argocd-uid-shop-prod",
            "resourceVersion": "101",
            "labels": { "apprafter.io/managed-by": "apprafter" }
        },
        "spec": {
            "project": "apps",
            "source": { "targetRevision": "main" },
            "destination": { "namespace": "shop", "server": "https://cluster.example" }
        },
        "status": {
            "resources": resources,
            "history": [
                { "id": 1, "revision": "aaaaaaa" },
                { "id": 2, "revision": "bbbbbbb" },
                { "id": 3, "revision": "ccccccc" }
            ]
        }
    });
    if let Some(over) = overrides {
        merge(&mut app, over);
    }
    app
}

/// Deep-merge one override object into a fixture — a helper for the few
/// tests that bend one fact of [`registration`] or [`pin_cr`].
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(base_obj), Value::Object(over_obj)) => {
            for (k, v) in over_obj {
                match base_obj.get_mut(&k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        base_obj.insert(k, v);
                    }
                }
            }
        }
        (base, over) => *base = over,
    }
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

/// The two-workload inventory the bundle cases share: `api` and `web`, both
/// placed in `shop`, plus a non-AppRafter entry the selection must never
/// resolve as a workload.
fn two_workloads() -> Value {
    json!([
        workload_entry("api", Some("shop")),
        workload_entry("web", Some("shop")),
        { "group": "", "kind": "Service", "name": "shop-svc", "namespace": "shop", "version": "v1" }
    ])
}

/// One managedFields entry — `manager` owning the pin annotation and/or the
/// pin timestamp, with the keys EXACTLY as the apiserver writes them (the
/// literal real-slash spelling e2e/image-rollback-walk.sh reads off a live
/// cluster).
fn managed_entry(manager: &str, owns_pin: bool, owns_at: bool) -> Value {
    let mut annotations = json!({});
    if owns_pin {
        annotations["f:apprafter.io/image-pin"] = json!({});
    }
    if owns_at {
        annotations["f:apprafter.io/image-pinned-at"] = json!({});
    }
    json!({
        "manager": manager,
        "fieldsV1": { "f:metadata": { "f:annotations": annotations } }
    })
}

/// The workload's AppRafter Application CR as the pin's managed-fields read
/// answers it: identity facts, the running/retained image facts the
/// classifier reads, and `managed` as the ACTUAL `metadata.managedFields`
/// (`Value::Null` leaves the key absent — the unmeasured answer). The
/// retained reference carries the repository, the CLI's own shape.
fn pin_cr(
    name: &str,
    namespace: &str,
    resolved: &str,
    previous: Option<&str>,
    managed: Value,
) -> Value {
    let mut image = json!({ "resolved": resolved, "tag": "ghcr.io/acme/web:latest" });
    if let Some(prev) = previous {
        image["previous"] = json!({ "resolved": prev, "tag": "ghcr.io/acme/web:latest" });
    }
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("cr-uid-{name}"),
            "resourceVersion": format!("30{name}0")
        },
        "status": { "phase": "Ready", "image": image }
    });
    if !managed.is_null() {
        cr["metadata"]["managedFields"] = managed;
    }
    cr
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

/// The GET's NotFound answer — kubectl's own stderr shape, read back as
/// `Ok(None)` by the same rule the real client uses.
fn not_found(kind: &str, name: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!("Error from server (NotFound): {kind} \"{name}\" not found"),
    }
}

/// A forbidden read — kubectl's own stderr shape for a 403.
fn forbidden(kind: &str, name: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!(
            "Error from server (Forbidden): {kind} \"{name}\" is forbidden: User \
             \"operator\" cannot get resource \"{kind}\""
        ),
    }
}

fn unpack(
    outcome: RollbackPrepared,
) -> (RollbackScope, crate::op::Plan<super::RollbackPlanPayload>) {
    match outcome {
        RollbackPrepared::Ready { scope, plan } => (scope, *plan),
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

fn refused(outcome: RollbackPrepared) -> NoRollbackPlan {
    match outcome {
        RollbackPrepared::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The prepared outcome serialized for the wire — the text the no-leak
/// assertions below scan.
fn wire(prepared: &RollbackPrepared) -> String {
    serde_json::to_string(prepared).unwrap()
}

/// No identity fact and no raw repo URL may cross the wire: uid,
/// resourceVersion and managedFields ride the `#[serde(skip)]` payload
/// alone, and the Git scope names no repo URL at all. The fixture strings
/// are chosen so none of these substrings can appear legitimately.
fn assert_wire_carries_no_identity_or_repo(text: &str) {
    assert!(!text.contains("uid"), "uid on the wire: {text}");
    assert!(
        !text.contains("resourceVersion"),
        "resourceVersion on the wire: {text}"
    );
    assert!(
        !text.contains("managedFields"),
        "managedFields on the wire: {text}"
    );
    assert!(
        !text.contains("repoURL"),
        "raw repo URL on the wire: {text}"
    );
}

fn request(to: Option<&str>, workload: Option<&str>) -> RollbackRequest {
    RollbackRequest {
        to: to.map(str::to_string),
        workload: workload.map(str::to_string),
    }
}

fn run(kube: &FakeKube, selected: &str, req: RollbackRequest) -> CoreResult<RollbackPrepared> {
    prepare_rollback(
        kube,
        &target_ref(),
        selected,
        req,
        &CancellationToken::new(),
    )
}

/// Nothing is measured where nothing is answered: every case here passed
/// `assert_all_answered` implicitly by asserting the EXACT call list, which
/// also proves zero mutations — a write would add its own call.
fn assert_exactly(kube: &FakeKube, want: Vec<Vec<String>>) {
    assert_eq!(kube.calls(), want, "{:?}", kube.calls());
    assert!(kube.unanswered().is_empty(), "{:?}", kube.unanswered());
    assert!(kube.creates().is_empty(), "the prepare wrote something");
}

// ---- ready scope 1: the whole Git revision ----

/// An explicit Git revision readies the WHOLE bundle from the registration
/// alone: the ONE GET, no workload CR read, every tracked workload named on
/// the wire, the registration's identity held in the payload.
#[test]
fn an_explicit_git_revision_readies_the_whole_bundle_without_reading_a_workload_cr() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let outcome = run(&kube, "shop-prod", request(Some("bbbbbbb"), None)).expect("read failed");
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let (scope, plan) = unpack(outcome);
    assert_eq!(plan.class, PlanClass::Bounded);
    assert_eq!(
        plan.title,
        "Roll back application 'shop-prod' to revision 'bbbbbbb'"
    );
    let RollbackScope::GitRevision {
        application,
        from,
        to,
        workloads,
    } = &scope
    else {
        panic!("expected the Git scope, got {scope:?}");
    };
    assert_eq!(application, "shop-prod");
    assert_eq!((from.as_str(), to.as_str()), ("main", "bbbbbbb"));
    // A measured inventory is the one Measured arm, both workloads named.
    let TrackedWorkloads::Measured { workloads: known } = workloads else {
        panic!("a measured inventory read as unknown: {workloads:?}");
    };
    let names: Vec<&str> = known.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, vec!["api", "web"]);
    assert!(known.iter().all(|w| w.namespace.as_deref() == Some("shop")));
    // The rows: the registration's current → desired revision, then every
    // tracked workload as moving with it.
    let shapes: Vec<(&str, &str, ChangeAction)> = plan
        .changes
        .iter()
        .map(|c| (c.kind.as_str(), c.object.as_str(), c.action))
        .collect();
    assert_eq!(
        shapes,
        vec![
            ("ArgoApplication", "shop-prod", ChangeAction::Update),
            ("Application", "api", ChangeAction::Update),
            ("Application", "web", ChangeAction::Update),
        ]
    );
    assert!(plan.changes[0]
        .detail
        .as_deref()
        .unwrap()
        .contains("main → bbbbbbb"));
    // The payload holds the registration identity AND the measured
    // workloads; the wire carries neither the identity nor any raw URL.
    assert_eq!(
        plan.payload.registration,
        ObjectIdentity {
            uid: "argocd-uid-shop-prod".to_string(),
            resource_version: "101".to_string(),
        }
    );
    let super::RollbackExecution::GitRevision {
        revision,
        workloads: payload_workloads,
        ..
    } = &plan.payload.scope
    else {
        panic!("expected the Git execution, got {:?}", plan.payload.scope);
    };
    assert_eq!(revision, "bbbbbbb");
    let measured_refs = payload_workloads.as_ref().expect("a measured inventory");
    let payload_names: Vec<&str> = measured_refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(payload_names, vec!["api", "web"]);
    assert_wire_carries_no_identity_or_repo(&wire(&RollbackPrepared::Ready {
        scope,
        plan: Box::new(plan),
    }));
}

/// The explicit Git branch refuses a named workload BEFORE any CR read — at
/// every bundle size, single included (the CLI's `vet_rollback_scope` rule,
/// no size exception).
#[test]
fn an_explicit_git_revision_refuses_a_named_workload_before_any_cr_read() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(
        run(&kube, "shop-prod", request(Some("bbbbbbb"), Some("api"))).expect("read failed"),
    );
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoRollbackPlan::WidenedWorkload {
        cause,
        asked,
        revision,
        application,
        workloads,
    } = why
    else {
        panic!("expected the widening refusal, got {why:?}");
    };
    assert_eq!(
        cause,
        super::WidenedBy::ExplicitRevision {
            to: "bbbbbbb".to_string()
        }
    );
    assert_eq!(
        (
            asked.as_str(),
            revision.as_str(),
            application.as_str(),
            workloads
        ),
        ("api", "bbbbbbb", "shop-prod", 2)
    );
}

/// An explicitly blank (whitespace-only) `--to` is NOT "previous" and NEVER
/// a blank write: it is the typed unusable-revision refusal, before any
/// widening is judged and without a second read.
#[test]
fn an_explicitly_blank_revision_is_refused_as_unusable() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let kube = FakeKube::new().on_get(&reg_get(), out(&registration(two_workloads(), None)));
    let why =
        refused(run(&kube, "shop-prod", request(Some("   "), Some("api"))).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::UnusableRevision {
            to: Some(String::new()),
        }
    );
    // The same refusal without a workload named — the blank revision never
    // reaches a plan.
    let kube = FakeKube::new().on_get(&reg_get(), out(&registration(two_workloads(), None)));
    let why = refused(run(&kube, "shop-prod", request(Some("   "), None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::UnusableRevision {
            to: Some(String::new()),
        }
    );
}

/// A BLANK revision recorded in the registration's own history is refused
/// wherever the bare fall-through surfaces it — with a CR held, with the CR
/// absent, with a workload NAMED, and with no inventory at all — never
/// written, never re-read as "previous". `to` stays `None`: the blank came
/// from the cluster's own answer, not the caller's flag.
#[test]
fn a_blank_history_revision_is_unusable_wherever_it_surfaces() {
    // history: the PREVIOUS entry (second-to-last) records an empty revision.
    let blank_history = || {
        json!({ "status": { "history": [
            { "id": 1, "revision": "" },
            { "id": 2, "revision": "ccccccc" }
        ]}})
    };
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unusable = |why: NoRollbackPlan| {
        assert_eq!(
            why,
            NoRollbackPlan::UnusableRevision { to: None },
            "{why:?}"
        );
    };
    // (a) The CR is present and carries no retained digest: the fall-through
    // picks the blank history revision.
    let reg = registration(
        json!([workload_entry("api", Some("shop"))]),
        Some(blank_history()),
    );
    let cr = pin_cr("api", "shop", "ghcr.io/acme/web:latest", None, json!([]));
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&reg))
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    expect_unusable(why);
    // (b) The CR is absent: the fall-through happens without it.
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg)).on(
        cr_read_argv("api", "shop"),
        not_found("applications.apprafter.io", "api"),
    );
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    expect_unusable(why);
    // (c) A workload NAMED on the same fall-through: the blank refusal
    // outranks the widening vet.
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg)).on(
        cr_read_argv("api", "shop"),
        not_found("applications.apprafter.io", "api"),
    );
    let why = refused(run(&kube, "shop-prod", request(None, Some("api"))).expect("read failed"));
    expect_unusable(why);
    // (d) No inventory at all (null): the bare request falls through and
    // refuses the same blank.
    let reg = registration(Value::Null, Some(blank_history()));
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg));
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    expect_unusable(why);
}

// ---- ready scope 2: one workload's image pin ----

/// A bare rollback of a single-workload bundle reads the ONE managed-fields
/// CR, prefers the retained digest, and readies the pin: one namespace and
/// workload, current → pinned digest, tag-following lost until Unpin.
#[test]
fn a_bare_rollback_of_one_workload_pins_the_retained_digest() {
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([managed_entry("apprafter-cli-pin", true, false)]),
    );
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let outcome = run(&kube, "shop-prod", request(None, None)).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    let (scope, plan) = unpack(outcome);
    let RollbackScope::ImagePin {
        application,
        workload,
        namespace,
        current,
        reference,
        digest,
    } = &scope
    else {
        panic!("expected the pin scope, got {scope:?}");
    };
    assert_eq!(application, "shop-prod");
    assert_eq!((workload.as_str(), namespace.as_str()), ("api", "shop"));
    assert_eq!(current, "ghcr.io/acme/web:latest");
    // The ACTUAL pin target rides the review whole — here the retained
    // reference, repository included.
    assert_eq!(reference, "ghcr.io/acme/web@sha256:aaa");
    assert_eq!(digest, "ghcr.io/acme/web@sha256:aaa");
    let (kind, object, action) = (
        plan.changes[0].kind.as_str(),
        plan.changes[0].object.as_str(),
        plan.changes[0].action,
    );
    assert_eq!(
        (kind, object, action),
        ("Application", "api", ChangeAction::Update)
    );
    assert!(plan.changes[0]
        .detail
        .as_deref()
        .unwrap()
        .contains("→ pinned ghcr.io/acme/web@sha256:aaa; stops following its tag until Unpin"));
    // The payload holds BOTH identities and the composed reference; the wire
    // carries neither.
    let super::RollbackExecution::ImagePin {
        workload: w,
        namespace: ns,
        workload_cr,
        reference,
        digest: d,
        ..
    } = &plan.payload.scope
    else {
        panic!("expected the pin execution, got {:?}", plan.payload.scope);
    };
    assert_eq!((w.as_str(), ns.as_str()), ("api", "shop"));
    assert_eq!(
        workload_cr,
        &ObjectIdentity {
            uid: "cr-uid-api".to_string(),
            resource_version: "30api0".to_string(),
        }
    );
    assert_eq!(reference, "ghcr.io/acme/web@sha256:aaa");
    assert_eq!(d, "ghcr.io/acme/web@sha256:aaa");
    assert_eq!(
        plan.payload.registration,
        ObjectIdentity {
            uid: "argocd-uid-shop-prod".to_string(),
            resource_version: "101".to_string(),
        }
    );
    assert_wire_carries_no_identity_or_repo(&wire(&RollbackPrepared::Ready {
        scope,
        plan: Box::new(plan),
    }));
}

/// An explicit digest pins the COMPOSED reference (repository recovered from
/// the CR's own recorded image, never guessed) — held in the payload, with
/// the bare digest on the wire.
#[test]
fn an_explicit_digest_pins_the_composed_reference() {
    let cr = pin_cr("api", "shop", "ghcr.io/acme/web:latest", None, json!([]));
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let outcome = run(
        &kube,
        "shop-prod",
        request(Some(&format!("sha256:{HEX}")), None),
    )
    .expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    let (scope, plan) = unpack(outcome);
    let super::RollbackExecution::ImagePin { reference, .. } = &plan.payload.scope else {
        panic!("expected the pin execution, got {:?}", plan.payload.scope);
    };
    assert_eq!(*reference, format!("ghcr.io/acme/web@sha256:{HEX}"));
    // The VISIBLE review names the ACTUAL composed pin target — whose
    // repository can differ from the current image's — beside the bare
    // digest the request gave.
    let RollbackScope::ImagePin {
        reference: visible_reference,
        digest: bare_digest,
        ..
    } = &scope
    else {
        panic!("expected the pin scope, got {scope:?}");
    };
    assert_eq!(
        visible_reference.as_str(),
        format!("ghcr.io/acme/web@sha256:{HEX}")
    );
    assert_eq!(bare_digest.as_str(), format!("sha256:{HEX}"));
    assert!(plan.changes[0]
        .detail
        .as_deref()
        .unwrap()
        .contains(&format!("→ pinned ghcr.io/acme/web@sha256:{HEX};")));
}

/// A bare rollback of a multi-workload bundle without a choice is the typed
/// ambiguity — refused before any CR read, never narrowed, never widened.
#[test]
fn a_bare_rollback_of_a_multi_workload_bundle_is_ambiguous_and_reads_no_cr() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoRollbackPlan::AmbiguousWorkload { candidates } = why else {
        panic!("expected the ambiguity refusal, got {why:?}");
    };
    assert_eq!(candidates, vec!["api", "web"]);
}

/// An explicit workload of a multi-workload bundle binds to THAT workload's
/// CR alone — read with the managed-fields argv, nothing else.
#[test]
fn an_explicit_workload_binds_to_that_workloads_cr_alone() {
    let cr = pin_cr(
        "web",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:bbb"),
        json!([]),
    );
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(two_workloads(), None)),
        )
        .on(cr_read_argv("web", "shop"), out(&cr));
    let outcome = run(&kube, "shop-prod", request(None, Some("web"))).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (scope, _) = unpack(outcome);
    let RollbackScope::ImagePin {
        workload, digest, ..
    } = scope
    else {
        panic!("expected the pin scope, got {scope:?}");
    };
    assert_eq!(
        (workload.as_str(), digest.as_str()),
        ("web", "ghcr.io/acme/web@sha256:bbb")
    );
}

// ---- previous: retained digest vs previous history ----

/// A bare rollback whose workload retains NO digest falls through to the
/// previous Git revision — and a workload NAMED there is the widening the
/// verb refuses, after the CR read that proved it.
#[test]
fn a_named_workload_on_a_bare_fallthrough_refuses_instead_of_widening() {
    let cr = pin_cr("api", "shop", "ghcr.io/acme/web:latest", None, json!([]));
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(run(&kube, "shop-prod", request(None, Some("api"))).expect("read failed"));
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    let NoRollbackPlan::WidenedWorkload {
        cause,
        asked,
        revision,
        workloads,
        ..
    } = why
    else {
        panic!("expected the widening refusal, got {why:?}");
    };
    assert_eq!(cause, super::WidenedBy::BareFallThrough);
    assert_eq!(
        (asked.as_str(), revision.as_str(), workloads),
        ("api", "bbbbbbb", 1)
    );
}

/// The same fall-through without a named workload IS the Git rollback — the
/// CLI's bare behaviour, preserved (single-workload bundle, history
/// previous).
#[test]
fn a_bare_fallthrough_without_a_named_workload_readies_the_git_revision() {
    let cr = pin_cr("api", "shop", "ghcr.io/acme/web:latest", None, json!([]));
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let outcome = run(&kube, "shop-prod", request(None, None)).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    let (scope, _) = unpack(outcome);
    let RollbackScope::GitRevision { from, to, .. } = scope else {
        panic!("expected the Git scope, got {scope:?}");
    };
    assert_eq!((from.as_str(), to.as_str()), ("main", "bbbbbbb"));
}

// ---- absent CR: bare falls through, explicit digest refuses ----

/// An absent CR (the apiserver's own NotFound) on a bare rollback falls
/// through to Git; on an explicit digest it is the typed not-synced — never
/// invented, never folded into a Git plan.
#[test]
fn an_absent_cr_falls_through_bare_and_refuses_an_explicit_digest() {
    let reg = registration(json!([workload_entry("api", Some("shop"))]), None);
    // Bare: the Git fall-through stands.
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&reg),
        )
        .on(
            cr_read_argv("api", "shop"),
            not_found("applications.apprafter.io", "api"),
        );
    let outcome = run(&kube, "shop-prod", request(None, None)).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    let (scope, _) = unpack(outcome);
    let RollbackScope::GitRevision { to, .. } = scope else {
        panic!("expected the Git scope, got {scope:?}");
    };
    assert_eq!(to, "bbbbbbb");
    // Explicit digest: nothing to pin.
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&reg),
        )
        .on(
            cr_read_argv("api", "shop"),
            not_found("applications.apprafter.io", "api"),
        );
    let why = refused(
        run(
            &kube,
            "shop-prod",
            request(Some(&format!("sha256:{HEX}")), None),
        )
        .expect("read failed"),
    );
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    assert_eq!(
        why,
        NoRollbackPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: None,
        }
    );
}

// ---- unavailable inventory is not a measured empty bundle ----

/// An inventory that DID NOT ANSWER — the `status.resources` key absent,
/// null, or a non-array — is UNKNOWN on the Git scope, never a measured
/// zero: the scope reads `Unknown` (identically for all three), the payload
/// holds no measured workloads, and the VISIBLE registration row says the
/// affected workloads are unknown on this read. An explicit digest on the
/// same inventory still refuses as not-synced.
#[test]
fn an_unmeasured_inventory_is_unknown_never_zero() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unknown =
        |outcome: RollbackPrepared| -> crate::op::Plan<super::RollbackPlanPayload> {
            let (scope, plan) = unpack(outcome);
            let RollbackScope::GitRevision { workloads, .. } = scope else {
                panic!("expected the Git scope");
            };
            assert_eq!(
                workloads,
                super::TrackedWorkloads::Unknown,
                "an unanswered inventory read as measured: {workloads:?}"
            );
            // The visible plan says UNKNOWN, not zero, and invents no rows.
            assert!(plan.changes[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("UNKNOWN on this read"));
            assert!(plan.changes[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("not zero"));
            assert_eq!(plan.changes.len(), 1, "no workload rows were invented");
            // The private execute fact agrees: nothing measured.
            let super::RollbackExecution::GitRevision {
                workloads: payload_workloads,
                ..
            } = &plan.payload.scope
            else {
                panic!("expected the Git execution");
            };
            assert!(payload_workloads.is_none(), "{payload_workloads:?}");
            plan
        };
    // (a) The key absent altogether.
    let reg = registration(
        json!({ "history": [
            { "id": 1, "revision": "aaaaaaa" }, { "id": 2, "revision": "bbbbbbb" }
        ]}),
        None,
    );
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg));
    expect_unknown(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    // (b) The key present but null.
    let reg = registration(Value::Null, None);
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg));
    expect_unknown(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    // (c) The key present but NOT an array.
    let reg = registration(json!("soon"), None);
    let kube = FakeKube::new().on_get(&reg_get(), out(&reg));
    expect_unknown(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    // And the same inventories refuse an explicit digest as not-synced —
    // never an invented empty bundle.
    let kube = FakeKube::new().on_get(&reg_get(), out(&registration(Value::Null, None)));
    let why = refused(
        run(
            &kube,
            "shop-prod",
            request(Some(&format!("sha256:{HEX}")), None),
        )
        .expect("read failed"),
    );
    assert_eq!(
        why,
        NoRollbackPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: None,
        }
    );
}

/// A MEASURED-empty inventory (`status.resources: []`) is its own fact: the
/// scope reads `Measured` with an EMPTY list — never `Unknown` — the
/// payload carries the measured empty vec, and the visible row makes no
/// unknown claim.
#[test]
fn a_measured_empty_inventory_is_measured_empty() {
    let reg = registration(json!([]), None);
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let outcome = run(&kube, "shop-prod", request(None, None)).expect("read failed");
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let (scope, plan) = unpack(outcome);
    let RollbackScope::GitRevision { workloads, .. } = scope else {
        panic!("expected the Git scope, got {scope:?}");
    };
    assert_eq!(
        workloads,
        super::TrackedWorkloads::Measured { workloads: vec![] },
        "a measured-empty inventory read as unknown: {workloads:?}"
    );
    assert_eq!(plan.changes.len(), 1);
    assert!(
        !plan.changes[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("UNKNOWN"),
        "a measured-empty inventory worded as unknown: {:?}",
        plan.changes[0].detail
    );
    let super::RollbackExecution::GitRevision {
        workloads: payload_workloads,
        ..
    } = &plan.payload.scope
    else {
        panic!("expected the Git execution");
    };
    assert_eq!(
        payload_workloads.as_ref().expect("measured").len(),
        0,
        "the measured-empty vec rides as measured"
    );
}

/// An inventory that names a workload the caller then asks for by name is
/// answered from the registration's own refs alone; a name it does not
/// track is unknown, with the available names carried — never guessed past.
#[test]
fn an_unknown_workload_refuses_with_the_available_names() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(run(&kube, "shop-prod", request(None, Some("nope"))).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoRollbackPlan::UnknownWorkload { asked, available } = why else {
        panic!("expected the unknown-workload refusal, got {why:?}");
    };
    assert_eq!(asked, "nope");
    assert_eq!(available, vec!["api", "web"]);
}

/// A workload no namespace places (no entry namespace, no destination
/// namespace) is refused before any read — nothing is guessed.
#[test]
fn an_unplaceable_workload_refuses_before_any_read() {
    let reg = registration(
        json!([workload_entry("api", None)]),
        Some(json!({
            "spec": { "destination": { "namespace": Value::Null, "server": "https://cluster.example" } }
        })),
    );
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let why = refused(run(&kube, "shop-prod", request(None, Some("api"))).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::UnplaceableWorkload {
            workload: "api".to_string(),
        }
    );
}

/// A registration tracking the same workload name twice is the duplicated
/// selection this prepare refuses (the CLI's first-match would silently pin
/// one of them).
#[test]
fn a_duplicated_workload_name_refuses() {
    let reg = registration(
        json!([
            workload_entry("api", Some("shop")),
            workload_entry("api", Some("other"))
        ]),
        None,
    );
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let why = refused(run(&kube, "shop-prod", request(None, Some("api"))).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::DuplicateWorkload {
            name: "api".to_string(),
        }
    );
}

// ---- no-op ----

/// Rolling back to the CURRENT targetRevision is a no-op refusal, never a
/// reported success.
#[test]
fn rolling_back_to_the_current_git_revision_is_a_no_op() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(run(&kube, "shop-prod", request(Some("main"), None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::NoOpRevision {
            application: "shop-prod".to_string(),
            current: "main".to_string(),
            target: "main".to_string(),
        }
    );
}

/// Pinning what the workload already runs is a no-op refusal — the composed
/// reference, not the bare digest, is what the comparison holds.
#[test]
fn pinning_what_already_runs_is_a_no_op() {
    let cr = pin_cr(
        "api",
        "shop",
        &format!("ghcr.io/acme/web@sha256:{HEX}"),
        None,
        json!([]),
    );
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(
        run(
            &kube,
            "shop-prod",
            request(Some(&format!("sha256:{HEX}")), None),
        )
        .expect("read failed"),
    );
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    assert_eq!(
        why,
        NoRollbackPlan::NoOpPin {
            workload: "api".to_string(),
            current: format!("ghcr.io/acme/web@sha256:{HEX}"),
        }
    );
}

// ---- ownership, from ACTUAL managed fields ----

/// An owner of EITHER pin annotation refuses the pin — the SSA write carries
/// both keys, so Git (or anyone else) holding even only the timestamp owns
/// the write. The literal map keys are the spelling the walk reads off a
/// live cluster; the shared guard stays untouched and its rule is extended,
/// not duplicated.
#[test]
fn a_git_owned_pin_refuses() {
    let reg = registration(json!([workload_entry("api", Some("shop"))]), None);
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // Git owns the pin annotation (literal key).
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([
            managed_entry("argocd-application-controller", true, false),
            managed_entry("apprafter-cli-pin", false, false)
        ]),
    );
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&reg))
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
    assert_eq!(
        why,
        NoRollbackPlan::GitOwnedPin {
            workload: "api".to_string(),
        }
    );
    // Git owns ONLY the timestamp: the same refusal — the write owns both.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([managed_entry("argocd-controller", false, true)]),
    );
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&reg))
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::GitOwnedPin {
            workload: "api".to_string(),
        }
    );
}

/// Unmeasured, foreign and unidentifiable ownership never read as permission
/// to overwrite: an answer with NO managedFields refuses as unresolvable; a
/// foreign manager holding either annotation is named, never force-taken; a
/// malformed entry or an owner with no nameable manager is UNKNOWN, never
/// ownerless; an EMPTY array is the one measured nobody and proceeds; and
/// our own manager owning both keys is the ordinary re-pin, which proceeds.
#[test]
fn unmeasured_foreign_and_unidentifiable_ownership_do_not_read_as_permission() {
    let reg = registration(json!([workload_entry("api", Some("shop"))]), None);
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let kube_with = |cr: Value| {
        FakeKube::new()
            .on_get(&reg_get(), out(&reg))
            .on(cr_read_argv("api", "shop"), out(&cr))
    };
    // Unmeasured: the key is absent altogether.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        Value::Null,
    );
    let why = refused(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::UnresolvablePinOwnership {
            workload: "api".to_string(),
        }
    );
    // Foreign: a manager this project does not know holds the pin key.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([managed_entry("helm", true, false)]),
    );
    let why = refused(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::ForeignPinOwner {
            workload: "api".to_string(),
            manager: "helm".to_string(),
        }
    );
    // Foreign, holding ONLY the timestamp: the write owns both keys, so the
    // same named refusal.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([managed_entry("helm", false, true)]),
    );
    let why = refused(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::ForeignPinOwner {
            workload: "api".to_string(),
            manager: "helm".to_string(),
        }
    );
    // Unidentifiable: an owner whose entry names no manager is unknown, not
    // ownerless.
    let mut cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([managed_entry("helm", true, false)]),
    );
    cr["metadata"]["managedFields"][0]
        .as_object_mut()
        .unwrap()
        .remove("manager");
    let why = refused(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::UnresolvablePinOwnership {
            workload: "api".to_string(),
        }
    );
    // Malformed: a non-object entry, an entry with no fieldsV1 at all, and a
    // non-object f:annotations are all unknown, not ownerless.
    for malformed in [
        json!(["not-an-entry"]),
        json!([{ "manager": "helm" }]),
        json!([{ "manager": "helm", "fieldsV1": { "f:metadata": { "f:annotations": [] } } }]),
    ] {
        let cr = pin_cr(
            "api",
            "shop",
            "ghcr.io/acme/web:latest",
            Some("ghcr.io/acme/web@sha256:aaa"),
            malformed.clone(),
        );
        let why =
            refused(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
        assert_eq!(
            why,
            NoRollbackPlan::UnresolvablePinOwnership {
                workload: "api".to_string(),
            },
            "{malformed}"
        );
    }
    // A well-formed entry that owns only OTHER fields is not an owner, and
    // our own manager owning both keys is the ordinary re-pin: both proceed.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([
            { "manager": "helm", "fieldsV1": { "f:spec": {} } },
            managed_entry("apprafter-cli-pin", true, true)
        ]),
    );
    let (scope, _) =
        unpack(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert!(matches!(scope, RollbackScope::ImagePin { .. }));
    // Empty array: the one measured nobody — proceeds.
    let cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([]),
    );
    let (scope, _) =
        unpack(run(&kube_with(cr), "shop-prod", request(None, None)).expect("read failed"));
    assert!(matches!(scope, RollbackScope::ImagePin { .. }));
}

// ---- missing / unplaced / denied ----

/// Nothing visible answers the exact name at the pinned apps visibility: a
/// NotFound, a registration outside `apps`, and a lookalike project are all
/// one `Missing`, revealing nothing.
#[test]
fn missing_is_missing_at_the_pinned_visibility() {
    // Absent.
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("applications.argoproj.io", "shop-prod"),
    );
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::Missing {
            selected: "shop-prod".to_string(),
        }
    );
    // Present, but outside the pinned `apps` collection: not visible here.
    let reg = registration(
        two_workloads(),
        Some(json!({ "spec": { "project": "other" } })),
    );
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::Missing {
            selected: "shop-prod".to_string(),
        }
    );
}

/// A denied read is the read's own classified error — on the registration
/// and on the pin's CR alike, where a swallowed denial would read as an
/// absent CR and silently widen a bare rollback to Git.
#[test]
fn a_denied_read_is_an_error_never_a_fact() {
    // The registration read.
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        forbidden("applications.argoproj.io", "shop-prod"),
    );
    let err = run(&kube, "shop-prod", request(None, None)).expect_err("denied");
    assert_eq!(
        kube_error_kind(&err),
        Some(KubeErrorKind::Forbidden),
        "{err:?}"
    );
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    // The CR read: the denial must NOT become the Git fall-through.
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(
            cr_read_argv("api", "shop"),
            forbidden("applications.apprafter.io", "api"),
        );
    let err = run(&kube, "shop-prod", request(None, None)).expect_err("denied");
    assert_eq!(
        kube_error_kind(&err),
        Some(KubeErrorKind::Forbidden),
        "{err:?}"
    );
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("api", "shop"),
        ],
    );
}

// ---- wrong object identity ----

/// A lookalike answer is never held as what it is not: a registration
/// answering another kind refuses before any workload read, and a CR
/// answering another identity (name, namespace or apiVersion) refuses
/// before anything is classified against it.
#[test]
fn a_wrong_object_identity_refuses() {
    // The registration answers as an ApplicationSet.
    let reg = registration(two_workloads(), Some(json!({ "kind": "ApplicationSet" })));
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoRollbackPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }
    );
    // The CR answers under another name in the same namespace.
    let mut cr = pin_cr(
        "api",
        "shop",
        "ghcr.io/acme/web:latest",
        Some("ghcr.io/acme/web@sha256:aaa"),
        json!([]),
    );
    cr["metadata"]["name"] = json!("other");
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(
                json!([workload_entry("api", Some("shop"))]),
                None,
            )),
        )
        .on(cr_read_argv("api", "shop"), out(&cr));
    let why = refused(run(&kube, "shop-prod", request(None, None)).expect("read failed"));
    assert_eq!(
        why,
        NoRollbackPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }
    );
}

// ---- blank selection and pre-cancel ----

/// A blank selection reads nothing, and a cancel that landed before the
/// prepare reads nothing either (B84's shape at this read's door).
#[test]
fn a_blank_selection_and_a_pre_cancelled_token_read_nothing() {
    let kube = FakeKube::new();
    let why = refused(run(&kube, "   ", request(None, None)).expect("read failed"));
    assert_exactly(&kube, vec![]);
    assert_eq!(
        why,
        NoRollbackPlan::InvalidName {
            name: String::new(),
        }
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = prepare_rollback(
        &kube,
        &target_ref(),
        "shop-prod",
        request(None, None),
        &cancel,
    )
    .expect_err("pre-cancelled");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_exactly(&kube, vec![]);
}

// ---- the classifier's exact refusal bytes ----

/// The malformed `--to` values keep the CLI's exact refusal bytes: the
/// classifier is the ONE copy, and the prepare propagates it unchanged.
#[test]
fn malformed_to_values_keep_the_clis_exact_refusals() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let err =
        run(&kube, "shop-prod", request(Some("sha256:deadbeef"), None)).expect_err("malformed");
    let CoreError::Cli(cli_core::CliError::Other(m)) = err else {
        panic!("expected the wrapped CLI refusal, got {err:?}");
    };
    assert_eq!(
        m,
        "`--to sha256:deadbeef` is not a canonical digest — expected `sha256:` followed by 64 \
         lowercase hex characters."
    );
    let err = run(&kube, "shop-prod", request(Some("weird:thing"), None)).expect_err("malformed");
    let CoreError::Cli(cli_core::CliError::Other(m)) = err else {
        panic!("expected the wrapped CLI refusal, got {err:?}");
    };
    assert_eq!(
        m,
        "`--to weird:thing` is neither an image digest nor a Git revision. Image digests are \
         `sha256:<64 hex>`; Git refnames cannot contain `:`."
    );
}

// ---- pin_manager_ownership: the FieldsV1 self markers vs real extra fields ----

/// One managedFields entry with `manager` and an arbitrary `fieldsV1`.
fn pin_manager_entry(fields_v1: Value) -> Value {
    json!({ "manager": "apprafter-cli-pin", "operation": "Apply", "fieldsV1": fields_v1 })
}

/// The pin annotations map exactly as the apiserver writes it after OUR pin
/// apply: the map's own empty `.` self marker beside the two pin keys.
fn pin_annotations_marker() -> Value {
    json!({
        ".": {},
        "f:apprafter.io/image-pin": {},
        "f:apprafter.io/image-pinned-at": {},
    })
}

#[test]
fn the_standard_self_marker_beside_the_pin_keys_is_not_an_extra_field() {
    // The production shape the executor must accept: the pin manager holds
    // the annotations map itself (the `.` marker) plus the two pin keys —
    // and the pin apply carries that map, so nothing here is prunable.
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": { "f:annotations": pin_annotations_marker() }
    }))]);
    let facts = super::pin_manager_ownership(fields.as_array().unwrap());
    assert_eq!(
        facts,
        super::PinManagerOwnership {
            owns_pin: true,
            owns_at: true,
            owns_other_fields: false,
        },
        "the standard `.` marker must not read as a prunable field"
    );
    // Root- and metadata-level self markers — `.` on ancestors the sparse
    // document names — are the same benign marker.
    let fields = json!([pin_manager_entry(json!({
        ".": {},
        "f:metadata": {
            ".": {},
            "f:annotations": { ".": {}, "f:apprafter.io/image-pin": {} }
        }
    }))]);
    let facts = super::pin_manager_ownership(fields.as_array().unwrap());
    assert!(facts.owns_pin);
    assert!(!facts.owns_other_fields, "{facts:?}");
}

#[test]
fn substantive_extra_paths_of_the_pin_manager_still_refuse() {
    // (a) A real second annotation key the sparse apply would prune.
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": { "f:annotations": {
            ".": {},
            "f:apprafter.io/image-pin": {},
            "f:other.example.com/annotation": {},
        }}
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
    // (b) A real spec field.
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": { "f:annotations": pin_annotations_marker() },
        "f:spec": { "f:somethingElse": {} },
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
    // (c) An associative-list marker under metadata: a real list entry.
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": {
            "f:annotations": pin_annotations_marker(),
            "k:{\"labels\":null}": { "f:x": {} },
        },
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
    // (d) A `.` on a NON-ancestor path — the marker only ever rides the
    // maps the document names; under any other key it is not that marker.
    let fields = json!([pin_manager_entry(json!({
        "f:spec": { ".": {} },
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
    // (e) A malformed marker: `.` with content, or not an object.
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": { "f:annotations": {
            ".": { "f:not-empty": {} },
            "f:apprafter.io/image-pin": {},
        }}
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
    let fields = json!([pin_manager_entry(json!({
        "f:metadata": { "f:annotations": {
            ".": "not an object",
            "f:apprafter.io/image-pin": {},
        }}
    }))]);
    assert!(super::pin_manager_ownership(fields.as_array().unwrap()).owns_other_fields);
}

#[test]
fn facts_union_across_entries_and_other_managers_are_never_read() {
    // Two entries of the SAME manager (an Apply and an Update, say): the
    // facts union — each annotation owned by either entry is owned.
    let fields = json!([
        pin_manager_entry(json!({
            "f:metadata": { "f:annotations": { ".": {}, "f:apprafter.io/image-pin": {} } }
        })),
        pin_manager_entry(json!({
            "f:metadata": { "f:annotations": { ".": {}, "f:apprafter.io/image-pinned-at": {} } }
        })),
    ]);
    let facts = super::pin_manager_ownership(fields.as_array().unwrap());
    assert_eq!(
        facts,
        super::PinManagerOwnership {
            owns_pin: true,
            owns_at: true,
            owns_other_fields: false,
        }
    );
    // Another manager owning the pin keys — and a spec field — never
    // pollutes the PIN MANAGER's facts: the sparse-apply guard is narrowly
    // about the manager the write uses. (The foreign owner is the existing
    // verdict scan's refusal, judged before this scan ever runs.)
    let fields = json!([
        json!({
            "manager": "argocd-application-controller",
            "fieldsV1": { "f:metadata": { "f:annotations": {
                ".": {},
                "f:apprafter.io/image-pin": {},
            }}, "f:spec": { "f:x": {} }},
        }),
        pin_manager_entry(json!({
            "f:metadata": { "f:annotations": { ".": {}, "f:apprafter.io/image-pin": {} } }
        })),
    ]);
    let facts = super::pin_manager_ownership(fields.as_array().unwrap());
    assert!(facts.owns_pin);
    assert!(!facts.owns_at);
    assert!(!facts.owns_other_fields, "{facts:?}");
    // And no pin-manager entry at all measures to the empty facts.
    let facts = super::pin_manager_ownership(json!([]).as_array().unwrap());
    assert_eq!(facts, super::PinManagerOwnership::default());
}
