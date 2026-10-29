// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `top`'s facts (D.5-e, B61): the parsing, the classification and the arithmetic, moved from
//! platform-cli's `commands/top/tests.rs` with their fixtures (`super::testing`) and assertions
//! unchanged. Nothing here touches a cluster.

use cli_core::quantity::humanise_millicores;
use serde_json::json;

use super::testing::*;
use super::*;

// ---------------------------------------------------------------------------
// Node capacity
// ---------------------------------------------------------------------------

#[test]
fn a_node_yields_capacity_and_allocatable_for_all_three_resources() {
    let n = &parse_nodes(&node_list())[0];
    assert_eq!(n.name, "solo-1");
    assert_eq!(n.cpu_capacity_milli, 2000);
    assert_eq!(
        n.cpu_allocatable_milli, 1900,
        "allocatable is NOT capacity: the node reserves 100m for the kubelet"
    );
    assert_eq!(n.mem_capacity_bytes, 4_002_426_880);
    assert_eq!(n.mem_allocatable_bytes, 3_465_031_680);
    assert_eq!(n.disk_capacity_bytes, 41_567_956_992);
    // The unsuffixed k3s spelling has to parse, or the whole disk row
    // silently reads as a zero-capacity node.
    assert_eq!(n.disk_allocatable_bytes, 39_492_531_133);
    assert!(n.ready);
    assert!(!n.cordoned);
}

#[test]
fn a_node_that_reports_no_ephemeral_storage_reads_as_zero_rather_than_panicking() {
    // Some kubelets omit it entirely. A missing key is not a crash and
    // is not a guess.
    let list = json!({ "items": [ { "metadata": { "name": "n" },
        "status": { "capacity": { "cpu": "1" }, "allocatable": { "cpu": "1" } } } ]});
    let n = &parse_nodes(&list)[0];
    assert_eq!(n.disk_capacity_bytes, 0);
    assert_eq!(n.mem_allocatable_bytes, 0);
    assert_eq!(n.cpu_capacity_milli, 1000);
    assert!(!n.ready, "no Ready condition is not Ready");
}

