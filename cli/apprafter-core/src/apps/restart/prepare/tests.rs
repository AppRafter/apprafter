// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1103's prepare tests: the exact GETs over [`FakeKube`] — the exact
//! resource, namespace, name and CALL ORDER for a real 2-workload
//! registration and for an explicit single selection; every typed refusal
//! of [`NoRestartPlan`]; absent vs refused on the optional CR read;
//! zero/restore and paused outcomes through the ONE WI-1102 review; and a
//! ready wire that carries names, namespaces and replica counts but no
//! object JSON and no held identity. No cluster, no subprocess, no clock —
//! and zero mutations: nothing on this path can write, and the call record
//! proves it.

use serde_json::{json, Value};

use super::{prepare_restart, NoRestartPlan, RestartObject, RestartPrepared};
use crate::apps::restart::{RestartReview, RESTARTED_AT_ANNOTATION};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeScope};
use crate::op::{ChangeAction, PlanClass};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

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
/// application.argoproj.io <name> -n argocd -o json` — argv equality
/// against the fake's record proves resource, namespace and name in one
/// fact.
fn registration_get_argv(name: &str) -> Vec<String> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
    .args()
}

/// The EXACT Deployment read: `get deployment <name> -n <ns> -o json`.
fn deployment_get_argv(name: &str, namespace: &str) -> Vec<String> {
    KubeGet {
        resource: "deployment",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
    .args()
}

/// The EXACT workload CR read: `get application.apprafter.io <name> -n <ns>
/// -o json`.
fn workload_cr_get_argv(name: &str, namespace: &str) -> Vec<String> {
    KubeGet {
        resource: "application.apprafter.io",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
    .args()
}

/// The visible managed registration the desktop's selected row names: the
/// managed label, the pinned apps project, the destination namespace, and
/// the caller's `status.resources`.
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
            "destination": { "namespace": "shop", "server": "https://cluster.example" }
        },
        "status": { "resources": resources }
    });
    if let Some(over) = overrides {
        merge(&mut app, over);
    }
    app
}

/// Deep-merge one override object into a fixture — a helper for the few
/// tests that bend one fact of [`registration`] or [`workload_cr`].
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

/// A rendered Deployment as the apiserver returns it: identity facts
/// included, because a prepare that holds identities reads a whole object.
fn deployment(name: &str, namespace: &str, replicas: i64) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("deploy-uid-{name}"),
            "resourceVersion": format!("20{name}0")
        },
        "spec": { "replicas": replicas },
        "status": { "readyReplicas": replicas }
    })
}

