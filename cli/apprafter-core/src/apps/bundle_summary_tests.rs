// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The bundle overview's proofs (WI-1161): the pure helpers match the CLI's semantics
//! byte for byte (the pod bucketing, the effective image, the shared namespace), the
//! composed read issues AT MOST the two namespace-scoped bulk reads — never a
//! per-row scan, never an all-namespaces search — and the three states stay three:
//! answered, denied (a classified why, never a zero), and nothing reported. A
//! namespace-mixed bundle and an unsynced one issue NO read; the CR facts and the pod
//! facts are independent — either refusal keeps the other's facts; a successful pod
//! list with no pod of a workload is a MEASURED `0/0`; and only a cancellation is the
//! read's error. Offline by construction: the cluster is [`FakeKube`].

use serde_json::{json, Value};

use super::bundle_summary::{
    bucket_pod_readiness, bundle_namespace, bundle_summary_with, workload_effective_image,
    BundleSummary, SummaryListRead, WorkloadSummaryRow, BUNDLE_POD_SELECTOR,
};
use super::WorkloadRef;
use crate::cancel::CancellationToken;
use crate::kube::{FakeKube, FakeReply, KubeErrorKind, KubeList, KubeScope};

fn cancel() -> CancellationToken {
    CancellationToken::new()
}

fn ref_in(namespace: &str, name: &str) -> WorkloadRef {
    WorkloadRef {
        namespace: Some(namespace.to_string()),
        name: name.to_string(),
    }
}

/// One operator-rendered pod: the apprafter stamp and the workload label the operator's
/// `make_labels` writes on the pod template, plus a kubelet status.
fn pod(workload: &str, name: &str, ready: bool) -> Value {
    json!({
        "metadata": {
            "name": name,
            "labels": {
                "apprafter": "true",
                "app.kubernetes.io/name": workload,
            }
        },
        "status": { "conditions": [{ "type": "Ready", "status": if ready { "True" } else { "False" } }] }
    })
}

/// One workload CR with the fields the overview reads: name, phase, and the image
/// cascade (`status.image.tag` over the env override over `base`).
fn workload_cr(name: &str, phase: &str, image: Value) -> Value {
    json!({
        "metadata": { "name": name },
        "status": {
            "phase": phase,
            "image": image,
        }
    })
}

/// The CR list the overview's first read makes: every AppRafter CR in the namespace,
/// no selector.
fn crs_list(namespace: &str) -> KubeList<'_> {
    KubeList {
        resource: "application.apprafter.io",
        selector: "",
        scope: KubeScope::Namespace(namespace),
    }
}

/// The pod list the overview's second read makes: the operator stamp, namespace-scoped.
fn bundle_pods_list(namespace: &str) -> KubeList<'_> {
    KubeList {
        resource: "pods",
        selector: BUNDLE_POD_SELECTOR,
        scope: KubeScope::Namespace(namespace),
    }
}

// ---------------------------------------------------------------- pure helpers

#[test]
fn bucket_pod_readiness_buckets_by_the_workload_label_and_counts_ready() {
    let pods = vec![
        pod("api", "api-a", true),
        pod("api", "api-b", false),
        pod("worker", "worker-a", false),
        // No workload label: belongs to no workload this read speaks for — dropped,
        // never bucketed under an empty key.
        json!({ "metadata": { "name": "stray" }, "status": { "conditions": [] } }),
    ];
    let buckets = bucket_pod_readiness(&pods);
    assert_eq!(buckets.get("api"), Some(&(1, 2)));
    assert_eq!(buckets.get("worker"), Some(&(0, 1)));
    assert_eq!(
        buckets.len(),
        2,
        "the unlabeled pod is dropped: {buckets:?}"
    );
}

#[test]
fn bucket_pod_readiness_counts_a_labelled_pod_without_conditions_as_not_ready_total() {
    let pods = vec![json!({
        "metadata": { "labels": { "app.kubernetes.io/name": "web" } },
    })];
    assert_eq!(bucket_pod_readiness(&pods).get("web"), Some(&(0, 1)));
}