#[test]
fn a_cordoned_notready_node_is_still_reported() {
    // It is still running its pods; it just takes no new ones. Dropping
    // it would make the cluster look smaller than it is.
    let list = json!({ "items": [ node("drained", true, false) ] });
    let n = &parse_nodes(&list)[0];
    assert!(n.cordoned);
    assert!(!n.ready);
    assert_eq!(n.cpu_capacity_milli, 2000);
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

#[test]
fn an_application_pod_is_recognised_by_any_one_of_its_three_operator_labels() {
    // `make_labels` writes all three together, so any one alone must
    // still land the pod in `applications` — otherwise dropping a single
    // key upstream reclassifies every workload in the cluster at once.
    for labels in [
        json!({ "apprafter.io/application": "shop" }),
        json!({ "apprafter": "true" }),
        json!({ "app.kubernetes.io/managed-by": "apprafter-operator" }),
    ] {
        assert_eq!(
            classify("apprafter", &labels),
            Bucket::Applications,
            "{labels}"
        );
    }
}

#[test]
fn an_application_pod_is_an_application_wherever_it_runs() {
    // The application test runs before the namespace tests, so a
    // workload scheduled into a platform or integrated namespace is
    // still charged to the application that owns it.
    for ns in ["cnpg-system", "kube-system", "somewhere-else"] {
        assert_eq!(
            classify(ns, &json!({ "apprafter.io/application": "shop" })),
            Bucket::Applications,
            "{ns}"
        );
    }
}

#[test]
fn the_integrated_data_services_are_recognised_by_namespace() {
    // Operator and operand both: the namespace exists only because the
    // integration is switched on, so its whole footprint is its cost.
    for ns in ["cnpg-system", "dragonfly-system", "nats-system"] {
        assert_eq!(classify(ns, &json!({})), Bucket::Integrated, "{ns}");
    }
}

#[test]
fn an_integrated_service_moved_to_another_namespace_is_still_integrated() {
    // `ServiceProvider.spec.config.namespace` can relocate any of the
    // three. The upstream operator's own label travels with the pod, so
    // that is what catches it.
    assert_eq!(
        classify(
            "pg-elsewhere",
            &json!({ "cnpg.io/cluster": "platform-postgres" })
        ),
        Bucket::Integrated
    );
    assert_eq!(
        classify("cache", &json!({ "app.kubernetes.io/name": "dragonfly" })),
        Bucket::Integrated
    );
    assert_eq!(
        classify("bus", &json!({ "app.kubernetes.io/name": "nats" })),
        Bucket::Integrated
    );
}

#[test]
fn the_dragonfly_operator_is_not_mistaken_for_a_dragonfly_instance_by_a_prefix() {
    // Same label key, different value. Matching loosely would make the
    // operator/operand distinction depend on a substring — this asserts
    // the match is exact. (It lands in `integrated` anyway, via its
    // namespace; what is pinned here is that the LABEL did not do it.)
    assert_eq!(
        classify(
            "elsewhere",
            &json!({ "app.kubernetes.io/name": "dragonfly-operator" })
        ),
        Bucket::Other
    );
}

#[test]
fn the_platform_namespaces_are_the_platform() {
    for ns in [
        "kube-system",
        "argocd",
        "apprafter-system",
        "cert-manager",
        "vpa",
        "backstage",
    ] {
        assert_eq!(classify(ns, &json!({})), Bucket::Platform, "{ns}");
    }
}

#[test]
fn a_pod_the_classifier_does_not_know_lands_in_other_rather_than_nowhere() {
    assert_eq!(classify("skunkworks", &json!({})), Bucket::Other);
    // `default` is nominated by two components that ship no pods, so a
    // pod there is somebody's `kubectl run` and must stay visible.
    assert_eq!(classify("default", &json!({})), Bucket::Other);
    // A pod with no labels at all is a real shape; `Value::Null` must
    // not panic.
    assert_eq!(classify("skunkworks", &Value::Null), Bucket::Other);
}

// ---------------------------------------------------------------------------
// Pod demand
// ---------------------------------------------------------------------------

#[test]
fn a_pods_request_is_the_containers_summed_the_init_containers_maxed_and_overhead_added() {
    let list = json!({ "items": [ {
        "metadata": { "namespace": "ns", "name": "p" },
        "spec": {
            "nodeName": "solo-1",
            "containers": [
                { "resources": { "requests": { "cpu": "100m", "memory": "64Mi" } } },
                { "resources": { "requests": { "cpu": "150m", "memory": "64Mi" } } }
            ],
            "initContainers": [
                { "resources": { "requests": { "cpu": "500m", "memory": "32Mi" } } },
                { "resources": { "requests": { "cpu": "300m", "memory": "16Mi" } } }
            ],
            "overhead": { "cpu": "10m", "memory": "8Mi" }
        },
        "status": { "phase": "Running" }
    } ]});
    let p = &parse_pods(&list)[0];
    // CPU: init max 500m beats the 250m sum, plus 10m overhead.
    assert_eq!(p.cpu_milli, 510);
    // Memory: the 128Mi sum beats the 32Mi init max, plus 8Mi overhead.
    assert_eq!(p.mem_bytes, 142_606_336);
    // Nothing declared ephemeral-storage, and an undeclared request is
    // zero — that is a real claim, not a missing measurement.
    assert_eq!(p.disk_bytes, 0);
}

#[test]
fn a_terminal_pod_holds_nothing_and_is_dropped() {
    // Otherwise a nightly CronJob's whole history is charged to
    // whichever bucket it ran in, forever.
    let list = json!({ "items": [
        { "metadata": { "namespace": "ns", "name": "done" },
          "spec": { "nodeName": "solo-1", "containers": [
              { "resources": { "requests": { "cpu": "1", "memory": "1Gi" } } } ] },
          "status": { "phase": "Succeeded" } },
        { "metadata": { "namespace": "ns", "name": "crashed" },
          "spec": { "nodeName": "solo-1", "containers": [
              { "resources": { "requests": { "cpu": "1", "memory": "1Gi" } } } ] },
          "status": { "phase": "Failed" } },
        { "metadata": { "namespace": "ns", "name": "live" },
          "spec": { "nodeName": "solo-1", "containers": [
              { "resources": { "requests": { "cpu": "1", "memory": "1Gi" } } } ] },
          "status": { "phase": "Running" } },
    ]});
    let pods = parse_pods(&list);
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].name, "live");
}