/// The workload's AppRafter Application CR, `Ready` unless overridden.
fn workload_cr(name: &str, namespace: &str, overrides: Option<Value>) -> Value {
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("cr-uid-{name}"),
            "resourceVersion": format!("30{name}0")
        },
        "status": { "phase": "Ready" }
    });
    if let Some(over) = overrides {
        merge(&mut cr, over);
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

fn unpack(outcome: RestartPrepared) -> (RestartReview, crate::op::Plan<super::RestartPlanPayload>) {
    match outcome {
        RestartPrepared::Ready { review, plan } => (review, *plan),
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

fn refused(outcome: RestartPrepared) -> NoRestartPlan {
    match outcome {
        RestartPrepared::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The two-workload registration's cluster: `api` at 3 replicas and `web`
/// at 1, both placed in `shop`, plus a non-workload entry the selection
/// must never read. Every answer a two-workload `Every` prepare needs.
fn two_workload_kube() -> FakeKube {
    let resources = json!([
        workload_entry("api", Some("shop")),
        workload_entry("web", Some("shop")),
        // A non-AppRafter tracked object: Argo CD records it, the selection
        // must never resolve it as a workload.
        { "group": "", "kind": "Service", "name": "shop-svc", "namespace": "shop", "version": "v1" }
    ]);
    FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(resources, None)),
        )
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("api", "shop", 3)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&workload_cr("api", "shop", None)),
        )
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("web"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("web", "shop", 1)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("web"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&workload_cr("web", "shop", None)),
        )
}

/// The happy bundle: the registration GET, then BOTH objects of each
/// workload in list order — exact argv, exact order, nothing else — and a
/// ready plan whose wire is the WI-1102 review plus the roll rows (a
/// record row only where the CR is held), whose payload holds the target,
/// the choice and every held identity, and which never wrote anything.
#[test]
fn a_two_workload_bundle_reads_both_objects_of_each_in_order_and_readies() {
    let target = target_ref();
    let kube = two_workload_kube();
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare read failed");
    // The exact GETs, in the exact order: the registration, then both
    // objects of `api`, then both of `web`. Nothing else — this equality
    // also proves zero mutations (a write would add its own call).
    assert_eq!(
        kube.calls(),
        vec![
            registration_get_argv("shop-prod"),
            deployment_get_argv("api", "shop"),
            workload_cr_get_argv("api", "shop"),
            deployment_get_argv("web", "shop"),
            workload_cr_get_argv("web", "shop"),
        ],
        "{:?}",
        kube.calls()
    );
    assert!(kube.unanswered().is_empty());
    assert!(kube.creates().is_empty(), "the prepare wrote something");
    let (review, plan) = unpack(outcome);
    // The review: the exact registration, both workloads in list order,
    // the REAL replica counts off the Deployments.
    let RestartReview::Proceed {
        application,
        workloads,
    } = &review
    else {
        panic!("a live bundle proceeds: {review:?}");
    };
    assert_eq!(application, "shop-prod");
    let names: Vec<&str> = workloads.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, vec!["api", "web"]);
    let replicas: Vec<i64> = workloads.iter().map(|w| w.replicas).collect();
    assert_eq!(replicas, vec![3, 1]);
    assert!(workloads.iter().all(|w| w.namespace == "shop"));
    // The plan: bounded, one roll row per workload plus a record row where
    // the CR is held — both held here, in the review's order.
    assert_eq!(plan.class, PlanClass::Bounded);
    assert_eq!(plan.title, "Restart application 'shop-prod' (2 workloads)");
    let shapes: Vec<(&str, &str, ChangeAction)> = plan
        .changes
        .iter()
        .map(|c| (c.kind.as_str(), c.object.as_str(), c.action))
        .collect();
    assert_eq!(
        shapes,
        vec![
            ("Deployment", "api", ChangeAction::Update),
            ("Application", "api", ChangeAction::Update),
            ("Deployment", "web", ChangeAction::Update),
            ("Application", "web", ChangeAction::Update),
        ],
        "{:?}",
        plan.changes
    );
    // The payload: the target, the caller's choice, the registration's own
    // held identity, and each workload's held identity — the executor's
    // facts, never on the wire.
    assert_eq!(plan.payload.target.name(), "cluster-x");
    assert_eq!(plan.payload.selected, "shop-prod");
    assert_eq!(plan.payload.choice, super::RestartWorkloadChoice::Every);
    assert_eq!(plan.payload.registration.uid, "argocd-uid-shop-prod");
    assert_eq!(plan.payload.registration.resource_version, "101");
    let held: Vec<&str> = plan
        .payload
        .workloads
        .iter()
        .map(|h| h.deployment.uid.as_str())
        .collect();
    assert_eq!(held, vec!["deploy-uid-api", "deploy-uid-web"]);
    assert_eq!(
        plan.payload.workloads[0].deployment.resource_version,
        "20api0"
    );
    assert_eq!(
        plan.payload.workloads[0]
            .application
            .as_ref()
            .map(|c| c.uid.as_str()),
        Some("cr-uid-api")
    );
    assert_eq!(plan.payload.workloads[0].restart.replicas, 3);
}

