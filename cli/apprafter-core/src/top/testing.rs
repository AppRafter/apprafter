// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The fixtures of `top`'s unit tests (D.5-e, B61), moved verbatim from platform-cli's
//! `commands/top/tests.rs`: the core's tests of the facts and the CLI renderer's tests of the
//! words read the same cluster. Every fixture is the shape the apiserver, metrics-server and the
//! kubelet Summary API actually emit — node capacity in `Ki` and in bare bytes (k3s writes
//! allocatable `ephemeral-storage` unsuffixed), metrics CPU in nanocores, pod usage split per
//! container. Behind `test-support` and `cfg(test)`: never in a shipped binary.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::{
    build_report, parse_node_metrics, parse_nodes, parse_pod_metrics, parse_pods,
    summary_node_disk_used, summary_pod_disk_used, Bucket, Measurements, TopReport, Totals,
};

/// A Hetzner `cx22`-shaped k3s node: 2 vCPU, ~3.7Gi RAM, ~38Gi disk.
pub fn node_list() -> Value {
    json!({ "items": [ node("solo-1", false, true) ] })
}

pub fn node(name: &str, cordoned: bool, ready: bool) -> Value {
    json!({
        "metadata": { "name": name },
        "spec": { "unschedulable": cordoned },
        "status": {
            "capacity": {
                "cpu": "2",
                "memory": "3908620Ki",
                "ephemeral-storage": "40593708Ki",
                "pods": "110"
            },
            "allocatable": {
                // NOT equal to capacity, and deliberately in the
                // fractional-core spelling. Every AppRafter node ships
                // `kube-reserved=cpu=100m` (2.16d, `user_data.rs`), so a
                // 2-vCPU node really does report `1900m` here. While this
                // read `"2"`, reading `capacity` instead of `allocatable`
                // for CPU was a mutation the whole suite passed — the one
                // resource whose two numbers were identical was the one
                // nothing could catch.
                "cpu": "1900m",
                "memory": "3383820Ki",
                // k3s writes this one as a bare byte count.
                "ephemeral-storage": "39492531133",
                "pods": "110"
            },
            "conditions": [
                { "type": "MemoryPressure", "status": "False" },
                { "type": "Ready", "status": if ready { "True" } else { "False" } }
            ]
        }
    })
}

pub fn pod(
    namespace: &str,
    name: &str,
    node: Option<&str>,
    labels: Value,
    cpu: &str,
    mem: &str,
) -> Value {
    json!({
        "metadata": { "namespace": namespace, "name": name, "labels": labels },
        "spec": {
            "nodeName": node,
            "containers": [
                { "name": "main", "resources": { "requests": { "cpu": cpu, "memory": mem } } }
            ]
        },
        "status": { "phase": "Running" }
    })
}

/// One pod of each bucket, all on `solo-1`.
pub fn pod_list() -> Value {
    json!({ "items": [
        pod("kube-system", "cilium-abcde", Some("solo-1"),
            json!({ "k8s-app": "cilium" }), "100m", "128Mi"),
        pod("cnpg-system", "platform-postgres-1", Some("solo-1"),
            json!({ "cnpg.io/cluster": "platform-postgres", "role": "primary" }), "250m", "512Mi"),
        pod("apprafter", "shop-prod-7f9c", Some("solo-1"),
            json!({ "apprafter": "true", "apprafter.io/application": "shop",
                    "app.kubernetes.io/managed-by": "apprafter-operator" }), "50m", "64Mi"),
        pod("skunkworks", "hand-rolled", Some("solo-1"),
            json!({}), "25m", "32Mi"),
    ]})
}

pub fn node_metrics() -> Value {
    json!({ "kind": "NodeMetricsList", "items": [
        // metrics-server reports CPU in NANOCORES.
        { "metadata": { "name": "solo-1" },
          "usage": { "cpu": "412500000n", "memory": "1258291Ki" } }
    ]})
}

pub fn pod_metrics() -> Value {
    json!({ "kind": "PodMetricsList", "items": [
        { "metadata": { "namespace": "kube-system", "name": "cilium-abcde" },
          "containers": [ { "name": "cilium-agent", "usage": { "cpu": "31000000n", "memory": "102400Ki" } } ] },
        { "metadata": { "namespace": "cnpg-system", "name": "platform-postgres-1" },
          "containers": [ { "name": "postgres", "usage": { "cpu": "12000000n", "memory": "204800Ki" } } ] },
        { "metadata": { "namespace": "apprafter", "name": "shop-prod-7f9c" },
          "containers": [ { "name": "main", "usage": { "cpu": "3000000n", "memory": "20480Ki" } } ] },
        { "metadata": { "namespace": "skunkworks", "name": "hand-rolled" },
          "containers": [ { "name": "main", "usage": { "cpu": "0", "memory": "4096Ki" } } ] },
    ]})
}

pub fn summary() -> Value {
    json!({
        "node": {
            "nodeName": "solo-1",
            "fs": { "availableBytes": 30_000_000_000i64, "capacityBytes": 41_567_756_288i64,
                    "usedBytes": 9_000_000_000i64 }
        },
        "pods": [
            { "podRef": { "namespace": "kube-system", "name": "cilium-abcde" },
              "ephemeral-storage": { "usedBytes": 40_960 } },
            { "podRef": { "namespace": "cnpg-system", "name": "platform-postgres-1" },
              "ephemeral-storage": { "usedBytes": 1_048_576 } },
            { "podRef": { "namespace": "apprafter", "name": "shop-prod-7f9c" },
              "ephemeral-storage": { "usedBytes": 524_288 } },
            { "podRef": { "namespace": "skunkworks", "name": "hand-rolled" },
              "ephemeral-storage": { "usedBytes": 4_096 } },
        ]
    })
}

/// Every measurement present, as a healthy Tier-1 cluster serves them.
pub fn all_measured() -> Measurements {
    Measurements {
        nodes: parse_node_metrics(&node_metrics()),
        pods: parse_pod_metrics(&pod_metrics()),
        node_disk_used: BTreeMap::from([(
            "solo-1".to_string(),
            summary_node_disk_used(&summary()).unwrap(),
        )]),
        pod_disk_used: summary_pod_disk_used(&summary()),
        cpu_mem_absent: None,
        disk_absent: None,
    }
}

/// A cluster with no metrics-server and no reachable kubelet Summary.
pub fn nothing_measured() -> Measurements {
    Measurements {
        cpu_mem_absent: Some(
            "Error from server (NotFound): the server could not find the requested resource".into(),
        ),
        disk_absent: Some(
            "solo-1: Error from server (Forbidden): nodes \"solo-1\" is forbidden".into(),
        ),
        ..Measurements::default()
    }
}

pub fn report(measured: &Measurements) -> TopReport {
    build_report(
        &parse_nodes(&node_list()),
        &parse_pods(&pod_list()),
        measured,
    )
}

pub fn bucket(r: &TopReport, b: Bucket) -> &Totals {
    &r.buckets
        .iter()
        .find(|x| x.bucket == b)
        .expect("bucket present")
        .totals
}
