// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1119's unpin-review tests over [`FakeKube`]: the exact GETs and CALL
//! ORDER (the registration in `argocd` at the pinned `apps` visibility,
//! then the pin's ONE managed-fields CR read — the `--show-managed-fields`
//! argv, never a plain get), the named workload read rather than the
//! default and the sole default rather than a first-of-many pick, the
//! missing/ambiguous/duplicated/unplaced/unmeasured refusals that read
//! nothing further, absent CR vs denied read vs genuinely-unpinned, the
//! malformed annotation that is NOT a measured absence, and the ownership
//! verdicts from ACTUAL managed fields — unresolvable, Git-owned (the
//! shared guard and the native scan), foreign, co-owned, unowned and
//! extra-pin-manager-field — plus the FieldsV1 `.` self markers that must
//! NOT refuse. Both ready facts are pinned (pin and tag on the wire, tag
//! explicitly unavailable when the CR records none), and the wire carries
//! neither uid, resourceVersion, managedFields nor a raw repo URL. No
//! cluster, no subprocess, no clock — and zero mutations: nothing on this
//! path can write, and the call record proves it.

use serde_json::{json, Value};

use super::{
    current_pin, image_tag, prepare_unpin, CurrentPin, NoUnpinPlan, UnpinPrepared, UnpinScope,
};
use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::rollback::prepare::{PinManagerOwnership, RollbackObject};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    kube_error_kind, workload_cr_managed_fields_args, FakeKube, FakeReply, KubeErrorKind, KubeGet,
    KubeScope,
};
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

/// The EXACT registration GET the review must make: `get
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

/// The EXACT managed-fields CR read the review makes — the pin's own
/// `--show-managed-fields` argv. A plain `get` would strip managedFields and
/// answer an ownership question nobody asked; equality here proves the
/// flag's presence AND its position.
fn cr_read_argv(name: &str, namespace: &str) -> Vec<String> {
    workload_cr_managed_fields_args(name, namespace)
}

/// The visible managed registration the desktop's selected row names: the
/// managed label, the pinned apps project, the destination namespace, the
/// caller's `status.resources` and a current `targetRevision` of `main`.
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

/// The pin manager's entry as the apiserver writes it after the pin apply:
/// a MAIN-resource entry (no subresource) with `operation: "Apply"` — the
/// exact triple the release apply acts as — carrying the `.` self markers
/// on EVERY map the sparse document names plus the two pin keys. The exact
/// shape the ownership scan must accept without an extra-fields refusal.
fn pin_manager_entry() -> Value {
    json!({
        "manager": "apprafter-cli-pin",
        "operation": "Apply",
        "fieldsV1": {
            ".": {},
            "f:metadata": {
                ".": {},
                "f:annotations": {
                    ".": {},
                    "f:apprafter.io/image-pin": {},
                    "f:apprafter.io/image-pinned-at": {}
                }
            }
        }
    })
}

/// The workload's AppRafter Application CR as the pin's managed-fields read
/// answers it: identity facts, an OPTIONAL `apprafter.io/image-pin`
/// annotation (`Value::Null` leaves the key absent — the genuinely-unpinned
/// CR) whose value may be any JSON (a non-string is the malformed state),
/// an OPTIONAL `status.image.tag`, and `managed` as the ACTUAL
/// `metadata.managedFields` (`Value::Null` leaves the key absent — the
/// unmeasured answer).
fn workload_cr(
    name: &str,
    namespace: &str,
    pin: Value,
    tag: Option<&str>,
    managed: Value,
) -> Value {
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("cr-uid-{name}"),
            "resourceVersion": "3010"
        }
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