/// The explicit single selection: only THAT workload's two objects are
/// read — the registration GET, the selected Deployment, the selected CR.
/// A wrong `--workload` must not silently widen to the bundle.
#[test]
fn an_explicit_single_selection_reads_only_that_workloads_two_objects() {
    let target = target_ref();
    let kube = two_workload_kube();
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("web".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare read failed");
    assert_eq!(
        kube.calls(),
        vec![
            registration_get_argv("shop-prod"),
            deployment_get_argv("web", "shop"),
            workload_cr_get_argv("web", "shop"),
        ],
        "{:?}",
        kube.calls()
    );
    let (review, plan) = unpack(outcome);
    let RestartReview::Proceed { workloads, .. } = &review else {
        panic!("the selected workload proceeds: {review:?}");
    };
    assert_eq!(workloads.len(), 1);
    assert_eq!(workloads[0].name, "web");
    assert_eq!(workloads[0].replicas, 1);
    assert_eq!(plan.payload.workloads.len(), 1);
    assert_eq!(
        plan.payload.choice,
        super::RestartWorkloadChoice::One("web".to_string())
    );
}

/// A blank selection is refused before the cluster is asked — no read at
/// all, so no answer table can make it pass.
#[test]
fn a_blank_selection_is_refused_before_any_read() {
    let target = target_ref();
    let kube = FakeKube::new();
    let outcome = prepare_restart(
        &kube,
        &target,
        "   ",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::InvalidName {
            name: String::new()
        }
    );
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

/// A string that names no visible registration is one `Missing`: absent,
/// unmanaged, or outside the pinned apps visibility. And a WORKLOAD name
/// asked as the registration is `Missing` too — it names no registration,
/// and nothing falls back to the workload it deploys (no second read, no
/// list, no derivation).
#[test]
fn a_missing_unmanaged_foreign_project_or_workload_name_is_missing_without_followups() {
    let target = target_ref();
    // (a) Nothing answers the exact name.
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("applications.argoproj.io", "shop-prod"),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::Missing {
            selected: "shop-prod".to_string()
        }
    );
    assert_eq!(kube.calls(), vec![registration_get_argv("shop-prod")]);

    // (b) An unmanaged object under the right name — the managed label the
    // visible rows are scoped by is missing, so nothing is visible.
    let mut unmanaged = registration(json!([workload_entry("api", Some("shop"))]), None);
    unmanaged["metadata"]["labels"] = json!({});
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&unmanaged),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert!(matches!(refused(outcome), NoRestartPlan::Missing { .. }));
    assert_eq!(kube.calls(), vec![registration_get_argv("shop-prod")]);

    // (c) A foreign project: the registration answers, but outside the
    // pinned apps visibility it is not a visible managed registration.
    let foreign = registration(
        json!([workload_entry("api", Some("shop"))]),
        Some(json!({ "spec": { "project": "billing" } })),
    );
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&foreign),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert!(matches!(refused(outcome), NoRestartPlan::Missing { .. }));
    assert_eq!(kube.calls(), vec![registration_get_argv("shop-prod")]);

    // (d) A workload name asked as the registration: `api` names no
    // registration, and the prepare must not reach the Deployment that
    // shares the name — the only call is the exact registration GET.
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("api"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("applications.argoproj.io", "api"),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "api",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::Missing {
            selected: "api".to_string()
        }
    );
    assert_eq!(
        kube.calls(),
        vec![registration_get_argv("api")],
        "a workload name must never be followed into its namespace: {:?}",
        kube.calls()
    );
}

/// No observed inventory — the resources absent, null, or a measured empty —
/// is one honest arm, and no workload object is ever read behind it. A null
/// `status.resources` is UNMEASURED here exactly as everywhere in the
/// repository: never a zero that reads as "nothing synced, all known".
#[test]
fn an_absent_null_or_empty_inventory_refuses_without_reading_workloads() {
    let target = target_ref();
    // Three shapes of the same honest answer: the field absent entirely, a
    // JSON null (GOTCHA-925's unmeasured shape), and a genuine empty array.
    let apps = [
        {
            let mut app = registration(json!([]), None);
            app["status"] = json!({});
            app
        },
        registration(json!(null), None),
        registration(json!([]), None),
    ];
    for (label, app) in [
        ("absent", &apps[0]),
        ("null", &apps[1]),
        ("empty", &apps[2]),
    ] {
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(app),
        );
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            super::RestartWorkloadChoice::Every,
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        assert_eq!(
            refused(outcome),
            NoRestartPlan::NoObservedInventory {
                selected: "shop-prod".to_string()
            },
            "{label}"
        );
        assert_eq!(
            kube.calls(),
            vec![registration_get_argv("shop-prod")],
            "{label}: no workload object may be read behind no inventory"
        );
    }
}