#[test]
fn a_pod_the_scheduler_has_not_placed_carries_no_node() {
    let list = json!({ "items": [
        { "metadata": { "namespace": "ns", "name": "pending" },
          "spec": { "containers": [] }, "status": { "phase": "Pending" } },
        { "metadata": { "namespace": "ns", "name": "empty-nodename" },
          "spec": { "nodeName": "", "containers": [] }, "status": { "phase": "Pending" } },
    ]});
    let pods = parse_pods(&list);
    assert_eq!(pods[0].node, None);
    assert_eq!(
        pods[1].node, None,
        "an empty nodeName is not a node called \"\""
    );
}

// ---------------------------------------------------------------------------
// Measurement parsing
// ---------------------------------------------------------------------------

#[test]
fn node_metrics_arrive_in_nanocores_and_must_not_round_to_nothing() {
    // `412500000n` is 412.5 millicores. Read with a parser that only
    // knows `m`, it is `None` — and a `None` folded to zero would show a
    // busy node as idle.
    let m = parse_node_metrics(&node_metrics());
    let solo = m.get("solo-1").expect("node measured");
    assert_eq!(solo.cpu_milli, 413);
    assert_eq!(solo.mem_bytes, 1_258_291 * 1024);
}

#[test]
fn pod_metrics_are_summed_across_a_pods_containers() {
    let list = json!({ "items": [ {
        "metadata": { "namespace": "ns", "name": "sidecarred" },
        "containers": [
            { "name": "app", "usage": { "cpu": "25000000n", "memory": "100Mi" } },
            { "name": "proxy", "usage": { "cpu": "5000000n", "memory": "20Mi" } }
        ] } ]});
    let m = parse_pod_metrics(&list);
    let u = m
        .get(&("ns".to_string(), "sidecarred".to_string()))
        .unwrap();
    assert_eq!(u.cpu_milli, 30);
    assert_eq!(u.mem_bytes, 125_829_120);
}

#[test]
fn node_disk_in_use_is_capacity_minus_available() {
    // Not `usedBytes`: that is what the kubelet ATTRIBUTES, while the
    // difference is what the filesystem has actually gone. The fixture
    // makes them disagree on purpose.
    assert_eq!(summary_node_disk_used(&summary()), Some(11_567_756_288));
    assert_eq!(summary_node_disk_used(&json!({ "node": {} })), None);
}

#[test]
fn per_pod_disk_comes_from_the_summarys_ephemeral_storage() {
    let d = summary_pod_disk_used(&summary());
    assert_eq!(
        d.get(&("apprafter".to_string(), "shop-prod-7f9c".to_string())),
        Some(&524_288)
    );
    assert_eq!(d.len(), 4);
    assert!(summary_pod_disk_used(&json!({})).is_empty());
}

// ---------------------------------------------------------------------------
// The arithmetic
// ---------------------------------------------------------------------------

#[test]
fn schedulable_is_allocatable_minus_requested_and_free_is_allocatable_minus_in_use() {
    // The two are different questions and the whole command exists to
    // stop them being read as one.
    let r = report(&all_measured());
    let n = &r.nodes[0];
    assert_eq!(n.cpu.requested, 425); // 100 + 250 + 50 + 25
    assert_eq!(n.cpu.schedulable(), 1900 - 425);
    assert_eq!(n.cpu.in_use, Some(413));
    assert_eq!(n.cpu.free(), Some(1900 - 413));
    assert_eq!(n.disk.in_use, Some(11_567_756_288));
    assert_eq!(n.disk.free(), Some(39_492_531_133 - 11_567_756_288));
}