/// The pinned, properly owned CR the ready cases share: the pin annotation
/// present, the tag recorded, and ONE pin-manager entry with the normal `.`
/// self markers owning exactly the two pin annotations.
fn pinned_cr(name: &str, namespace: &str, tag: Option<&str>) -> Value {
    workload_cr(
        name,
        namespace,
        json!("ghcr.io/acme/web@sha256:aaa"),
        tag,
        json!([pin_manager_entry()]),
    )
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

fn unpack(outcome: UnpinPrepared) -> (UnpinScope, crate::op::Plan<super::UnpinPlanPayload>) {
    match outcome {
        UnpinPrepared::Ready { scope, plan } => (scope, *plan),
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

fn refused(outcome: UnpinPrepared) -> NoUnpinPlan {
    match outcome {
        UnpinPrepared::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The prepared outcome serialized for the wire — the text the no-leak
/// assertions below scan.
fn wire(prepared: &UnpinPrepared) -> String {
    serde_json::to_string(prepared).unwrap()
}

/// No identity fact and no raw repo URL may cross the wire: uid,
/// resourceVersion and managedFields ride the `#[serde(skip)]` payload
/// alone. The fixture strings are chosen so none of these substrings can
/// appear legitimately.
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

fn run(kube: &FakeKube, selected: &str, workload: Option<&str>) -> CoreResult<UnpinPrepared> {
    prepare_unpin(
        kube,
        &target_ref(),
        selected,
        workload,
        &CancellationToken::new(),
    )
}

/// Nothing is measured where nothing is answered: every case here passed
/// `assert_all_answered` implicitly by asserting the EXACT call list, which
/// also proves zero mutations — a write would add its own call.
fn assert_exactly(kube: &FakeKube, want: Vec<Vec<String>>) {
    assert_eq!(kube.calls(), want, "{:?}", kube.calls());
    assert!(kube.unanswered().is_empty(), "{:?}", kube.unanswered());
    assert!(kube.creates().is_empty(), "the review wrote something");
}

fn sole_web_registration() -> Value {
    registration(json!([workload_entry("web", Some("shop"))]), None)
}

// ---- addressing: named vs sole default, exact GET order ----

/// An explicitly named workload reads THAT workload's CR — the argv proves
/// the named pick and the exact two-read order (registration, then the ONE
/// managed-fields read). The sibling workload is never read.
#[test]
fn a_named_workload_reads_that_workloads_cr_in_the_exact_order() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(two_workloads(), None)),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", Some("web")).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (scope, _) = unpack(outcome);
    assert_eq!(
        (
            scope.application.as_str(),
            scope.workload.as_str(),
            scope.namespace.as_str()
        ),
        ("shop-prod", "web", "shop")
    );
}

/// Without a pick, a SINGLE-workload bundle resolves to its one workload —
/// the sole default. The same two reads, the same order.
#[test]
fn the_sole_workload_is_the_default_no_pick_is_needed() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (_, plan) = unpack(outcome);
    // The default pick rides the payload as `None` — the original request,
    // retained for the later executor.
    assert_eq!(plan.payload.pick, None);
}

/// A bundle of more than one without a pick is the typed ambiguity refusal:
/// the first workload is never picked, and NO CR is read.
#[test]
fn a_bundle_without_a_pick_is_refused_not_narrowed_to_the_first() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoUnpinPlan::AmbiguousWorkload { candidates } = why else {
        panic!("expected the ambiguity refusal, got {why:?}");
    };
    assert_eq!(candidates, vec!["api".to_string(), "web".to_string()]);
}

/// An explicit pick that names nothing the registration tracks is refused
/// with the bundle's actual names — never guessed past, and no CR read.
#[test]
fn an_unknown_workload_is_refused_with_the_bundles_names() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&registration(two_workloads(), None)),
    );
    let why = refused(run(&kube, "shop-prod", Some("db")).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoUnpinPlan::UnknownWorkload { asked, available } = why else {
        panic!("expected the unknown-workload refusal, got {why:?}");
    };
    assert_eq!(
        (asked.as_str(), available.as_slice()),
        ("db", ["api".to_string(), "web".to_string()].as_slice())
    );
}

/// A selected workload no namespace places is refused before anything is
/// read — a defaulted namespace would point the pin read at whatever shares
/// the name in the kubeconfig's default.
#[test]
fn an_unplaced_workload_is_refused_before_any_cr_read() {
    let reg = registration(
        json!([workload_entry("web", None)]),
        // The destination fallback removed too: the ref has no namespace at
        // all, which is the UNPLACED state, never a guessed default.
        Some(json!({ "spec": { "destination": { "namespace": null } } })),
    );
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        out(&reg),
    );
    let why = refused(run(&kube, "shop-prod", Some("web")).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    let NoUnpinPlan::UnplaceableWorkload { workload } = why else {
        panic!("expected the unplaced refusal, got {why:?}");
    };
    assert_eq!(workload, "web");
}

/// The same workload name tracked twice is an ambiguous selection — at both
/// call sites, named and unnamed — and nothing is read past the
/// registration.
#[test]
fn a_duplicated_workload_name_refuses_the_selection() {
    let duplicated = || {
        registration(
            json!([
                workload_entry("web", Some("shop")),
                workload_entry("web", Some("shop"))
            ]),
            None,
        )
    };
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // Named: the pick matches two tracked entries.
    let kube = FakeKube::new().on_get(&reg_get(), out(&duplicated()));
    let why = refused(run(&kube, "shop-prod", Some("web")).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::DuplicateWorkload {
            name: "web".to_string()
        }
    );
    // Unnamed: the sole-default scan sees the same duplication.
    let kube = FakeKube::new().on_get(&reg_get(), out(&duplicated()));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::DuplicateWorkload {
            name: "web".to_string()
        }
    );
}

/// An unmeasured inventory (`status.resources` absent or null) is NEVER a
/// measured zero and never an already-unpinned answer: named and unnamed
/// alike are the typed not-synced refusal, and no CR is read. A
/// measured-EMPTY inventory refuses the same way — no workload means no CR
/// to measure a pin on.
#[test]
fn an_unmeasured_or_empty_inventory_is_refused_never_read_as_zero() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) unmeasured: the key absent.
    let kube = FakeKube::new().on_get(
        &reg_get(),
        out(&registration(
            json!(null),
            Some(json!({ "status": { "resources": null } })),
        )),
    );
    let why = refused(run(&kube, "shop-prod", Some("web")).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: Some("web".to_string()),
        }
    );
    // (b) unmeasured, unnamed: `workload` is None, never a zero count.
    let kube = FakeKube::new().on_get(
        &reg_get(),
        out(&registration(
            json!(null),
            Some(json!({ "status": { "resources": null } })),
        )),
    );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: None,
        }
    );
    // (c) measured-empty: the array answered empty, and the state still
    // refuses — there is no CR to read a pin from.
    let kube = FakeKube::new().on_get(&reg_get(), out(&registration(json!([]), None)));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: None,
        }
    );
}