/// A measured, non-empty inventory with NO `apprafter.io/Application`
/// entry is the raw-manifest boundary: refused, never warned about — and
/// the `argoproj.io` app-of-apps child and the `apps/Deployment` are not
/// workloads, so this is not the place they turn into one.
#[test]
fn a_measured_inventory_without_apprafter_workloads_refuses_as_raw() {
    let target = target_ref();
    let resources = json!([
        { "group": "", "kind": "Namespace", "name": "shop", "version": "v1" },
        { "group": "apps", "kind": "Deployment", "name": "shop", "namespace": "shop", "version": "v1" },
        { "group": "argoproj.io", "kind": "Application", "name": "child", "namespace": "argocd", "version": "v1alpha1" }
    ]);
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(resources, None)),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::RawWorkloads {
            selected: "shop-prod".to_string()
        }
    );
    assert_eq!(kube.calls(), vec![registration_get_argv("shop-prod")]);
}

/// An explicit choice that names nothing the registration tracks is
/// refused with the available names — including at ONE tracked workload,
/// where the registration and workload names usually coincide and the typo
/// would otherwise act on the wrong object.
#[test]
fn an_unknown_explicit_workload_names_the_available_ones_and_reads_no_object() {
    let target = target_ref();
    // (a) The two-workload registration, asked for a third name.
    let kube = two_workload_kube();
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("worker".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::UnknownWorkload {
            asked: "worker".to_string(),
            available: vec!["api".to_string(), "web".to_string()],
        }
    );
    assert_eq!(
        kube.calls(),
        vec![registration_get_argv("shop-prod")],
        "an unknown workload must not be read as a Deployment"
    );

    // (b) One tracked workload, asked for another name: the selector is
    // checked even at N = 1 — no auto-adoption of the single workload.
    let single = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(
            json!([workload_entry("api", Some("shop"))]),
            None,
        )),
    );
    let outcome = prepare_restart(
        &single,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("web".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::UnknownWorkload {
            asked: "web".to_string(),
            available: vec!["api".to_string()],
        }
    );
    assert_eq!(single.calls(), vec![registration_get_argv("shop-prod")]);
}

/// A tracked workload that no namespace places refuses before any object
/// is read — for the explicit choice and for the bundle alike. `kubectl -n
/// ""` would fall through to the kubeconfig's default namespace, so a
/// defaulted namespace would silently point reads (and later writes) at
/// whatever shares the name there.
#[test]
fn an_unplaceable_workload_refuses_before_any_object_read() {
    let target = target_ref();
    // No entry namespace and no destination namespace: the workload is
    // tracked but placed nowhere.
    let mut unplaced = registration(
        json!([workload_entry("api", None), workload_entry("web", None)]),
        None,
    );
    unplaced["spec"]["destination"] = json!({ "server": "https://cluster.example" });
    let kube_for = || {
        FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&unplaced),
        )
    };
    for choice in [
        super::RestartWorkloadChoice::Every,
        super::RestartWorkloadChoice::One("api".to_string()),
    ] {
        let kube = kube_for();
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            choice.clone(),
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        assert_eq!(
            refused(outcome),
            NoRestartPlan::UnplaceableWorkload {
                workload: "api".to_string()
            }
        );
        assert_eq!(
            kube.calls(),
            vec![registration_get_argv("shop-prod")],
            "{choice:?}: nothing may be read in a namespace nobody named"
        );
    }
}

/// The registration's own answer tracking the same workload twice is an
/// ambiguous set: refused for the explicit choice and for the bundle — the
/// CLI's first-match rule would silently hold two identities for one
/// object and roll it twice.
#[test]
fn a_duplicated_workload_answer_refuses_as_ambiguous() {
    let target = target_ref();
    let duplicated = registration(
        json!([
            workload_entry("api", Some("shop")),
            workload_entry("api", Some("shop")),
            workload_entry("web", Some("shop"))
        ]),
        None,
    );
    let kube_for = || {
        FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&duplicated),
        )
    };
    for choice in [
        super::RestartWorkloadChoice::Every,
        super::RestartWorkloadChoice::One("api".to_string()),
    ] {
        let kube = kube_for();
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            choice.clone(),
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        assert_eq!(
            refused(outcome),
            NoRestartPlan::DuplicateWorkload {
                name: "api".to_string()
            },
            "{choice:?}"
        );
        assert_eq!(kube.calls(), vec![registration_get_argv("shop-prod")]);
    }
}

