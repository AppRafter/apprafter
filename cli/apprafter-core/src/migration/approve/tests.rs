// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1185's focused prepare cases over the ONE fake rig: the exact
//! `namespace/name` point GET (never a bare-name search, no follow-up), the
//! literal-pending phase gate (the list's pending default never applies to
//! the write — a missing, null or empty phase refuses with the absence
//! carried), the holdable identity gate, the whole typed detail as the
//! reviewed content (hash present or explicitly absent), and every
//! refusal holding nothing. A denied read is the classified `Err`, never a
//! `Missing` fact; a replaced lookalike answers `Missing`; no uid, no
//! resourceVersion and no raw object ever reaches the wire.

use serde_json::{json, Value};

use super::{
    prepare_migration_approval, ApprovePrepared, NoMigrationApproval, PHASE_PENDING_APPROVAL,
};
use crate::cancel::CancellationToken;
use crate::error::CoreError;
use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeScope};
use crate::target_ref::TargetRef;

/// The EXACT point GET the prepare makes — the plan's own argv, never a
/// search.
fn plan_get() -> KubeGet<'static> {
    KubeGet {
        resource: "migrationplan",
        name: Some("shop-1"),
        scope: KubeScope::Namespace("shop"),
    }
}

/// A target that exists in a scratch store at resolution time — exactly how
/// a desktop tab binds its target.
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

/// One MigrationPlan at the exact address: uid/rv held, the pending phase,
/// the classification and the approval content hash the review reads off it
/// verbatim. `phase: None` leaves `status` absent entirely (the list's
/// own no-status case); `hash: None` omits `spec.trigger`'s hash (a legacy
/// plan).
fn plan(uid: &str, rv: &str, phase: Option<Value>, hash: Option<&str>) -> Value {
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
            "scope": { "type": "app", "application": { "ref": { "name": "shop", "namespace": "shop" }, "environment": "prod" } },
            "trigger": { "type": "spec-change", "field": "spec.needs", "from": {"db": "pg16"}, "to": {"db": "pg17"} },
            "risks": { "classification": "data-migration", "classifications": ["data-migration", "requires-restart"] },
            "changes": [ { "type": "needs-change", "field": "needs.db", "classification": "data-migration", "severity": 3, "from": "pg16", "to": "pg17" } ],
            "plan": [ { "step": 1, "action": "backup", "estimatedDuration": "5m", "reversible": false } ],
            "approvers": ["alice@company.com"]
        }
    });
    if let Some(phase) = phase {
        plan["status"]["phase"] = phase;
    }
    if let Some(hash) = hash {
        plan["spec"]["trigger"]["approvedSpecHash"] = json!(hash);
    }
    plan
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

fn pending_plan(uid: &str, rv: &str, hash: Option<&str>) -> Value {
    plan(uid, rv, Some(json!(PHASE_PENDING_APPROVAL)), hash)
}

/// The confirmed review, prepared FOR REAL over `reads` — never hand-built.
fn prepared(
    reads: &FakeKube,
    target: &TargetRef,
) -> (Value, crate::op::Plan<super::ApprovePlanPayload>) {
    match prepare_migration_approval(reads, target, "shop", "shop-1", &CancellationToken::new())
        .expect("the prepare read failed")
    {
        ApprovePrepared::Ready { detail, plan } => (serde_json::to_value(&*detail).unwrap(), *plan),
        other => panic!("expected a ready review, got {other:?}"),
    }
}

// ---- the exact read ----

/// The prepare is ONE exact point GET — the plan's own argv (the exact
/// namespace and name, never a bare-name search) — and nothing else: no
/// list, no sibling, no second read.
#[test]
fn the_prepare_is_one_exact_point_get_at_the_exact_address() {
    let target = target_ref("cluster-x");
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&pending_plan("uid-shop-1", "420", Some("sha256:abc123"))),
    );
    let prepared =
        prepare_migration_approval(&reads, &target, "shop", "shop-1", &CancellationToken::new())
            .expect("the prepare read failed");
    assert!(
        matches!(prepared, ApprovePrepared::Ready { .. }),
        "{prepared:?}"
    );
    assert_eq!(reads.calls(), [plan_get().args()], "{:?}", reads.calls());
    assert!(reads.unanswered().is_empty(), "{:?}", reads.unanswered());
}