// ---- absent CR vs denied read vs genuinely unpinned ----

/// The apiserver's own NotFound on the CR read is the typed not-synced
/// refusal — the CLI's own "has not synced yet" state — NEVER an
/// already-unpinned no-op: no CR was read to measure a pin on. The exact
/// call order proves the CR read happened exactly once.
#[test]
fn an_absent_cr_is_not_synced_refusal_not_already_unpinned() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            not_found("applications.apprafter.io", "web"),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    assert_eq!(
        why,
        NoUnpinPlan::NotSynced {
            selected: "shop-prod".to_string(),
            workload: Some("web".to_string()),
        }
    );
}

/// A DENIED CR read is the read's own classified error — never folded into
/// an already-unpinned fact, never read as permission.
#[test]
fn a_denied_cr_read_is_the_reads_error_never_a_fact() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            forbidden("applications.apprafter.io", "web"),
        );
    let err = run(&kube, "shop-prod", None).expect_err("a forbidden read must fail");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    // The classification is the contract — the SAME classified kind every
    // read surfaces (however the seam words the error itself).
    assert_eq!(
        kube_error_kind(&err),
        Some(KubeErrorKind::Forbidden),
        "{err:?}"
    );
}

/// A CR that answers with the WRONG identity — another namespace, another
/// name, another kind — is not the object the read addressed: the typed
/// unholdable refusal, and the answered lookalike is never on the wire.
#[test]
fn a_lookalike_cr_answer_refuses_as_unholdable() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) wrong namespace.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "other", Some("v1.2.3"))),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }
    );
    // (b) wrong kind.
    let mut wrong_kind = pinned_cr("web", "shop", Some("v1.2.3"));
    wrong_kind["kind"] = json!("Deployment");
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(cr_read_argv("web", "shop"), out(&wrong_kind));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }
    );
    // (c) no holdable identity — a blank uid has nothing the executor's
    // preconditions could compare.
    let mut no_uid = pinned_cr("web", "shop", Some("v1.2.3"));
    no_uid["metadata"]["uid"] = json!("");
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(cr_read_argv("web", "shop"), out(&no_uid));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }
    );
    // Every lookalike refused at the same door, with the same two reads.
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

/// The registration answer itself must BE the Argo CD Application: a
/// lookalike that passes the visibility read but carries another kind, or
/// no holdable identity, refuses the whole review before any workload is
/// resolved.
#[test]
fn a_lookalike_or_unholdable_registration_refuses_before_any_workload_read() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) another kind under the right name, label and project.
    let mut wrong_kind = sole_web_registration();
    wrong_kind["kind"] = json!("Deployment");
    let kube = FakeKube::new().on_get(&reg_get(), out(&wrong_kind));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }
    );
    // (b) the kind is right but the identity is unholdable.
    let mut no_rv = sole_web_registration();
    no_rv["metadata"]["resourceVersion"] = json!("");
    let kube = FakeKube::new().on_get(&reg_get(), out(&no_rv));
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }
    );
}

// ---- the pin states: genuinely absent vs malformed ----

/// A CR read whole, carrying NO pin annotation, is the ONE
/// genuinely-unpinned answer: the typed no-op with no plan, the checked
/// workload and namespace on the wire, and exactly the two reads — zero
/// writes.
#[test]
fn a_genuinely_absent_pin_is_already_unpinned_with_no_plan() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            // The CR exists, holds managed fields, and carries no pin key.
            out(&workload_cr(
                "web",
                "shop",
                json!(null),
                Some("v1.2.3"),
                json!([managed_entry("apprafter-cli-pin", false, false)]),
            )),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let UnpinPrepared::AlreadyUnpinned {
        workload,
        namespace,
    } = outcome
    else {
        panic!("expected the already-unpinned no-op, got {outcome:?}");
    };
    assert_eq!((workload.as_str(), namespace.as_str()), ("web", "shop"));
    // The wire says what was checked and nothing else — and carries no
    // identity.
    let text = wire(&UnpinPrepared::AlreadyUnpinned {
        workload: workload.clone(),
        namespace: namespace.clone(),
    });
    assert_wire_carries_no_identity_or_repo(&text);
    assert!(text.contains("\"already_unpinned\""), "{text}");
}

/// A pin annotation whose value is not a string is MALFORMED — a refusal,
/// never a measured absence and never a plan over a value nobody could
/// read.
#[test]
fn a_malformed_pin_annotation_is_not_a_measured_absence() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) a number.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!(42),
                Some("v1.2.3"),
                json!([]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnreadablePin {
            workload: "web".to_string(),
        }
    );
    // (b) an object.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!({ "reference": "oops" }),
                Some("v1.2.3"),
                json!([]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnreadablePin {
            workload: "web".to_string(),
        }
    );
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

