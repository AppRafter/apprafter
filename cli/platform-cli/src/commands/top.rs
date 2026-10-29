// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter top`: the CLI's arm (plan §2.27e). The report is the core's
//! (`apprafter_core::top`, D.5-e) and its words are the CLI renderer's (`render::top`); the
//! fetch below reads the cluster for them.

use std::path::Path;
use std::process::Command;

use apprafter_core::top::{
    build_report, parse_node_metrics, parse_nodes, parse_pod_metrics, parse_pods,
    summary_node_disk_used, summary_pod_disk_used, Measurements, NodeCapacity,
};
use apprafter_core::TargetRef;
use cli_core::{CliError, Result};
use serde_json::Value;

use crate::commands::k8s_helpers::{
    ensure_kubeconfig_tempfile, kubectl_get_json, kubectl_get_json_cluster_wide,
};
use crate::commands::state_paths::resolve_state_paths;

// ---------------------------------------------------------------------------
// Fetch layer (the only part that touches a cluster)
// ---------------------------------------------------------------------------

/// `kubectl get --raw <path>`, with the cluster's own words on failure.
///
/// Its own spawn rather than a `k8s_helpers` getter because the two APIs
/// this reaches are not `kubectl get`-able resources on every cluster,
/// and because the STDERR is the product here: "the server could not
/// find the requested resource" is what tells a reader metrics-server is
/// missing, and a classified error type would replace it with our guess.
fn kubectl_raw(path: &str, kubeconfig: &Path) -> std::result::Result<Value, String> {
    let out = Command::new("kubectl")
        .args(["get", "--raw", path])
        .env("KUBECONFIG", kubeconfig)
        .output()
        .map_err(|e| format!("could not run kubectl: {e}"))?;
    if !out.status.success() {
        return Err(first_line(&String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("{path}: response was not JSON: {e}"))
}

/// The first non-empty line of a kubectl diagnostic, which is the
/// sentence that names the problem; the rest is usage text.
fn first_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("kubectl failed without a message")
        .to_string()
}

/// Read every measurement that is available, recording why for every one
/// that is not. Never fails: an unmeasurable cluster still gets its
/// capacity and requests table.
fn measure(nodes: &[NodeCapacity], kubeconfig: &Path) -> Measurements {
    let mut m = Measurements::default();

    match (
        kubectl_raw("/apis/metrics.k8s.io/v1beta1/nodes", kubeconfig),
        kubectl_raw("/apis/metrics.k8s.io/v1beta1/pods", kubeconfig),
    ) {
        (Ok(n), Ok(p)) => {
            m.nodes = parse_node_metrics(&n);
            m.pods = parse_pod_metrics(&p);
        }
        (Err(why), _) | (_, Err(why)) => m.cpu_mem_absent = Some(why),
    }

    // One Summary fetch per node, and one failure is enough to blank the
    // column: a disk total assembled from some of the nodes is a number
    // that looks whole and is not.
    let mut disk_failure = None;
    for n in nodes {
        match kubectl_raw(
            &format!("/api/v1/nodes/{}/proxy/stats/summary", n.name),
            kubeconfig,
        ) {
            Ok(summary) => {
                if let Some(used) = summary_node_disk_used(&summary) {
                    m.node_disk_used.insert(n.name.clone(), used);
                }
                m.pod_disk_used.extend(summary_pod_disk_used(&summary));
            }
            Err(why) => {
                disk_failure.get_or_insert(format!("{}: {why}", n.name));
            }
        }
    }
    if let Some(why) = disk_failure {
        m.node_disk_used.clear();
        m.pod_disk_used.clear();
        m.disk_absent = Some(why);
    }

    m
}

/// `apprafter top`. Read-only throughout.
pub fn run() -> Result<()> {
    // D.5 B65 (B8 (5)): today's resolution — the store's privacy first, then the active
    // pointer — and a pointer that names a removed target is refused as such
    // (`target_not_found`), never read as a target with no cluster.
    let resolved = resolve_state_paths(None)?;
    let ctx = crate::context::legacy_context()?;
    TargetRef::named(&ctx, &resolved.target_name).map_err(crate::context::into_cli_error)?;
    let kc = ensure_kubeconfig_tempfile()?;
    // D.4a T46: everything this command reads of the store is in hand; the store's key goes.
    crate::vault_access::end_secret_phase();

    let nodes_json = kubectl_get_json("nodes", None, None, kc.path())?.ok_or_else(|| {
        CliError::Other("the cluster returned no node list — is the apiserver reachable?".into())
    })?;
    let nodes = parse_nodes(&nodes_json);
    if nodes.is_empty() {
        return Err(CliError::Other(
            "the cluster reports no nodes, so there is no capacity to show".into(),
        ));
    }

    let pods_json = kubectl_get_json_cluster_wide("pods", None, kc.path())?.unwrap_or(Value::Null);
    let pods = parse_pods(&pods_json);

    let measured = measure(&nodes, kc.path());
    print!(
        "{}",
        crate::render::top::render(&build_report(&nodes, &pods, &measured))
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
