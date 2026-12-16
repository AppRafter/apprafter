// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`super::restart`]'s tests: the shared fold, the two annotation bodies
//! and the bounded review (WI-1102), table-tested without a cluster —
//! every fact here is JSON the caller's own pre-flight reads could have
//! answered with. The moved tests keep their CLI wording-pins' premises;
//! the CLI's renderers and their word-level pins stay in `platform-cli`.

use serde_json::{json, Value};

use super::{
    paused_on, plan_workload, pre_restore_replicas, restart_record_manifest, restart_review,
    restart_roll_manifest, RestartReview, WorkloadRestart, RESTARTED_AT_ANNOTATION,
};

fn workload(name: &str, replicas: i64) -> WorkloadRestart {
    WorkloadRestart {
        name: name.to_string(),
        namespace: "shop".to_string(),
        replicas,
        paused_on: None,
        pre_restore_replicas: None,
    }
}

/// A rendered Deployment as the apiserver returns it.
fn deployment(replicas: Option<i64>) -> Value {
    let mut spec = serde_json::Map::new();
    if let Some(n) = replicas {
        spec.insert("replicas".into(), json!(n));
    }
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": "api", "namespace": "shop" },
        "spec": Value::Object(spec),
    })
}

// ------------------------------------------------------------ the writes

#[test]
fn the_roll_manifest_carries_the_pod_template_annotation_and_nothing_else() {
    // What makes the write safe under server-side apply. A partial
    // body claims ownership of exactly the fields it names, so this
    // one owns `f:spec.f:template.f:metadata.f:annotations` → one
    // key. Naming `replicas` or the image here would make this
    // manager an owner of them, put it in conflict with the operator
    // on every reconcile, and bring the repository's
    // "omission prunes" lesson down on whichever field was dropped
    // next.
    let body = restart_roll_manifest("api", "shop", "2026-09-14T10:00:00+00:00");
    assert_eq!(body["apiVersion"], "apps/v1");
    assert_eq!(body["kind"], "Deployment");
    assert_eq!(body["metadata"]["name"], "api");
    assert_eq!(body["metadata"]["namespace"], "shop");
    assert_eq!(
        body["spec"]["template"]["metadata"]["annotations"][RESTARTED_AT_ANNOTATION],
        "2026-09-14T10:00:00+00:00"
    );

    // Nothing else, asserted by walking the body rather than by
    // listing the fields it must not have: a future field nobody
    // thought to forbid is exactly the one that would slip through a
    // deny-list.
    let spec = body["spec"].as_object().expect("spec is an object");
    assert_eq!(
        spec.keys().collect::<Vec<_>>(),
        vec!["template"],
        "{spec:?}"
    );
    let template = body["spec"]["template"]
        .as_object()
        .expect("template is an object");
    assert_eq!(
        template.keys().collect::<Vec<_>>(),
        vec!["metadata"],
        "the pod template must carry no `spec` — that is the operator's: {template:?}"
    );
    let meta = body["spec"]["template"]["metadata"]
        .as_object()
        .expect("template metadata is an object");
    assert_eq!(
        meta.keys().collect::<Vec<_>>(),
        vec!["annotations"],
        "no labels: the selector is immutable and the labels are the operator's: {meta:?}"
    );
    let anns = body["spec"]["template"]["metadata"]["annotations"]
        .as_object()
        .expect("annotations is an object");
    assert_eq!(anns.len(), 1, "{anns:?}");
}

#[test]
fn the_record_manifest_carries_the_cr_annotation_and_nothing_else() {
    // The ADR 0059 shape. The record lives on the CR because the
    // operator's one-time selector delete-and-recreate drops the
    // Deployment's annotations — harmless for a roll that already
    // happened, fatal for the only evidence that it did.
    let body = restart_record_manifest("api", "shop", "2026-09-14T10:00:00+00:00");
    assert_eq!(body["apiVersion"], "apprafter.io/v1alpha1");
    assert_eq!(body["kind"], "Application");
    assert_eq!(
        body["metadata"]["annotations"][RESTARTED_AT_ANNOTATION],
        "2026-09-14T10:00:00+00:00"
    );
    assert!(
        body.get("spec").is_none(),
        "a `spec` here would make the restart manager an owner of it: {body}"
    );
    let meta = body["metadata"].as_object().expect("metadata is an object");
    let mut keys: Vec<&String> = meta.keys().collect();
    keys.sort();
    assert_eq!(keys, vec!["annotations", "name", "namespace"], "{meta:?}");
}