// ---- the ready review: pin, tag, warning, private payload ----

/// The ready review carries the ACTUAL pin and the recorded tag on the
/// wire, the roll-forward warning on the plan row, the bounded class — and
/// privately the two held identities, the pin read at review, the pin
/// manager's measured ownership and the ORIGINAL pick. The wire carries no
/// identity fact and no raw repo URL.
#[test]
fn a_ready_review_carries_the_actual_pin_tag_and_warning_and_holds_identity_privately() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (scope, plan) = unpack(outcome);
    assert_eq!(plan.class, PlanClass::Bounded);
    assert_eq!(
        plan.title,
        "Un-pin workload 'web' of application 'shop-prod'"
    );
    // The typed facts: actual pin, tag, workload and namespace.
    assert_eq!(
        (
            scope.application.as_str(),
            scope.workload.as_str(),
            scope.namespace.as_str()
        ),
        ("shop-prod", "web", "shop")
    );
    assert_eq!(scope.pin, "ghcr.io/acme/web@sha256:aaa");
    assert_eq!(scope.tag.as_deref(), Some("v1.2.3"));
    // ONE plan row — the workload — carrying the roll-forward warning.
    let shapes: Vec<(&str, &str, ChangeAction)> = plan
        .changes
        .iter()
        .map(|c| (c.kind.as_str(), c.object.as_str(), c.action))
        .collect();
    assert_eq!(shapes, vec![("Application", "web", ChangeAction::Update)]);
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(
        detail.contains("held at ghcr.io/acme/web@sha256:aaa"),
        "{detail}"
    );
    assert!(detail.contains("v1.2.3"), "{detail}");
    assert!(detail.contains("may roll forward"), "{detail}");
    // The private payload: both identities, the pin, the measured
    // ownership, the original pick.
    assert_eq!(
        plan.payload.registration,
        ObjectIdentity {
            uid: "argocd-uid-shop-prod".to_string(),
            resource_version: "101".to_string(),
        }
    );
    assert_eq!(
        plan.payload.workload_cr,
        ObjectIdentity {
            uid: "cr-uid-web".to_string(),
            resource_version: "3010".to_string(),
        }
    );
    assert_eq!(plan.payload.pin, "ghcr.io/acme/web@sha256:aaa");
    assert_eq!(
        plan.payload.pin_manager,
        PinManagerOwnership {
            owns_pin: true,
            owns_at: true,
            owns_other_fields: false,
        }
    );
    assert_eq!(plan.payload.pick, None);
    // And the wire is clean.
    assert_wire_carries_no_identity_or_repo(&wire(&UnpinPrepared::Ready {
        scope,
        plan: Box::new(plan),
    }));
}

/// A named pick rides the payload as the ORIGINAL request — the executor
/// re-resolves THAT choice, never a re-guessed sole pick.
#[test]
fn a_named_pick_is_retained_in_the_payload() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&registration(two_workloads(), None)),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", Some("web")).expect("read failed");
    let (_, plan) = unpack(outcome);
    assert_eq!(plan.payload.pick, Some("web".to_string()));
}

/// A CR that records NO tag reviews ready with the tag EXPLICITLY
/// unavailable on the wire — `null`, never a placeholder word — and the
/// plan row wording that says so.
#[test]
fn a_missing_tag_is_explicitly_unavailable_never_a_placeholder() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", None)),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    let (scope, plan) = unpack(outcome);
    assert_eq!(scope.tag, None);
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(detail.contains("its recorded tag"), "{detail}");
    assert!(detail.contains("may roll forward"), "{detail}");
    let text = wire(&UnpinPrepared::Ready {
        scope,
        plan: Box::new(plan),
    });
    assert_wire_carries_no_identity_or_repo(&text);
    // The CLI's placeholder word never leaks through the core.
    assert!(!text.contains("its tag"), "placeholder on the wire: {text}");
}

// ---- ownership, judged from the ACTUAL managed fields ----

/// No `metadata.managedFields` at all (absent, null, or not an array) is
/// UNMEASURED ownership — refused, never read as ownerless.
#[test]
fn an_unmeasured_ownership_answer_refuses_the_plan() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unresolvable = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::UnresolvablePinOwnership {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) the key absent.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!(null),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unresolvable(why);
    // (b) null.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!(null),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unresolvable(why);
    // (c) not an array.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!("nonsense"),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unresolvable(why);
    // (d) a malformed entry — one with NO fieldsV1 — says nothing
    // identifiable about who owns what.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Update"
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unresolvable(why);
    // (e) an owner with NO nameable manager — unidentifiable, never an
    // anonymous owner to prune through.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "fieldsV1": { "f:metadata": { "f:annotations": {
                        "f:apprafter.io/image-pin": {}
                    }}}
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unresolvable(why);
}