/// The Deployment is the REQUIRED read: an absent one refuses the prepare
/// naming the workload and the namespace it was looked up in — and the
/// optional CR read never runs behind it.
#[test]
fn a_missing_required_deployment_refuses_and_reads_no_cr() {
    let target = target_ref();
    let kube = two_workload_kube().on_get(
        &KubeGet {
            resource: "deployment",
            name: Some("api"),
            scope: KubeScope::Namespace("shop"),
        },
        not_found("deployments.apps", "api"),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::MissingDeployment {
            workload: "api".to_string(),
            namespace: "shop".to_string()
        }
    );
    // The CR read must not follow a missing Deployment.
    assert_eq!(
        kube.calls(),
        vec![
            registration_get_argv("shop-prod"),
            deployment_get_argv("api", "shop"),
        ],
        "{:?}",
        kube.calls()
    );
}

/// The optional CR read is optional in exactly the CLI's sense: the
/// apiserver's own absence plans WITHOUT the pause and restore facts (and
/// says so on the workload's one roll row, with no record row at all),
/// while a REFUSED read is the read's own classified error — never folded
/// into "absent", never a typed refusal. The required Deployment's refusal
/// is that error too, not a `MissingDeployment`.
#[test]
fn an_absent_optional_cr_plans_and_a_refused_one_is_the_reads_own_error() {
    let target = target_ref();
    // (a) Absent: the Deployment answers, the CR is genuinely not there —
    // the workload still plans, with no pause and no restore fact, and the
    // payload holds `None` for the CR identity.
    let kube = two_workload_kube().on_get(
        &KubeGet {
            resource: "application.apprafter.io",
            name: Some("api"),
            scope: KubeScope::Namespace("shop"),
        },
        not_found("applications.apprafter.io", "api"),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    let (review, plan) = unpack(outcome);
    let RestartReview::Proceed { workloads, .. } = &review else {
        panic!("an absent CR does not refuse the roll: {review:?}");
    };
    assert_eq!(workloads[0].paused_on, None);
    assert_eq!(workloads[0].pre_restore_replicas, None);
    assert_eq!(plan.payload.workloads[0].application, None);
    // The absent CR gets NO record row at all: its absence is said on the
    // workload's one roll row — the honest line the executor's skip owes
    // the reader — never a fictitious Update row.
    assert_eq!(plan.changes.len(), 1, "{:?}", plan.changes);
    let roll_row = &plan.changes[0];
    assert_eq!(roll_row.kind, "Deployment");
    assert!(
        roll_row
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("no Application found; no record will be written")),
        "{:?}",
        roll_row
    );

    // (b) Refused: a 403 on the CR read is the read's own classified error,
    // never a plan and never a typed refusal arm.
    let kube = two_workload_kube().on_get(
        &KubeGet {
            resource: "application.apprafter.io",
            name: Some("api"),
            scope: KubeScope::Namespace("shop"),
        },
        forbidden("applications.apprafter.io", "api"),
    );
    let err = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect_err("a refused CR read must not plan");
    assert_eq!(
        kube_error_kind(&err),
        Some(KubeErrorKind::Forbidden),
        "{err:?}"
    );
    assert_eq!(
        kube.calls(),
        vec![
            registration_get_argv("shop-prod"),
            deployment_get_argv("api", "shop"),
            workload_cr_get_argv("api", "shop"),
        ]
    );

    // (c) Refused on the REQUIRED Deployment: the same rule — the read's
    // own error, never `MissingDeployment` (absence and refusal are never
    // confused).
    let kube = two_workload_kube().on_get(
        &KubeGet {
            resource: "deployment",
            name: Some("api"),
            scope: KubeScope::Namespace("shop"),
        },
        forbidden("deployments.apps", "api"),
    );
    let err = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect_err("a refused Deployment read must not plan");
    assert_eq!(
        kube_error_kind(&err),
        Some(KubeErrorKind::Forbidden),
        "{err:?}"
    );
}