#[test]
fn the_two_writes_record_one_timestamp_under_one_key() {
    // A reader who finds the annotation on a pod template must find
    // the same string on the CR without learning a second spelling,
    // and the two objects must agree on WHEN — they record one event.
    let at = "2026-09-14T10:00:00+00:00";
    assert_eq!(
        restart_roll_manifest("api", "shop", at)["spec"]["template"]["metadata"]["annotations"]
            [RESTARTED_AT_ANNOTATION],
        restart_record_manifest("api", "shop", at)["metadata"]["annotations"]
            [RESTARTED_AT_ANNOTATION],
    );
    // Not `kubectl`'s key: an AppRafter restart must stay
    // distinguishable from a hand-run `kubectl rollout restart` in
    // the audit that wants to tell them apart.
    assert_ne!(RESTARTED_AT_ANNOTATION, "kubectl.kubernetes.io/restartedAt");
    assert!(RESTARTED_AT_ANNOTATION.starts_with("apprafter.io/"));
}

// ------------------------------------------------------------- the fold

#[test]
fn the_replica_count_comes_off_the_deployment_not_the_application_base_spec() {
    // The resolved count, not the declared one: `spec.base.replicas`
    // on the CR still has to be unified with
    // `spec.environments[<env>]`, and a second implementation of
    // that unification here would disagree with the operator's on
    // exactly the env-override manifests nobody tests by hand.
    let cr = json!({
        "metadata": { "name": "api", "namespace": "shop" },
        "spec": { "base": { "replicas": 0 },
                  "environments": { "prod": { "replicas": 4 } } },
        "status": { "phase": "Ready" }
    });
    let planned = plan_workload("api", "shop", &deployment(Some(4)), Some(&cr));
    assert_eq!(planned.replicas, 4, "the CR's base 0 is not the live count");
    assert_eq!(planned.name, "api");
    assert_eq!(planned.namespace, "shop");

    // `spec.replicas` is optional and the apiserver defaults it to
    // 1. Defaulting it to 0 here would turn every Deployment written
    // without the field into a spurious refusal.
    let defaulted = plan_workload("api", "shop", &deployment(None), None);
    assert_eq!(defaulted.replicas, 1);
}

#[test]
fn a_workload_whose_cr_cannot_be_read_still_plans() {
    // The CR carries explanation only — the pause notice and the
    // restore cause. Making it fatal would take a restart away from
    // a reader whose RBAC narrowed, for a message.
    let planned = plan_workload("api", "shop", &deployment(Some(2)), None);
    assert_eq!(planned.name, "api");
    assert_eq!(planned.namespace, "shop");
    assert_eq!(planned.replicas, 2);
    assert_eq!(planned.paused_on, None);
    assert_eq!(planned.pre_restore_replicas, None);
}

#[test]
fn replaces_nothing_keys_on_zero_replicas_and_on_a_restore_record() {
    // The two truthful refusal conditions, pinned at the fact they
    // are true of. `replicas == 0` is the settled state; the restore
    // record covers the window BEFORE the operator has reconciled a
    // scale-to-zero it has already been told about — the Deployment
    // still says three, and a restart issued there rolls pods that
    // are about to be deleted out from under it.
    let zero = workload("api", 0);
    assert!(zero.replaces_nothing());

    let mut in_flight = workload("api", 3);
    in_flight.pre_restore_replicas = Some("3".to_string());
    assert!(
        in_flight.replaces_nothing(),
        "an in-flight restore refuses regardless of the live count"
    );

    assert!(!workload("api", 3).replaces_nothing());
    assert!(!workload("api", 1).replaces_nothing());
}