/// An Argo-CD-shaped owner of the pin annotation refuses, both through the
/// SHARED WI-1109 guard (the JSON-Pointer spelling on the literal-slash
/// key) and through the native scan of EITHER pin annotation.
#[test]
fn a_git_owned_pin_refuses() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_git = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::GitOwnedPin {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) the shared guard: an argocd manager owning the PIN annotation
    // (the literal-slash key, nested as the guard's `~1` pointer resolves).
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([managed_entry("argocd-controller", true, false)]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_git(why);
    // (b) the native scan: an argo-CD-shaped manager owning ONLY the
    // timestamp annotation — the guard does not address that key, the scan
    // does.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([managed_entry("application-controller", false, true)]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_git(why);
}

/// A pin annotation owned by a manager this project does not know is
/// named and refused — never read as permission to prune.
#[test]
fn a_foreign_owned_pin_names_the_manager_and_refuses() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([managed_entry("deploy-bot", true, false)]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::ForeignPinOwner {
            workload: "web".to_string(),
            manager: "deploy-bot".to_string(),
        }
    );
}

/// MORE THAN ONE manager owning the pin annotations — two strangers, or
/// our manager beside a stranger — refuses with EVERY manager named.
#[test]
fn a_co_owned_pin_refuses_with_every_manager_named() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) two strangers.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([
                    managed_entry("deploy-bot", true, false),
                    managed_entry("helm-tiller", false, true)
                ]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::CoOwnedPin {
            workload: "web".to_string(),
            managers: vec!["deploy-bot".to_string(), "helm-tiller".to_string()],
        }
    );
    // (b) our manager beside a stranger: the release apply would prune a
    // field the stranger holds.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([
                    pin_manager_entry(),
                    managed_entry("deploy-bot", true, false)
                ]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::CoOwnedPin {
            workload: "web".to_string(),
            managers: vec!["apprafter-cli-pin".to_string(), "deploy-bot".to_string()],
        }
    );
}

/// A pin annotation NO manager owns — a measured empty ownership, or our
/// manager's MAIN `Apply` entry owning only the timestamp — refuses: a pin
/// not proven owned by the release apply's manager would survive the
/// sparse apply while the caller is told it is gone.
#[test]
fn an_unproven_ownership_refuses_the_plan() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unowned = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::UnownedPin {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) the pin annotation present, managedFields a MEASURED empty array
    // — nobody owns it.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unowned(why);
    // (b) our manager's MAIN `Apply` entry owns ONLY the timestamp: the pin
    // itself is not proven ours, and the sparse apply would prune the
    // timestamp and leave the pin.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Apply",
                    "fieldsV1": { "f:metadata": { "f:annotations": {
                        "f:apprafter.io/image-pinned-at": {}
                    }}}
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unowned(why);
}

/// The pin manager owning anything substantive beyond the two pin
/// annotations refuses: the release apply carries EMPTY annotations and
/// server-side apply would prune those fields too.
#[test]
fn extra_fields_the_pin_manager_owns_refuse_the_plan() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_extra = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::ExtraPinManagerFields {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) another annotation key.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Apply",
                    "fieldsV1": { "f:metadata": { "f:annotations": {
                        "f:apprafter.io/image-pin": {},
                        "f:apprafter.io/image-pinned-at": {},
                        "f:apprafter.io/custom-note": {}
                    }}}
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_extra(why);
    // (b) a spec field — an associative-list entry's k:/v markers are real
    // fields the apply would prune, so a bare f:spec key refuses too.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Apply",
                    "fieldsV1": {
                        "f:metadata": { "f:annotations": {
                            "f:apprafter.io/image-pin": {}
                        }},
                        "f:spec": { "k:{\"inputs\":[]}": {} }
                    }
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_extra(why);
    // (c) a `.` self marker WITH CONTENT — not the map-holds-itself
    // marker, and not accepted.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Apply",
                    "fieldsV1": {
                        ".": { "f:metadata": {} },
                        "f:metadata": { "f:annotations": {
                            "f:apprafter.io/image-pin": {},
                            "f:apprafter.io/image-pinned-at": {}
                        }}
                    }
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_extra(why);
}

/// The NORMAL FieldsV1 shape — the `.` self markers on every map the sparse
/// document names, and nothing else — reviews ready: the markers cost
/// nothing and prune nothing.
#[test]
fn the_normal_self_markers_do_not_refuse_the_plan() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (_, plan) = unpack(outcome);
    assert_eq!(
        plan.payload.pin_manager,
        PinManagerOwnership {
            owns_pin: true,
            owns_at: true,
            owns_other_fields: false,
        }
    );
}

// ---- the doors that read nothing ----

/// A blank selection reads nothing, and a cancel that landed before the
/// review is the typed error — before anything is asked. No name rule is
/// second-guessed here: a non-Kubernetes name answers `None` at the seam
/// and is `Missing` with every other no-match.
#[test]
fn a_blank_selection_and_a_pre_cancelled_token_read_nothing() {
    // (a) blank.
    let kube = FakeKube::new();
    let why = refused(run(&kube, "   ", None).expect("read failed"));
    assert_exactly(&kube, vec![]);
    assert_eq!(
        why,
        NoUnpinPlan::InvalidName {
            name: String::new(),
        }
    );
    // (b) pre-cancelled.
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err =
        prepare_unpin(&kube, &target_ref(), "shop-prod", None, &cancel).expect_err("pre-cancelled");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_exactly(&kube, vec![]);
}