// ---- the ready review: the whole typed detail, the held bindings ----

/// A pending plan prepares the review: the whole typed detail is the
/// reviewed content (identity, scope, trigger with its hash, risks,
/// changes, steps, approvers), the plan is BOUNDED with one factual row,
/// and the payload binds the exact target, address and held identity — none
/// of which ever serialises.
#[test]
fn a_pending_plan_prepares_the_whole_detail_with_its_bindings() {
    let target = target_ref("cluster-x");
    let reads = FakeKube::new().on_get(
        &plan_get(),
        out(&pending_plan("uid-shop-1", "420", Some("sha256:abc123"))),
    );
    let (detail, plan) = prepared(&reads, &target);
    // The reviewed content: identity, phase, trigger's hash, the risks and
    // the changes roll-up — the facts the review is about.
    assert_eq!(detail["namespace"], json!("shop"), "{detail}");
    assert_eq!(detail["name"], json!("shop-1"), "{detail}");
    assert_eq!(detail["phase"], json!("pending-approval"), "{detail}");
    assert_eq!(
        detail["trigger"]["approvedSpecHash"],
        json!("sha256:abc123"),
        "{detail}"
    );
    assert_eq!(
        detail["risks"]["classification"],
        json!("data-migration"),
        "{detail}"
    );
    assert_eq!(detail["changes"][0]["field"], json!("needs.db"), "{detail}");
    assert_eq!(
        detail["planSteps"][0]["action"],
        json!("backup"),
        "{detail}"
    );
    // The bounded plan: one factual row, the controller-executes fact on
    // it, the classification riding when the plan carries one.
    assert_eq!(plan.class, crate::op::PlanClass::Bounded);
    assert_eq!(
        plan.title, "Approve migration plan 'shop-1' in 'shop'",
        "{plan:?}"
    );
    assert_eq!(plan.changes.len(), 1, "{plan:?}");
    assert_eq!(plan.changes[0].kind, "MigrationPlan", "{plan:?}");
    assert_eq!(plan.changes[0].object, "shop-1", "{plan:?}");
    assert_eq!(plan.changes[0].action, crate::op::ChangeAction::Update);
    let row = plan.changes[0].detail.as_deref().unwrap_or_default();
    assert!(
        row.contains("status.phase") && row.contains("controller"),
        "{row}"
    );
    assert!(row.contains("data-migration"), "{row}");
    assert!(!row.contains("uid-shop-1") && !row.contains("420"), "{row}");
    // The payload's private bindings: the exact target, address, identity.
    assert_eq!(plan.payload.target, target);
    assert_eq!(plan.payload.namespace, "shop");
    assert_eq!(plan.payload.name, "shop-1");
    assert_eq!(plan.payload.identity.uid, "uid-shop-1");
    assert_eq!(plan.payload.identity.resource_version, "420");
    // Nothing private crosses the wire, whatever arm it is.
    let wire = serde_json::to_string(&prepared_value(&reads, &target)).unwrap();
    assert!(
        !wire.contains("uid-shop-1")
            && !wire.contains("\"420\"")
            && !wire.contains("resourceVersion"),
        "{wire}"
    );
}

fn prepared_value(reads: &FakeKube, target: &TargetRef) -> Value {
    serde_json::to_value(
        prepare_migration_approval(reads, target, "shop", "shop-1", &CancellationToken::new())
            .unwrap(),
    )
    .unwrap()
}

/// A legacy plan with no `spec.trigger.approvedSpecHash` prepares the
/// review all the same — the hash is the OPERATOR's consume gate, and the
/// wire carries the explicit absence (`None`), never a guessed hash and
/// never a refusal this slice does not own.
#[test]
fn a_hashless_plan_prepares_with_the_explicit_absence() {
    let target = target_ref("cluster-x");
    let reads = FakeKube::new().on_get(&plan_get(), out(&pending_plan("uid-shop-1", "420", None)));
    let (detail, plan) = prepared(&reads, &target);
    // The shipped detail wire carries an absent hash as an explicit JSON
    // null (the D.7 read shape) — the absence, never a guessed hash.
    assert!(detail["trigger"]["approvedSpecHash"].is_null(), "{detail}");
    assert_eq!(plan.payload.identity.uid, "uid-shop-1");
}