/// An object that answers without a holdable identity — its uid or
/// resourceVersion absent or blank — refuses the whole prepare: a plan
/// must not claim to cover a workload it could not vouch for.
#[test]
fn an_object_without_a_holdable_identity_refuses_the_whole_prepare() {
    let target = target_ref();
    // (a) A Deployment answer without a uid.
    let mut bare = deployment("api", "shop", 3);
    bare["metadata"]["uid"] = json!(null);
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
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&bare),
        );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::UnholdableIdentity {
            workload: Some("api".to_string()),
            object: RestartObject::Deployment,
        }
    );

    // (b) A CR answer without a resourceVersion: present, so it is not the
    // absent arm — and not holdable either.
    let mut bare_cr = workload_cr("api", "shop", None);
    bare_cr["metadata"]["resourceVersion"] = json!("");
    let kube = two_workload_kube().on_get(
        &KubeGet {
            resource: "application.apprafter.io",
            name: Some("api"),
            scope: KubeScope::Namespace("shop"),
        },
        out(&bare_cr),
    );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    assert_eq!(
        refused(outcome),
        NoRestartPlan::UnholdableIdentity {
            workload: Some("api".to_string()),
            object: RestartObject::Application,
        }
    );
}

/// A registration that answers — under the exact name, labels and pinned
/// visibility `named_managed_registration` demands — but is not holdable AS
/// the requested registration refuses the whole prepare BEFORE any workload
/// is read: a wrong-kind lookalike (an `apprafter.io` Application CR planted
/// in argocd), an apiserver answer with no uid, and a blank
/// resourceVersion are all the same refusal, and no Deployment or CR is
/// ever read behind one.
#[test]
fn a_registration_that_is_not_holdable_refuses_before_any_workload_read() {
    let target = target_ref();
    let cases: [(&str, Value); 3] = [
        // The gate's finding: the registration answers with no uid at all.
        ("no uid", json!({ "metadata": { "uid": null } })),
        // A blank resourceVersion is not a freshness fact either.
        ("blank rv", json!({ "metadata": { "resourceVersion": "" } })),
        // The lookalike: the exact name, managed label and visibility, but
        // the WRONG kind — an apprafter.io Application CR planted in
        // argocd where the Argo CD Application should be.
        (
            "wrong kind",
            json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "Application" }),
        ),
    ];
    for (label, over) in cases {
        let app = registration(
            json!([
                workload_entry("api", Some("shop")),
                workload_entry("web", Some("shop"))
            ]),
            Some(over),
        );
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&app),
        );
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            super::RestartWorkloadChoice::Every,
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        assert_eq!(
            refused(outcome),
            NoRestartPlan::UnholdableIdentity {
                workload: None,
                object: RestartObject::Registration,
            },
            "{label}"
        );
        assert_eq!(
            kube.calls(),
            vec![registration_get_argv("shop-prod")],
            "{label}: no workload may be read behind an unholdable registration"
        );
    }
}

/// A Deployment answer that is not THIS workload's rendered Deployment —
/// differently NAMED, or of a different KIND under the right name — refuses
/// the whole prepare before that workload's CR (and any further workload)
/// is read. The fixtures carry plausible uid/resourceVersion facts, so the
/// refusal keys on the identity mismatch itself; the wire carries only the
/// REQUESTED identity, never what the read actually answered.
#[test]
fn a_deployment_answer_that_is_not_the_requested_object_refuses_before_further_reads() {
    let target = target_ref();
    let wrong_name = deployment("api-old", "shop", 3);
    let wrong_kind = json!({
        "apiVersion": "apps/v1",
        "kind": "StatefulSet",
        "metadata": {
            "name": "api",
            "namespace": "shop",
            "uid": "sts-uid-api",
            "resourceVersion": "40api0"
        },
        "spec": { "replicas": 3 }
    });
    for (label, answer) in [
        ("differently named", &wrong_name),
        ("wrong kind", &wrong_kind),
    ] {
        let kube = two_workload_kube().on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(answer),
        );
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            super::RestartWorkloadChoice::Every,
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        // No raw returned object identity on the wire.
        let wire = serde_json::to_string(&outcome).unwrap();
        assert_eq!(
            refused(outcome),
            NoRestartPlan::UnholdableIdentity {
                workload: Some("api".to_string()),
                object: RestartObject::Deployment,
            },
            "{label}"
        );
        // Refused before the CR — and before the second workload's reads.
        assert_eq!(
            kube.calls(),
            vec![
                registration_get_argv("shop-prod"),
                deployment_get_argv("api", "shop"),
            ],
            "{label}"
        );
        for foreign in ["api-old", "sts-uid-api", "40api0"] {
            assert!(
                !wire.contains(foreign),
                "{label}: the wire leaked `{foreign}`: {wire}"
            );
        }
    }
}