/// Nothing answers a name that cannot be a Kubernetes object: the seam's
/// own rule, one `Missing` with every other no-match.
#[test]
fn a_missing_registration_refuses_without_follow_ups() {
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("shop-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("applications.argoproj.io", "shop-prod"),
    );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_exactly(&kube, vec![registration_get_argv("shop-prod")]);
    assert_eq!(
        why,
        NoUnpinPlan::Missing {
            selected: "shop-prod".to_string(),
        }
    );
}

// ---- the shared pin/tag extraction ----

/// The extraction the CLI's `plan_unpin` and this review share: the pin
/// annotation's three states and the tag's absence, over the CLI's own
/// pointers — where ONLY a valid metadata object without an annotations
/// container, or an annotations object without the pin key, is a measured
/// absence.
#[test]
fn the_shared_extraction_reads_pin_and_tag_by_the_cli_pointers() {
    let pinned = workload_cr(
        "web",
        "shop",
        json!("ghcr.io/acme/web@sha256:aaa"),
        Some("v1.2.3"),
        json!([]),
    );
    assert_eq!(
        current_pin(&pinned),
        CurrentPin::Pinned("ghcr.io/acme/web@sha256:aaa".to_string())
    );
    assert_eq!(image_tag(&pinned).as_deref(), Some("v1.2.3"));
    // Measured absence 1: a valid metadata object with NO annotations
    // container.
    let bare = workload_cr("web", "shop", json!(null), None, json!([]));
    assert_eq!(current_pin(&bare), CurrentPin::Absent);
    assert_eq!(image_tag(&bare), None);
    // Measured absence 2: an annotations OBJECT without the pin key.
    let other_key = merge_annotations(json!({ "other/key": "x" }));
    assert_eq!(current_pin(&other_key), CurrentPin::Absent);
    // An EMPTY annotations object is the same measured absence.
    let empty = merge_annotations(json!({}));
    assert_eq!(current_pin(&empty), CurrentPin::Absent);
    // Everything else is unreadable — NOT a measured absence.
    let numeric = workload_cr("web", "shop", json!(7), None, json!([]));
    assert_eq!(current_pin(&numeric), CurrentPin::Unreadable);
    let explicit_null = merge_annotations(json!({ "apprafter.io/image-pin": null }));
    assert_eq!(current_pin(&explicit_null), CurrentPin::Unreadable);
    let object_value = merge_annotations(json!({ "apprafter.io/image-pin": {} }));
    assert_eq!(current_pin(&object_value), CurrentPin::Unreadable);
    let null_container = merge_annotations(json!(null));
    assert_eq!(current_pin(&null_container), CurrentPin::Unreadable);
    let array_container = merge_annotations(json!([]));
    assert_eq!(current_pin(&array_container), CurrentPin::Unreadable);
}

/// Rebuild the fixture CR with `annotations` as its EXACT
/// `metadata.annotations` value (null → an explicit JSON null container).
fn merge_annotations(annotations: Value) -> Value {
    let mut cr = workload_cr("web", "shop", json!(null), None, json!([]));
    cr["metadata"]["annotations"] = annotations;
    cr
}

// ---- the gate's measured-absence regressions (WI-1119 round 2) ----

/// An annotations container that is null or an array — and a pin key
/// present with an EXPLICIT null — is malformed, never a measured absence:
/// refused as unreadable, never reported already-unpinned, never prepared.
#[test]
fn malformed_annotation_states_are_not_measured_absences() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unreadable = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::UnreadablePin {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) annotations container null.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&merge_annotations(json!(null))),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unreadable(why);
    // (b) annotations container an array.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&merge_annotations(json!(["not", "a", "map"]))),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unreadable(why);
    // (c) the pin key present with an explicit JSON null.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&merge_annotations(
                json!({ "apprafter.io/image-pin": null }),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unreadable(why);
    // Every unreadable state refused at the same door, with the same two
    // reads and zero writes.
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