#[test]
fn an_overcommitted_node_shows_negative_headroom_rather_than_clamping_to_zero() {
    // Clamping at zero makes "exactly full" and "400% oversubscribed"
    // render identically, and the second is the one worth knowing.
    let l = Line {
        capacity: 2000,
        allocatable: 1900,
        requested: 4000,
        in_use: Some(2400),
    };
    assert_eq!(l.schedulable(), -2100);
    assert_eq!(l.free(), Some(-500));
    assert!(humanise_millicores(l.schedulable()).starts_with('-'));
}

#[test]
fn requests_are_charged_to_the_node_that_runs_the_pod() {
    let nodes = json!({ "items": [ node("a", false, true), node("b", false, true) ] });
    let pods = json!({ "items": [
        pod("apprafter", "x", Some("a"), json!({ "apprafter": "true" }), "100m", "64Mi"),
        pod("apprafter", "y", Some("b"), json!({ "apprafter": "true" }), "700m", "256Mi"),
    ]});
    let r = build_report(
        &parse_nodes(&nodes),
        &parse_pods(&pods),
        &Measurements::default(),
    );
    assert_eq!(r.nodes[0].cpu.requested, 100);
    assert_eq!(r.nodes[1].cpu.requested, 700);
    // The breakdown is cluster-wide, so it holds both.
    assert_eq!(bucket(&r, Bucket::Applications).cpu_request, 800);
}

#[test]
fn the_four_buckets_account_for_every_pod() {
    let r = report(&all_measured());
    let summed: usize = r.buckets.iter().map(|b| b.totals.pods).sum();
    assert_eq!(summed, r.total.pods);
    assert_eq!(r.total.pods, 4);
    let cpu: i64 = r.buckets.iter().map(|b| b.totals.cpu_request).sum();
    assert_eq!(cpu, r.total.cpu_request);
    assert_eq!(bucket(&r, Bucket::Platform).pods, 1);
    assert_eq!(bucket(&r, Bucket::Integrated).pods, 1);
    assert_eq!(bucket(&r, Bucket::Applications).pods, 1);
    assert_eq!(bucket(&r, Bucket::Other).pods, 1);
}

#[test]
fn measured_usage_is_attributed_to_the_bucket_that_owns_the_pod() {
    let r = report(&all_measured());
    assert_eq!(bucket(&r, Bucket::Platform).cpu_use, Some(31));
    assert_eq!(bucket(&r, Bucket::Integrated).cpu_use, Some(12));
    assert_eq!(bucket(&r, Bucket::Applications).mem_use, Some(20_971_520));
    assert_eq!(bucket(&r, Bucket::Applications).disk_use, Some(524_288));
}

// ---------------------------------------------------------------------------
// Missing measurements
// ---------------------------------------------------------------------------

#[test]
fn without_metrics_in_use_and_free_are_absent_rather_than_zero() {
    // A `0m` in a column whose entire job is measurement is a lie, and
    // it is the comfortable kind nobody re-checks.
    let r = report(&nothing_measured());
    let n = &r.nodes[0];
    assert_eq!(n.cpu.in_use, None);
    assert_eq!(n.cpu.free(), None);
    assert_eq!(n.memory.in_use, None);
    assert_eq!(n.disk.in_use, None);
    assert_eq!(bucket(&r, Bucket::Platform).cpu_use, None);
    assert_eq!(bucket(&r, Bucket::Platform).mem_use, None);
    assert_eq!(bucket(&r, Bucket::Platform).disk_use, None);
    assert_eq!(r.total.cpu_use, None);
}

#[test]
fn a_fully_sampled_cluster_says_nothing_about_sampling() {
    let r = report(&all_measured());
    assert_eq!(r.unsampled_usage, 0);
    assert_eq!(r.unsampled_disk, 0);
}

// ---------------------------------------------------------------------------
// Empty answers
// ---------------------------------------------------------------------------

#[test]
fn an_empty_kubectl_response_is_an_empty_list_not_a_panic() {
    assert!(parse_nodes(&Value::Null).is_empty());
    assert!(parse_pods(&Value::Null).is_empty());
    assert!(parse_pods(&json!({ "items": [] })).is_empty());
    assert!(parse_node_metrics(&Value::Null).is_empty());
    assert!(parse_pod_metrics(&Value::Null).is_empty());
}