/// A workload CR answer that is not THIS workload's `apprafter.io`
/// Application under the SAME placed identity — a same-named CR in ANOTHER
/// namespace, or an `argoproj.io` app-of-apps child with the same name —
/// is unholdable, never silently adopted as the record's target: the whole
/// prepare refuses before any further workload read, and the foreign
/// answer's own identity never reaches the wire.
#[test]
fn a_foreign_workload_cr_answer_refuses_and_is_never_adopted() {
    let target = target_ref();
    let wrong_namespace = workload_cr("api", "other-ns", None);
    let argo_child = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "api",
            "namespace": "shop",
            "uid": "argo-child-uid",
            "resourceVersion": "50api0"
        },
        "status": { "phase": "Ready" }
    });
    for (label, answer) in [
        ("another namespace", &wrong_namespace),
        ("argoproj.io lookalike", &argo_child),
    ] {
        let kube = two_workload_kube().on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(answer),
        );
        let outcome = prepare_restart(
            &kube,
            &target,
            "shop-prod",
            super::RestartWorkloadChoice::Every,
            &CancellationToken::new(),
        )
        .expect("the prepare failed");
        let wire = serde_json::to_string(&outcome).unwrap();
        assert_eq!(
            refused(outcome),
            NoRestartPlan::UnholdableIdentity {
                workload: Some("api".to_string()),
                object: RestartObject::Application,
            },
            "{label}"
        );
        // Refused before the second workload's reads.
        assert_eq!(
            kube.calls(),
            vec![
                registration_get_argv("shop-prod"),
                deployment_get_argv("api", "shop"),
                workload_cr_get_argv("api", "shop"),
            ],
            "{label}"
        );
        for foreign in ["other-ns", "argo-child-uid", "50api0"] {
            assert!(
                !wire.contains(foreign),
                "{label}: the wire leaked `{foreign}`: {wire}"
            );
        }
    }
}

/// A cancel that landed before the prepare is the typed error, and asks
/// nothing (B84's shape at this read's door).
#[test]
fn a_pre_cancelled_prepare_asks_nothing() {
    let target = target_ref();
    let kube = two_workload_kube();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let got: CoreResult<RestartPrepared> = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &cancel,
    );
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

/// The zero/restore outcomes go through the ONE WI-1102 review: a declared
/// zero and a restore still in flight (Deployment still reporting pods)
/// refuse the WHOLE request, the refused review rides on the arm verbatim
/// — idle causes and live siblings — and no plan exists to confirm.
#[test]
fn zero_and_restore_in_flight_refuse_the_whole_request_through_the_review() {
    let target = target_ref();
    let restore_cr = workload_cr(
        "web",
        "shop",
        Some(json!({
            "metadata": {
                "annotations": { "apprafter.io/pre-restore-replicas": "3" }
            }
        })),
    );
    let resources = json!([
        workload_entry("api", Some("shop")),
        workload_entry("web", Some("shop")),
        workload_entry("worker", Some("shop"))
    ]);
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(resources, None)),
        )
        // The declared zero.
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("api", "shop", 0)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&workload_cr("api", "shop", None)),
        )
        // The restore in flight: the Deployment still says 3.
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("web"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("web", "shop", 3)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("web"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&restore_cr),
        )
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("worker"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("worker", "shop", 2)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("worker"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&workload_cr("worker", "shop", None)),
        );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    let NoRestartPlan::NothingToReplace { review } = refused(outcome) else {
        panic!("zero and restore must refuse through the review");
    };
    let RestartReview::Refused { idle, live, .. } = review else {
        panic!("the review must be the refused one: {review:?}");
    };
    let idle_names: Vec<&str> = idle.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(idle_names, vec!["api", "web"]);
    assert_eq!(idle[0].replicas, 0, "the declared zero");
    assert_eq!(idle[0].pre_restore_replicas, None);
    assert_eq!(
        idle[1].pre_restore_replicas.as_deref(),
        Some("3"),
        "the restore-in-flight cause rides on the refusal"
    );
    assert_eq!(idle[1].replicas, 3, "the window before the reconcile");
    let live_names: Vec<&str> = live.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(live_names, vec!["worker"]);
}