/// A blank or whitespace-only pin annotation holds the key without holding
/// a pin: refused as unusable — never prepared into a release plan, never
/// reported already-unpinned — with the value never repeated on the wire.
#[test]
fn a_blank_or_whitespace_pin_is_refused_never_prepared() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unusable = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::UnusablePin {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // (a) whitespace — with PROVEN main-Apply ownership beside it, exactly
    // the shape that must never reach a plan.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("   "),
                None,
                json!([pin_manager_entry()]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unusable(why);
    // (b) empty string.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!(""),
                None,
                json!([pin_manager_entry()]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unusable(why);
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

// ---- the gate's manager+operation+subresource regressions ----

/// A pin-manager MAIN entry that is NOT a clean `Apply` — `operation:
/// "Update"`, a MISSING operation, an explicit null, or an invalid
/// spelling — proves nothing the main-resource release apply needs, even
/// with the full pin field set under it: fail closed, never prepared.
#[test]
fn a_main_entry_without_a_clean_apply_operation_fails_closed() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let expect_unproven = |why: NoUnpinPlan| {
        assert_eq!(
            why,
            NoUnpinPlan::UnprovenApplyOwnership {
                workload: "web".to_string(),
            },
            "{why:?}"
        );
    };
    // The fixed field set each shape carries: both pin annotations.
    let fieldset = json!({ "f:metadata": { "f:annotations": {
        "f:apprafter.io/image-pin": {},
        "f:apprafter.io/image-pinned-at": {}
    }}});
    // (a) operation "Update".
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Update",
                    "fieldsV1": fieldset
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unproven(why);
    // (b) operation missing.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{ "manager": "apprafter-cli-pin", "fieldsV1": fieldset }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unproven(why);
    // (c) operation explicit null.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": null,
                    "fieldsV1": fieldset
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unproven(why);
    // (d) invalid operation spelling — not the apiserver's own word.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "apply",
                    "fieldsV1": fieldset
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    expect_unproven(why);
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

/// A pin-manager entry on a DIFFERENT surface — `subresource: "status"` —
/// alone proves nothing about the main resource's pin, whatever field set
/// it carries: the release apply does not act on /status. Fail closed.
#[test]
fn a_status_subresource_entry_alone_proves_no_main_ownership() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                None,
                json!([{
                    "manager": "apprafter-cli-pin",
                    "operation": "Apply",
                    "subresource": "status",
                    "fieldsV1": { "f:metadata": { "f:annotations": {
                        "f:apprafter.io/image-pin": {},
                        "f:apprafter.io/image-pinned-at": {}
                    }}}
                }]),
            )),
        );
    let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
    assert_eq!(
        why,
        NoUnpinPlan::UnprovenApplyOwnership {
            workload: "web".to_string(),
        }
    );
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
}

/// The converse the gate demands: a VALID dedicated main `Apply` owner of
/// exactly the two pin annotations, beside a dedicated `/status` entry on
/// `status.phase`, stays READY — the main sparse apply can neither be
/// authorized nor pruned by a status entry, so the status entry is neither
/// ownership nor an extra field.
#[test]
fn a_valid_main_apply_owner_with_a_dedicated_status_entry_stays_ready() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("v1.2.3"),
                json!([
                    pin_manager_entry(),
                    {
                        "manager": "apprafter-cli-pin",
                        "operation": "Apply",
                        "subresource": "status",
                        "fieldsV1": { "f:status": { "f:phase": {} } }
                    }
                ]),
            )),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (_, plan) = unpack(outcome);
    assert_eq!(
        plan.payload.pin_manager,
        PinManagerOwnership {
            owns_pin: true,
            owns_at: true,
            owns_other_fields: false,
        }
    );
}

/// Same-manager fields on a MAIN entry that is NOT the release apply's
/// shape (an Update entry) are NOT prunable by that apply and claim
/// nothing of the pin: a valid main `Apply` owner beside one — extra
/// annotation or a bare `f:spec` — stays ready.
#[test]
fn a_main_update_entry_beside_a_valid_apply_owner_does_not_refuse() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // The benign extra-update shapes: the same-name Update entry owns only
    // fields the release apply does not prune and none of the pin keys.
    let benign = vec![
        (
            "another annotation",
            json!({ "f:metadata": { "f:annotations": { "f:apprafter.io/other-note": {} } } }),
        ),
        (
            "a bare f:spec",
            json!({ "f:spec": { "k:{\"inputs\":[]}": {} } }),
        ),
    ];
    for (label, fields_v1) in benign {
        let kube = FakeKube::new()
            .on_get(&reg_get(), out(&sole_web_registration()))
            .on(
                cr_read_argv("web", "shop"),
                out(&workload_cr(
                    "web",
                    "shop",
                    json!("ghcr.io/acme/web@sha256:aaa"),
                    Some("v1.2.3"),
                    json!([
                        pin_manager_entry(),
                        {
                            "manager": "apprafter-cli-pin",
                            "operation": "Update",
                            "fieldsV1": fields_v1
                        }
                    ]),
                )),
            );
        let outcome = run(&kube, "shop-prod", None).expect("read failed");
        assert_exactly(
            &kube,
            vec![
                registration_get_argv("shop-prod"),
                cr_read_argv("web", "shop"),
            ],
        );
        let (_, plan) = unpack(outcome);
        assert_eq!(
            plan.payload.pin_manager,
            PinManagerOwnership {
                owns_pin: true,
                owns_at: true,
                owns_other_fields: false,
            },
            "{label}"
        );
    }
}

// ---- the same-name co-claim gate (WI-1119 round 3) ----