// ---------------------------------------------------------------------------
// The wire (WI-658): the computed values travel with the facts
// ---------------------------------------------------------------------------

/// One Line serializes as all six numbers: the four raw facts plus the
/// two computed values from the Line's own methods — so the desktop
/// never re-derives Core's arithmetic, and the raw facts it carries are
/// the ones that were parsed.
#[test]
fn line_serialization_has_core_computed_fields() {
    let cpu = &report(&all_measured()).nodes[0].cpu;
    assert_eq!(cpu.schedulable(), 1475);
    assert_eq!(cpu.free(), Some(1487));
    let v = serde_json::to_value(cpu).unwrap();
    assert_eq!(
        v,
        json!({
            "capacity": 2000,
            "allocatable": 1900,
            "requested": 425,
            "inUse": 413,
            "schedulable": 1475,
            "free": 1487,
        })
    );
}

/// An unmeasured Line serializes as an explicit six-key object whose
/// measured values are `null` — not `0`, and not a key quietly missing.
#[test]
fn line_serialization_keeps_unmeasured_values_null() {
    let cpu = &report(&nothing_measured()).nodes[0].cpu;
    assert_eq!(cpu.in_use, None);
    assert_eq!(cpu.free(), None);
    // The exact map, so a dropped key fails here as loudly as a
    // mis-typed one.
    let v = serde_json::to_value(cpu).unwrap();
    assert_eq!(
        v,
        json!({
            "capacity": 2000,
            "allocatable": 1900,
            "requested": 425,
            "inUse": Value::Null,
            "schedulable": 1475,
            "free": Value::Null,
        })
    );
}

/// The serializer computes from the facts as they are now: after the
/// raw facts change, the next serialization is fresh — and an
/// over-committed node goes negative on the wire, never clamped.
#[test]
fn line_serialization_recomputes_after_raw_fact_changes() {
    let mut l = Line {
        capacity: 2000,
        allocatable: 1900,
        requested: 400,
        in_use: Some(300),
    };
    let first = serde_json::to_value(l).unwrap();
    assert_eq!(first["schedulable"], json!(l.schedulable()));
    assert_eq!(first["free"], json!(l.free()));

    // Every raw fact changes, into over-commit; the values computed for
    // the first serialization must not survive it.
    l.capacity = 4000;
    l.allocatable = 1000;
    l.requested = 4000;
    l.in_use = Some(2400);
    let second = serde_json::to_value(l).unwrap();
    assert_eq!(second["capacity"], json!(l.capacity));
    assert_eq!(second["allocatable"], json!(l.allocatable));
    assert_eq!(second["requested"], json!(l.requested));
    assert_eq!(second["inUse"], json!(l.in_use));
    assert_eq!(second["schedulable"], json!(l.schedulable()));
    assert_eq!(second["free"], json!(l.free()));
    assert!(l.schedulable() < 0, "over-commit stays negative");
    assert!(l.free() < Some(0), "over-commit stays negative");
}

/// The TS bindings see the wire, not the Rust type: `Line`'s declaration
/// is `LineView`'s — six numbers, camelCase, the two measured ones
/// nullable. A declaration comparison only; nothing is written or
/// exported.
#[cfg(feature = "ts")]
#[test]
fn line_ts_declaration_matches_view() {
    use ts_rs::TS;
    let cfg = ts_rs::Config::new().with_large_int("number");
    let line = Line::inline(&cfg);
    let view = LineView::inline(&cfg);
    assert_eq!(line, view, "Line's TS type is exactly LineView's");
    // All six numbers, camelCase; the two measured ones nullable.
    let flat = line.replace(' ', "");
    for key in [
        "capacity",
        "allocatable",
        "requested",
        "inUse",
        "schedulable",
        "free",
    ] {
        assert!(
            flat.contains(&format!("{key}:number")),
            "missing {key}: {line}"
        );
    }
    assert!(line.contains("inUse: number | null"), "{line}");
    assert!(line.contains("free: number | null"), "{line}");
}