/// A paused migration is a NOTICE on a proceeding review, carried verbatim
/// from the gating CR — and it surfaces on the roll row it is true of.
#[test]
fn a_paused_migration_is_a_notice_on_a_proceeding_review() {
    let target = target_ref();
    let paused_cr = workload_cr(
        "api",
        "shop",
        Some(json!({
            "status": {
                "phase": "AwaitingMigrationApproval",
                "conditions": [
                    { "type": "MigrationPending", "status": "True",
                      "reason": "MigrationPlanPending",
                      "message": "MigrationPlan shop/api-migration-1 is awaiting approval" }
                ]
            }
        })),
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
        .on_get(
            &KubeGet {
                resource: "deployment",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&deployment("api", "shop", 2)),
        )
        .on_get(
            &KubeGet {
                resource: "application.apprafter.io",
                name: Some("api"),
                scope: KubeScope::Namespace("shop"),
            },
            out(&paused_cr),
        );
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::One("api".to_string()),
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    let (review, plan) = unpack(outcome);
    let RestartReview::Proceed { workloads, .. } = &review else {
        panic!("a paused migration must not refuse the roll: {review:?}");
    };
    assert_eq!(
        workloads[0].paused_on.as_deref(),
        Some("MigrationPlan shop/api-migration-1 is awaiting approval")
    );
    let roll_row = &plan.changes[0];
    assert!(
        roll_row
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("paused: MigrationPlan shop/api-migration-1")),
        "the notice belongs on the roll row: {:?}",
        roll_row
    );
}

/// The wire discipline: the ready outcome serialises the review (names,
/// namespaces, real replica counts) and the plan rows — and NO payload, NO
/// held identity (no uid, no resourceVersion), NO target name anywhere;
/// the refusals serialise under their typed tags. Nothing opaque crosses
/// IPC.
#[test]
fn the_wire_carries_the_review_and_never_an_identity_or_the_target() {
    let target = target_ref();
    let kube = two_workload_kube();
    let outcome = prepare_restart(
        &kube,
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare read failed");
    let body = serde_json::to_value(&outcome).expect("the outcome serialises");
    assert_eq!(body["prepare"], "ready", "{body}");
    assert_eq!(body["review"]["review"], "proceed");
    assert_eq!(body["review"]["application"], "shop-prod");
    assert_eq!(body["review"]["workloads"][0]["name"], "api");
    assert_eq!(body["review"]["workloads"][0]["namespace"], "shop");
    assert_eq!(body["review"]["workloads"][0]["replicas"], 3);
    assert_eq!(
        body["plan"]["title"],
        "Restart application 'shop-prod' (2 workloads)"
    );
    assert_eq!(body["plan"]["class"], "bounded");
    assert_eq!(body["plan"]["changes"][0]["kind"], "Deployment");
    assert_eq!(body["plan"]["changes"][0]["object"], "api");
    assert!(
        body["plan"].get("payload").is_none(),
        "payload crossed IPC: {body}"
    );
    // No held identity and no target on the wire, caught by substring: the
    // fixture strings were chosen so none of them appears in any visible
    // fact.
    let wire = body.to_string();
    for opaque in [
        "deploy-uid-",
        "cr-uid-",
        "20api0",
        "30api0",
        "cluster-x",
        "argocd-uid-",
        "101",
    ] {
        assert!(!wire.contains(opaque), "the wire leaked `{opaque}`: {wire}");
    }

    // The refusals serialise under their tags.
    let refused = prepare_restart(
        &FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("applications.argoproj.io", "shop-prod"),
        ),
        &target,
        "shop-prod",
        super::RestartWorkloadChoice::Every,
        &CancellationToken::new(),
    )
    .expect("the prepare failed");
    let body = serde_json::to_value(&refused).unwrap();
    assert_eq!(body["prepare"], "refused", "{body}");
    assert_eq!(body["why"]["why"], "missing", "{body}");
    assert_eq!(body["why"]["selected"], "shop-prod");
    assert!(body.get("plan").is_none(), "{body}");

    // The record annotation key on the record row is the WI-1102 one.
    let (_, plan) = unpack(outcome);
    let record = &plan.changes[1];
    assert!(
        record
            .detail
            .as_deref()
            .is_some_and(|d| d.contains(RESTARTED_AT_ANNOTATION)),
        "{:?}",
        record
    );
}