#[test]
fn the_effective_image_reads_the_deployed_tag_first_then_env_then_base() {
    // status.image.tag: what the operator actually deployed, merge already applied.
    let deployed = workload_cr("api", "Ready", json!({ "tag": "ghcr.io/acme/api:live" }));
    assert_eq!(
        workload_effective_image(&deployed).as_deref(),
        Some("ghcr.io/acme/api:live")
    );
    // resolve: off — no status.image; the env override wins over base, as the
    // operator resolves it.
    let declared = json!({
        "metadata": { "name": "api" },
        "spec": {
            "environment": "prod",
            "environments": { "prod": { "image": "ghcr.io/acme/api:2.1" } },
            "base": { "image": "ghcr.io/acme/api:latest" },
        }
    });
    assert_eq!(
        workload_effective_image(&declared).as_deref(),
        Some("ghcr.io/acme/api:2.1")
    );
    // Only base declares one.
    let base_only = json!({
        "metadata": { "name": "api" },
        "spec": { "base": { "image": "ghcr.io/acme/api:latest" } },
    });
    assert_eq!(
        workload_effective_image(&base_only).as_deref(),
        Some("ghcr.io/acme/api:latest")
    );
    // Nothing reports one: None — the client words its own empty cell.
    assert_eq!(workload_effective_image(&json!({ "metadata": {} })), None);
}

#[test]
fn the_bundle_namespace_needs_every_ref_known_and_equal() {
    let same = vec![ref_in("shop", "web"), ref_in("shop", "worker")];
    assert_eq!(bundle_namespace(&same).as_deref(), Some("shop"));
    let mixed = vec![ref_in("shop", "web"), ref_in("other", "worker")];
    assert_eq!(
        bundle_namespace(&mixed),
        None,
        "a disagreement is not averaged"
    );
    let unknown = vec![
        ref_in("shop", "web"),
        WorkloadRef {
            namespace: None,
            name: "worker".into(),
        },
    ];
    assert_eq!(
        bundle_namespace(&unknown),
        None,
        "an unknown ns is not guessed"
    );
    assert_eq!(bundle_namespace(&[]), None);
}

// ---------------------------------------------------------------- composed read

#[test]
fn the_overview_answers_from_two_namespace_scoped_bulk_reads_in_ref_order() {
    let kube = FakeKube::new()
        .on_list(
            &crs_list("shop"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                    workload_cr("web", "Ready", json!({ "tag": "ghcr.io/acme/web:1.9" })),
                    // worker's CR writes no phase and no image: measured-absent fields.
                    { "metadata": { "name": "worker" } },
                ] }))
                .unwrap(),
            ),
        )
        .on_list(
            &bundle_pods_list("shop"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                    pod("web", "web-a", true),
                    pod("web", "web-b", true),
                    pod("worker", "worker-a", false),
                ] }))
                .unwrap(),
            ),
        );
    let refs = vec![ref_in("shop", "web"), ref_in("shop", "worker")];
    let answer = bundle_summary_with(&kube, &refs, &cancel()).expect("the overview");
    assert_eq!(
        answer,
        BundleSummary::Read {
            namespace: "shop".into(),
            crs: SummaryListRead::Listed,
            pods: SummaryListRead::Listed,
            rows: vec![
                WorkloadSummaryRow {
                    name: "web".into(),
                    phase: Some("Ready".into()),
                    image: Some("ghcr.io/acme/web:1.9".into()),
                    pods: Some(super::WorkloadPodCounts { ready: 2, total: 2 }),
                },
                WorkloadSummaryRow {
                    name: "worker".into(),
                    phase: None,
                    image: None,
                    pods: Some(super::WorkloadPodCounts { ready: 0, total: 1 }),
                },
            ],
        },
        "rows follow the refs' order; a CR without fields is measured-absent, not unmeasured"
    );
    assert_eq!(
        kube.calls().len(),
        2,
        "exactly the two bulk reads, never per-row"
    );
    assert_eq!(kube.unanswered(), Vec::<Vec<String>>::new());
}

#[test]
fn a_pod_list_that_succeeded_with_no_pods_is_a_measured_zero_not_a_denial() {
    let kube = FakeKube::new()
        .on_list(
            &crs_list("shop"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                workload_cr("web", "Ready", json!({ "tag": "t" }))
            ] }))
                .unwrap(),
            ),
        )
        .on_list(
            &bundle_pods_list("shop"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let answer =
        bundle_summary_with(&kube, &[ref_in("shop", "web")], &cancel()).expect("the overview");
    let BundleSummary::Read { pods, rows, .. } = answer else {
        panic!("a shared namespace reads: {answer:?}")
    };
    assert_eq!(pods, SummaryListRead::Listed);
    assert_eq!(
        rows[0].pods,
        Some(super::WorkloadPodCounts { ready: 0, total: 0 }),
        "0/0 is the list's own measured answer"
    );
}

#[test]
fn a_denied_pod_read_is_unmeasured_beside_the_cr_facts_and_never_a_zero() {
    let kube = FakeKube::new()
        .on_list(
            &crs_list("shop"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                workload_cr("web", "Ready", json!({ "tag": "t" }))
            ] }))
                .unwrap(),
            ),
        )
        .on_list(
            &bundle_pods_list("shop"),
            // Forbidden: the account may not list pods in this namespace.
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden)\n".into(),
            },
        );
    let answer =
        bundle_summary_with(&kube, &[ref_in("shop", "web")], &cancel()).expect("the overview");
    let BundleSummary::Read { pods, rows, .. } = answer else {
        panic!("a shared namespace reads: {answer:?}")
    };
    assert_eq!(
        pods,
        SummaryListRead::Denied {
            reason: KubeErrorKind::Forbidden
        },
        "the denial is classified, never folded into counts"
    );
    assert_eq!(rows[0].pods, None, "forbidden is not 0/0");
    // CR data is independent: the phase and image still answered.
    assert_eq!(rows[0].phase.as_deref(), Some("Ready"));
    assert_eq!(rows[0].image.as_deref(), Some("t"));
}