// -------------------------------------------------- the paused states

#[test]
fn a_pause_is_read_off_the_phase_not_off_a_stale_condition() {
    // The operator's early return keys on the PHASE, so the phase is
    // the fact. A `MigrationPending=True` condition it has not
    // rewritten yet must not be able to report a pause that ended —
    // that would print a notice describing an approval the reader
    // already gave.
    let cr = json!({
        "metadata": { "name": "api", "namespace": "shop" },
        "status": {
            "phase": "Ready",
            "conditions": [
                { "type": "MigrationPending", "status": "True",
                  "message": "MigrationPlan shop/api-migration-1 is awaiting approval" }
            ]
        }
    });
    assert_eq!(paused_on(&cr), None);
}

#[test]
fn a_pause_without_a_readable_condition_still_says_so() {
    // `MigrationFailed` reaches the same phase with a different
    // condition type, and a CR read under a narrowed RBAC may carry
    // the phase and no conditions at all. Silence there would be the
    // worse failure: the reader is not told the application is
    // halted.
    let cr = json!({
        "metadata": { "name": "api", "namespace": "shop" },
        "status": { "phase": "AwaitingMigrationApproval" }
    });
    let detail = paused_on(&cr).expect("the phase alone is enough");
    assert!(detail.contains("MigrationPlan"), "{detail}");
}

// --------------------------------------------- the restore marker read

#[test]
fn a_pre_restore_annotation_that_is_not_a_count_is_reported_not_coerced() {
    // Same rule `restore::recorded_replicas` applies to the same
    // key: annotations are `map[string]string`, so anything else did
    // not come from the API and must not be silently read as a
    // number.
    let cr = json!({
        "metadata": {
            "name": "api", "namespace": "shop",
            "annotations": { "apprafter.io/pre-restore-replicas": 3 }
        }
    });
    assert_eq!(pre_restore_replicas(&cr).as_deref(), Some("3"));
    let cr = json!({
        "metadata": {
            "name": "api", "namespace": "shop",
            "annotations": { "apprafter.io/pre-restore-replicas": "three" }
        }
    });
    assert_eq!(pre_restore_replicas(&cr).as_deref(), Some("three"));
}

// ------------------------------------------------------- the review

#[test]
fn the_review_names_the_registration_and_the_one_selected_workload() {
    // `--workload <name>` narrows to one: the review names the exact
    // registration and exactly the selected workload, with the
    // namespace and the Deployment replica count a client words the
    // request from.
    let planned = vec![plan_workload("api", "shop", &deployment(Some(3)), None)];
    let review = restart_review("shop", &planned);
    let RestartReview::Proceed {
        application,
        workloads,
    } = review
    else {
        panic!("a live workload proceeds: {review:?}");
    };
    assert_eq!(application, "shop");
    assert_eq!(workloads.len(), 1);
    assert_eq!(workloads[0].name, "api");
    assert_eq!(workloads[0].namespace, "shop");
    assert_eq!(workloads[0].replicas, 3);
}

#[test]
fn the_review_carries_every_selected_workload_in_plan_order() {
    // No `--workload`: the bundle. Every workload the selection
    // answered is on the review, in the order the selection answered
    // it — a client rendering "all N workloads" renders exactly
    // these.
    let planned = vec![
        workload("api", 3),
        workload("web", 1),
        workload("worker", 2),
    ];
    let review = restart_review("shop", &planned);
    let RestartReview::Proceed { workloads, .. } = review else {
        panic!("a live bundle proceeds: {review:?}");
    };
    let names: Vec<&str> = workloads.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, vec!["api", "web", "worker"]);
    let pods: i64 = workloads.iter().map(|w| w.replicas).sum();
    assert_eq!(pods, 6);
}