// ---- the phase gate: the literal pending one, or no write ----

/// A missing, null or empty actual phase is NOT pending for the write: the
/// list's pending default never applies here. The refusal carries the
/// explicit absence — the `observed` property OMITTED from the wire — and
/// no plan exists.
#[test]
fn a_missing_null_or_empty_phase_is_not_pending_and_refuses_with_the_absence() {
    let target = target_ref("cluster-x");
    for raw in [
        // No status at all.
        plan("uid-shop-1", "420", None, Some("sha256:abc123")),
        // An explicit null.
        plan(
            "uid-shop-1",
            "420",
            Some(Value::Null),
            Some("sha256:abc123"),
        ),
        // An empty string.
        plan("uid-shop-1", "420", Some(json!("")), Some("sha256:abc123")),
    ] {
        let reads = FakeKube::new().on_get(&plan_get(), out(&raw));
        let prepared = prepare_migration_approval(
            &reads,
            &target,
            "shop",
            "shop-1",
            &CancellationToken::new(),
        )
        .expect("the gate refusal is a typed Ok");
        match prepared {
            ApprovePrepared::Refused {
                why:
                    NoMigrationApproval::NotPending {
                        ref namespace,
                        ref name,
                        ref observed,
                    },
            } => {
                assert_eq!((namespace.as_str(), name.as_str()), ("shop", "shop-1"));
                assert_eq!(*observed, None, "{raw}");
            }
            other => panic!("expected not_pending with no observed value, got {other:?}"),
        }
        // The absence is OMITTED from the wire, never null.
        let wire = serde_json::to_string(&prepared).unwrap();
        assert!(!wire.contains("observed"), "{wire}");
        assert!(wire.contains("\"prepare\":\"refused\""), "{wire}");
    }
}

/// A plan whose phase is recorded but not the literal pending one refuses
/// with the observed value verbatim — `approved` is `approved`, never a
/// pending anything, and a plan already decided holds nothing.
#[test]
fn a_non_pending_phase_refuses_with_the_observed_value() {
    let target = target_ref("cluster-x");
    for observed_str in [
        "approved",
        "rejected",
        "completed",
        "executing",
        "AwaitingMigrationApproval",
    ] {
        let reads = FakeKube::new().on_get(
            &plan_get(),
            out(&plan(
                "uid-shop-1",
                "420",
                Some(json!(observed_str)),
                Some("sha256:abc123"),
            )),
        );
        let prepared = prepare_migration_approval(
            &reads,
            &target,
            "shop",
            "shop-1",
            &CancellationToken::new(),
        )
        .expect("the gate refusal is a typed Ok");
        match prepared {
            ApprovePrepared::Refused {
                why: NoMigrationApproval::NotPending { ref observed, .. },
            } => assert_eq!(observed.as_deref(), Some(observed_str), "{observed_str}"),
            other => panic!("expected not_pending, got {other:?}"),
        }
        let wire = serde_json::to_string(&prepared).unwrap();
        assert!(
            wire.contains(&format!("\"observed\":\"{observed_str}\"")),
            "{wire}"
        );
    }
}

// ---- the identity gate ----

/// A pending plan whose answer cannot be HELD — a missing uid, a blank
/// resourceVersion — refuses: the guarded write the execute sends is the
/// thing that makes a check-and-write race impossible, so an unholdable
/// approval is never prepared.
#[test]
fn an_unholdable_identity_refuses() {
    let target = target_ref("cluster-x");
    for raw in [
        // No uid at all.
        {
            let mut p = pending_plan("uid-shop-1", "420", Some("sha256:abc123"));
            p["metadata"]["uid"] = Value::Null;
            p
        },
        // A blank resourceVersion.
        {
            let mut p = pending_plan("uid-shop-1", "420", Some("sha256:abc123"));
            p["metadata"]["resourceVersion"] = json!("  ");
            p
        },
    ] {
        let reads = FakeKube::new().on_get(&plan_get(), out(&raw));
        let prepared = prepare_migration_approval(
            &reads,
            &target,
            "shop",
            "shop-1",
            &CancellationToken::new(),
        )
        .expect("the gate refusal is a typed Ok");
        assert!(
            matches!(
                prepared,
                ApprovePrepared::Refused {
                    why: NoMigrationApproval::UnholdableIdentity { .. }
                }
            ),
            "{raw}"
        );
    }
}