/// The pin manager holding a pin annotation through a MAIN entry that is
/// NOT a clean `Apply` — `Update`, missing, null, or invalid operation —
/// refuses EVEN BESIDE its own matching `Apply` entry claiming the same
/// key: a sparse reapply relinquishes only the Apply entry, so the other
/// entry's claim may keep the pin alive. Either pin annotation counts.
#[test]
fn a_same_name_non_apply_main_entry_claiming_a_pin_annotation_refuses_even_beside_a_matching_apply()
{
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    let claims = |annotations: Value, operation: Value| {
        let mut entry = json!({
            "manager": "apprafter-cli-pin",
            "fieldsV1": { "f:metadata": { "f:annotations": annotations } }
        });
        if !operation.is_null() {
            entry["operation"] = operation;
        }
        entry
    };
    let pin = || json!({ "f:apprafter.io/image-pin": {} });
    let at = || json!({ "f:apprafter.io/image-pinned-at": {} });
    let both = || json!({ "f:apprafter.io/image-pin": {}, "f:apprafter.io/image-pinned-at": {} });
    // The gate's exact shape FIRST: Apply owning the pin, then Update
    // owning the same key.
    let cases: Vec<(&str, Value)> = vec![
        (
            "Apply(pin) + Update(pin) — the gate's shape",
            json!([pin_manager_entry(), claims(pin(), json!("Update"))]),
        ),
        (
            "Apply(pin+at) + missing operation(pin)",
            json!([pin_manager_entry(), claims(pin(), json!(null))]),
        ),
        (
            "Apply(pin) + Update(at) — either pin annotation counts",
            json!([pin_manager_entry(), claims(at(), json!("Update"))]),
        ),
        (
            "Apply(pin) + invalid operation(both)",
            json!([pin_manager_entry(), claims(both(), json!("Merge"))]),
        ),
        (
            "Apply(pin+at) + lowercase apply(pin) — not the apiserver's word",
            json!([pin_manager_entry(), claims(pin(), json!("apply"))]),
        ),
    ];
    for (label, managed) in cases {
        let kube = FakeKube::new()
            .on_get(&reg_get(), out(&sole_web_registration()))
            .on(
                cr_read_argv("web", "shop"),
                out(&workload_cr(
                    "web",
                    "shop",
                    json!("ghcr.io/acme/web@sha256:aaa"),
                    Some("v1.2.3"),
                    managed,
                )),
            );
        let why = refused(run(&kube, "shop-prod", None).expect("read failed"));
        assert_eq!(
            why,
            NoUnpinPlan::UnrelinquishablePin {
                workload: "web".to_string(),
            },
            "{label}"
        );
        assert_exactly(
            &kube,
            vec![
                registration_get_argv("shop-prod"),
                cr_read_argv("web", "shop"),
            ],
        );
    }
}

// ---- the gate's no-leak regression ----

/// A pin or tag whose shape carries a credential — URL userinfo, a query,
/// a fragment — is WITHHELD from the wire and the plan rows as
/// `<redacted>`: a fact measured and hidden, never a fact claimed absent.
/// The full values stay in the Rust-side payload, which never serialises.
#[test]
fn credential_bearing_pin_and_tag_values_are_redacted_on_the_wire() {
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("shop-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            out(&sole_web_registration()),
        )
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("https://user:supersecret@registry.example/repo@sha256:aaa?token=leak"),
                Some("v1.2.3"),
                json!([pin_manager_entry()]),
            )),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    assert_exactly(
        &kube,
        vec![
            registration_get_argv("shop-prod"),
            cr_read_argv("web", "shop"),
        ],
    );
    let (scope, plan) = unpack(outcome);
    // The wire facts are the marker, not the value.
    assert_eq!(scope.pin, "<redacted>");
    // The payload keeps what the later executor compares.
    assert_eq!(
        plan.payload.pin,
        "https://user:supersecret@registry.example/repo@sha256:aaa?token=leak"
    );
    // The plan row carries the marker too.
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(detail.contains("<redacted>"), "{detail}");
    // The whole serialized outcome leaks neither credential.
    let text = wire(&UnpinPrepared::Ready {
        scope,
        plan: Box::new(plan),
    });
    assert!(
        !text.contains("supersecret"),
        "credential on the wire: {text}"
    );
    assert!(
        !text.contains("token=leak"),
        "credential on the wire: {text}"
    );
    assert!(text.contains("<redacted>"), "{text}");
}

/// A credential-bearing TAG is withheld as `<redacted>` — still `Some`
/// (the tag EXISTS; only its value is hidden), never folded into the
/// "recorded none" arm — while an ordinary tag passes through.
#[test]
fn a_credential_bearing_tag_is_withheld_not_denied() {
    let reg_get = || KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    };
    // (a) the withheld case.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&workload_cr(
                "web",
                "shop",
                json!("ghcr.io/acme/web@sha256:aaa"),
                Some("https://user:pw@host/tag?x=1"),
                json!([pin_manager_entry()]),
            )),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    let (scope, plan) = unpack(outcome);
    assert_eq!(scope.tag, Some("<redacted>".to_string()));
    let text = wire(&UnpinPrepared::Ready {
        scope,
        plan: Box::new(plan),
    });
    assert!(!text.contains("user:pw"), "credential on the wire: {text}");
    // (b) the ordinary tag passes through untouched.
    let kube = FakeKube::new()
        .on_get(&reg_get(), out(&sole_web_registration()))
        .on(
            cr_read_argv("web", "shop"),
            out(&pinned_cr("web", "shop", Some("v1.2.3"))),
        );
    let outcome = run(&kube, "shop-prod", None).expect("read failed");
    let (scope, _) = unpack(outcome);
    assert_eq!(scope.tag.as_deref(), Some("v1.2.3"));
}