#[test]
fn the_review_refuses_zero_and_restore_in_flight_and_keeps_the_live_ones() {
    // The truthful refusal, at the fact list: a declared zero and a
    // restore recorded mid-flight (Deployment still at 3) both idle
    // the request, and the live siblings stay on the review for a
    // per-workload retry.
    let mut in_flight = workload("api", 3);
    in_flight.pre_restore_replicas = Some("3".to_string());
    let planned = vec![in_flight, workload("web", 0), workload("worker", 2)];
    let review = restart_review("shop", &planned);
    let RestartReview::Refused {
        application,
        idle,
        live,
    } = review
    else {
        panic!("an idle workload refuses the request: {review:?}");
    };
    assert_eq!(application, "shop");
    let idle_names: Vec<&str> = idle.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(idle_names, vec!["api", "web"]);
    assert_eq!(
        idle[0].pre_restore_replicas.as_deref(),
        Some("3"),
        "the restore-in-flight cause rides on the refusal"
    );
    assert_eq!(idle[1].pre_restore_replicas, None, "a declared zero");
    let live_names: Vec<&str> = live.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(live_names, vec!["worker"]);
}

#[test]
fn the_review_notices_a_paused_migration_without_refusing() {
    // A paused MigrationPlan is a NOTICE, not a refusal: the roll
    // re-applies the pod template that is ALREADY applied, so it
    // cannot push the gated change through. The review proceeds and
    // carries the gating plan's message verbatim for the client to
    // surface.
    let cr = json!({
        "metadata": { "name": "api", "namespace": "shop" },
        "status": {
            "phase": "AwaitingMigrationApproval",
            "conditions": [
                { "type": "MigrationPending", "status": "True",
                  "reason": "MigrationPlanPending",
                  "message": "MigrationPlan shop/api-migration-1 is awaiting approval" }
            ]
        }
    });
    let planned = vec![plan_workload(
        "api",
        "shop",
        &deployment(Some(2)),
        Some(&cr),
    )];
    let review = restart_review("shop", &planned);
    let RestartReview::Proceed { workloads, .. } = review else {
        panic!("a paused migration must not refuse the roll: {review:?}");
    };
    assert_eq!(
        workloads[0].paused_on.as_deref(),
        Some("MigrationPlan shop/api-migration-1 is awaiting approval")
    );
}

#[test]
fn the_review_reports_a_request_never_a_completed_rollout() {
    // The review has no completion state. An exhaustive match over
    // the variant set is the pin: exactly `proceed` and `refused`
    // exist, and neither carries a rollout-progress or readiness fact
    // — a `Proceed` carries the Deployment replica counts the roll
    // WILL replace, so a client has nothing here to word a
    // "restarted" (past tense) from. The pods are replaced by a
    // controller afterwards; the CLI's own wording pins keep its
    // success line in the present tense.
    let planned = vec![workload("api", 3), workload("web", 1)];
    match restart_review("shop", &planned) {
        RestartReview::Proceed {
            application,
            workloads,
        } => {
            assert_eq!(application, "shop");
            let replicas: Vec<i64> = workloads.iter().map(|w| w.replicas).collect();
            assert_eq!(replicas, vec![3, 1], "the pods the request will replace");
        }
        RestartReview::Refused { .. } => {
            panic!("a live bundle is a request, not a refusal");
        }
    }
}

#[test]
fn the_review_serialises_under_its_tags() {
    // The IPC shape: a tagged enum, `proceed` / `refused`, so a
    // Desktop reader can dispatch without guessing. `idle`/`live` are
    // the refusal's two lists; a proceeding review carries its
    // workloads directly.
    let proceed = restart_review("shop", &[workload("api", 3)]);
    let body = serde_json::to_value(&proceed).expect("serialises");
    assert_eq!(body["review"], "proceed", "{body}");
    assert_eq!(body["application"], "shop");
    assert_eq!(body["workloads"][0]["name"], "api");
    assert_eq!(body["workloads"][0]["replicas"], 3);

    let refused = restart_review("shop", &[workload("api", 0)]);
    let body = serde_json::to_value(&refused).expect("serialises");
    assert_eq!(body["review"], "refused", "{body}");
    assert_eq!(body["idle"][0]["name"], "api");
    assert_eq!(body["live"], Value::Array(Vec::new()));
}