// ---- the exact-address refusals ----

/// A malformed address, a vanished plan, and a lookalike answer are all the
/// typed `missing` — no facts leak, no follow-up read is issued, and the
/// requested address (never what answered) is the only fact the arm shows.
#[test]
fn a_missing_address_refuses_without_reading_more() {
    let target = target_ref("cluster-x");
    // An ill-formed namespace or name is refused BEFORE the cluster is
    // asked — zero calls.
    for (namespace, name) in [("Shop", "shop-1"), ("shop", "Shop_1"), ("", "shop-1")] {
        let reads = FakeKube::new();
        let prepared =
            prepare_migration_approval(&reads, &target, namespace, name, &CancellationToken::new())
                .expect("the gate refusal is a typed Ok");
        assert!(
            matches!(
                prepared,
                ApprovePrepared::Refused {
                    why: NoMigrationApproval::Missing { .. }
                }
            ),
            "{namespace}/{name}"
        );
        assert!(reads.calls().is_empty(), "{:?}", reads.calls());
    }
    // The apiserver's own NotFound is the typed missing.
    let reads = FakeKube::new().on_get(
        &plan_get(),
        FakeReply::Fail {
            exit: 1,
            stderr:
                "Error from server (NotFound): migrationplans.apprafter.io \"shop-1\" not found"
                    .to_string(),
        },
    );
    let prepared =
        prepare_migration_approval(&reads, &target, "shop", "shop-1", &CancellationToken::new())
            .expect("the gate refusal is a typed Ok");
    assert!(
        matches!(
            prepared,
            ApprovePrepared::Refused {
                why: NoMigrationApproval::Missing { ref namespace, ref name }
            } if namespace == "shop" && name == "shop-1"
        ),
        "{prepared:?}"
    );
    // A lookalike answer (another object under the same GET) is the same
    // typed missing — never reviewed.
    let mut lookalike = pending_plan("uid-shop-1", "420", Some("sha256:abc123"));
    lookalike["metadata"]["name"] = json!("other");
    let reads = FakeKube::new().on_get(&plan_get(), out(&lookalike));
    let prepared =
        prepare_migration_approval(&reads, &target, "shop", "shop-1", &CancellationToken::new())
            .expect("the gate refusal is a typed Ok");
    assert!(
        matches!(
            prepared,
            ApprovePrepared::Refused {
                why: NoMigrationApproval::Missing { .. }
            }
        ),
        "{prepared:?}"
    );
    // The wire never carries what actually answered.
    let wire = serde_json::to_string(&prepared).unwrap();
    assert!(
        !wire.contains("other") && !wire.contains("uid-shop-1"),
        "{wire}"
    );
}

// ---- denied and cancelled reads are the read's own errors ----

/// A DENIED read is the classified `Err` — never a `missing` fact, never a
/// review: a refusal authorizes nothing.
#[test]
fn a_denied_read_is_the_classified_error_never_a_missing_fact() {
    let target = target_ref("cluster-x");
    let reads = FakeKube::new().on_get(
        &plan_get(),
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): migrationplans.apprafter.io is forbidden"
                .to_string(),
        },
    );
    let error =
        prepare_migration_approval(&reads, &target, "shop", "shop-1", &CancellationToken::new())
            .expect_err("a denied read is the read's own error");
    assert_eq!(
        kube_error_kind(&error),
        Some(KubeErrorKind::Forbidden),
        "{error:?}"
    );
}

/// A cancel that already landed before the read is the read's own
/// `Cancelled` — nothing was read, nothing planned.
#[test]
fn a_cancel_that_landed_before_the_read_is_the_reads_error() {
    let target = target_ref("cluster-x");
    let reads = FakeKube::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = prepare_migration_approval(&reads, &target, "shop", "shop-1", &cancel)
        .expect_err("a landed cancel is the read's own error");
    assert!(matches!(error, CoreError::Cancelled), "{error:?}");
    assert!(reads.calls().is_empty(), "{:?}", reads.calls());
}