#[test]
fn a_denied_cr_read_is_unmeasured_beside_the_pod_facts() {
    let kube = FakeKube::new()
        .on_list(
            &crs_list("shop"),
            FakeReply::Fail {
                exit: 1,
                stderr: "error: You must be logged in to the server (Unauthorized)\n".into(),
            },
        )
        .on_list(
            &bundle_pods_list("shop"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [pod("web", "web-a", true)] })).unwrap(),
            ),
        );
    let answer =
        bundle_summary_with(&kube, &[ref_in("shop", "web")], &cancel()).expect("the overview");
    let BundleSummary::Read { crs, rows, .. } = answer else {
        panic!("a shared namespace reads: {answer:?}")
    };
    assert_eq!(
        crs,
        SummaryListRead::Denied {
            reason: KubeErrorKind::Unauthorized
        },
    );
    assert_eq!(
        rows[0].phase, None,
        "an unmeasured phase is absent, never invented"
    );
    assert_eq!(rows[0].image, None);
    assert_eq!(
        rows[0].pods,
        Some(super::WorkloadPodCounts { ready: 1, total: 1 }),
        "the pod facts stand beside the refused CR read"
    );
}

#[test]
fn an_unsynced_bundle_answers_without_any_read() {
    let kube = FakeKube::new();
    let answer = bundle_summary_with(&kube, &[], &cancel()).expect("the overview");
    assert_eq!(answer, BundleSummary::NoWorkloads);
    assert!(
        kube.calls().is_empty(),
        "nothing was asked for a bundle with no reported workloads"
    );
}

#[test]
fn a_mixed_namespace_bundle_answers_without_any_read_and_never_searches_all_namespaces() {
    let kube = FakeKube::new();
    let mixed = vec![ref_in("shop", "web"), ref_in("other", "worker")];
    let answer = bundle_summary_with(&kube, &mixed, &cancel()).expect("the overview");
    assert_eq!(answer, BundleSummary::MixedNamespaces);
    let unknown = vec![WorkloadRef {
        namespace: None,
        name: "web".into(),
    }];
    let answer = bundle_summary_with(&kube, &unknown, &cancel()).expect("the overview");
    assert_eq!(answer, BundleSummary::MixedNamespaces);
    assert!(
        kube.calls().is_empty(),
        "no namespace guess and NO all-namespaces search: {:#?}",
        kube.calls()
    );
}

#[test]
fn an_invalid_namespace_is_unknown_and_never_used_as_an_address() {
    // The child reads' same rule: only an address that could name a Kubernetes object is
    // read. A ref whose namespace is not a DNS label counts as UNKNOWN — the bundle
    // answers MixedNamespaces and NO read carries the invalid namespace.
    let kube = FakeKube::new();
    let invalid = vec![ref_in("Bad_Ns", "web"), ref_in("Bad_Ns", "worker")];
    let answer = bundle_summary_with(&kube, &invalid, &cancel()).expect("the overview");
    assert_eq!(answer, BundleSummary::MixedNamespaces);
    assert!(
        kube.calls().is_empty(),
        "the invalid namespace reached no cluster argv: {:#?}",
        kube.calls()
    );
}

#[test]
fn a_cancellation_is_the_read_error_and_not_a_fact() {
    let kube = FakeKube::new().on_list(
        &crs_list("shop"),
        FakeReply::Fail {
            exit: 1,
            stderr: "boom\n".into(),
        },
    );
    let token = CancellationToken::new();
    token.cancel();
    let answer = bundle_summary_with(&kube, &[ref_in("shop", "web")], &token);
    assert!(answer.is_err(), "a cancelled read retires the whole answer");
}

#[test]
fn the_overview_rows_render_serde_without_optional_keys_when_unmeasured() {
    let row = WorkloadSummaryRow {
        name: "web".into(),
        phase: None,
        image: None,
        pods: None,
    };
    let v = serde_json::to_value(&row).unwrap();
    assert_eq!(v, json!({ "name": "web" }), "absent cells stay absent: {v}");
}
