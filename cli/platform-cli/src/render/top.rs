// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! How the CLI shows `apprafter top`'s report (D.5-e, overview B5): the node tables, the
//! workload breakdown and the notes under them, in the words `top` has always printed. The
//! numbers are the core's (`apprafter_core::top`); every word, mark and order here is the CLI's.

use apprafter_core::top::TopRead;
use apprafter_core::top::{Bucket, Line, NodeReport, TopReport, Totals};
use cli_core::quantity::{humanise_bytes, humanise_millicores};
use cli_core::{CliError, Result};
use tabled::{settings::Style, Table, Tabled};

/// What `apprafter top` prints for `read`: the screen, or today's refusal when the cluster gave
/// nothing to measure against (exit 1, the words of `top` before D.5).
pub(crate) fn screen(read: &TopRead) -> Result<String> {
    match read {
        TopRead::Report { report } => Ok(render(report)),
        TopRead::NoNodeList => Err(CliError::Other(
            "the cluster returned no node list — is the apiserver reachable?".into(),
        )),
        TopRead::NoNodes => Err(CliError::Other(
            "the cluster reports no nodes, so there is no capacity to show".into(),
        )),
    }
}

/// A bucket's row label (moved from `Bucket::label`: the words are the renderer's, B5).
fn bucket_label(bucket: Bucket) -> &'static str {
    match bucket {
        Bucket::Platform => "platform",
        Bucket::Integrated => "integrated services",
        Bucket::Applications => "applications",
        Bucket::Other => "other",
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// The em-dash that stands for "not measured". One constant, because a
/// reader learning what it means on one table must find the same mark on
/// the other.
const UNMEASURED: &str = "—";

#[derive(Tabled)]
struct NodeTableRow {
    #[tabled(rename = "RESOURCE")]
    resource: String,
    #[tabled(rename = "CAPACITY")]
    capacity: String,
    #[tabled(rename = "ALLOCATABLE")]
    allocatable: String,
    #[tabled(rename = "REQUESTED")]
    requested: String,
    #[tabled(rename = "SCHEDULABLE")]
    schedulable: String,
    #[tabled(rename = "IN-USE")]
    in_use: String,
    #[tabled(rename = "FREE")]
    free: String,
}

#[derive(Tabled)]
struct BucketTableRow {
    #[tabled(rename = "BUCKET")]
    bucket: String,
    #[tabled(rename = "PODS")]
    pods: String,
    #[tabled(rename = "CPU REQ")]
    cpu_request: String,
    #[tabled(rename = "CPU USE")]
    cpu_use: String,
    #[tabled(rename = "MEM REQ")]
    mem_request: String,
    #[tabled(rename = "MEM USE")]
    mem_use: String,
    #[tabled(rename = "DISK REQ")]
    disk_request: String,
    #[tabled(rename = "DISK USE")]
    disk_use: String,
}

fn node_rows(n: &NodeReport) -> Vec<NodeTableRow> {
    let row = |name: &str, l: &Line, f: fn(i64) -> String| NodeTableRow {
        resource: name.to_string(),
        capacity: f(l.capacity),
        allocatable: f(l.allocatable),
        requested: f(l.requested),
        schedulable: f(l.schedulable()),
        in_use: l.in_use.map(f).unwrap_or_else(|| UNMEASURED.to_string()),
        free: l.free().map(f).unwrap_or_else(|| UNMEASURED.to_string()),
    };
    vec![
        row("CPU", &n.cpu, humanise_millicores),
        row("Memory", &n.memory, humanise_bytes),
        row("Disk", &n.disk, humanise_bytes),
    ]
}

fn bucket_row(label: &str, b: &Totals) -> BucketTableRow {
    let m =
        |v: Option<i64>, f: fn(i64) -> String| v.map(f).unwrap_or_else(|| UNMEASURED.to_string());
    BucketTableRow {
        bucket: label.to_string(),
        pods: b.pods.to_string(),
        cpu_request: humanise_millicores(b.cpu_request),
        cpu_use: m(b.cpu_use, humanise_millicores),
        mem_request: humanise_bytes(b.mem_request),
        mem_use: m(b.mem_use, humanise_bytes),
        disk_request: humanise_bytes(b.disk_request),
        disk_use: m(b.disk_use, humanise_bytes),
    }
}

/// Render the whole screen. Pure — the tests read exactly what an
/// operator reads.
pub fn render(report: &TopReport) -> String {
    let mut out = String::new();

    for n in &report.nodes {
        let state = format!(
            "{} · {}",
            if n.ready { "Ready" } else { "NotReady" },
            if n.cordoned {
                "cordoned"
            } else {
                "schedulable"
            }
        );
        out.push_str(&format!("\nNode {} — {state}\n", n.name));
        out.push_str(&format!(
            "{}\n",
            Table::new(node_rows(n)).with(Style::blank())
        ));
    }

    if report.nodes.len() > 1 {
        out.push_str("\nCluster total\n");
        let summed = sum_nodes(&report.nodes);
        out.push_str(&format!(
            "{}\n",
            Table::new(node_rows(&summed)).with(Style::blank())
        ));
    }

    out.push_str(&format!(
        "\nWorkload breakdown — {} pods, cluster-wide\n",
        report.total.pods
    ));
    let mut rows: Vec<BucketTableRow> = report
        .buckets
        .iter()
        .map(|b| bucket_row(bucket_label(b.bucket), &b.totals))
        .collect();
    rows.push(bucket_row("TOTAL", &report.total));
    out.push_str(&format!("{}\n", Table::new(rows).with(Style::blank())));

    for note in notes(report) {
        out.push_str(&format!("\n{note}\n"));
    }
    out
}

/// A synthetic node report that is every node added together. Its
/// `in_use` is `None` unless EVERY node was measured: a total that
/// silently omits one node's usage reads as a smaller cluster.
fn sum_nodes(nodes: &[NodeReport]) -> NodeReport {
    let fold = |f: fn(&NodeReport) -> &Line| Line {
        capacity: nodes.iter().map(|n| f(n).capacity).sum(),
        allocatable: nodes.iter().map(|n| f(n).allocatable).sum(),
        requested: nodes.iter().map(|n| f(n).requested).sum(),
        in_use: nodes
            .iter()
            .map(|n| f(n).in_use)
            .try_fold(0i64, |acc, v| v.map(|v| acc + v)),
    };
    NodeReport {
        name: "cluster".to_string(),
        ready: nodes.iter().all(|n| n.ready),
        cordoned: nodes.iter().all(|n| n.cordoned),
        cpu: fold(|n| &n.cpu),
        memory: fold(|n| &n.memory),
        disk: fold(|n| &n.disk),
    }
}

/// The footnotes, in the order a reader needs them: first what the
/// columns mean, then why any of them are blank, then the two places
/// where the two tables legitimately disagree.
fn notes(report: &TopReport) -> Vec<String> {
    let mut out = vec![
        "SCHEDULABLE is allocatable − requested: what a new pod could still ask for.\n\
         FREE is allocatable − in-use: what is unused right now. A node can be fully \
         requested\nand barely used, or barely requested and full; these two columns are \
         what tells them apart."
            .to_string(),
    ];

    if let Some(why) = &report.cpu_mem_absent {
        out.push(format!(
            "CPU and memory IN-USE / FREE read `{UNMEASURED}` because nothing was measured. \
             `metrics.k8s.io`\nanswered:\n  {why}\nInstall or repair metrics-server \
             (`kubectl top` reads the same API). CAPACITY, ALLOCATABLE,\nREQUESTED and \
             SCHEDULABLE come from the node and pod specs and are unaffected."
        ));
    } else if report.unsampled_usage > 0 {
        out.push(format!(
            "{} pod(s) had no CPU / memory sample yet — metrics-server scrapes on an \
             interval, so a\npod younger than the last scrape has none. The CPU USE and MEM \
             USE columns under-count\nthose pods by however much they are using; the node's \
             own IN-USE does not.",
            report.unsampled_usage
        ));
    }

    match &report.disk_absent {
        Some(why) => out.push(format!(
            "Disk IN-USE / FREE and the DISK USE column read `{UNMEASURED}` because the \
             kubelet Summary API\n(`/api/v1/nodes/<node>/proxy/stats/summary`) could not be \
             read. It answered:\n  {why}\nDisk CAPACITY, ALLOCATABLE and REQUESTED are the \
             node's `ephemeral-storage` and are unaffected."
        )),
        None => {
            out.push(
                "Disk is `ephemeral-storage` — the node's root filesystem. The node's IN-USE \
                 is the whole\nfilesystem (OS, container images, logs and volume data \
                 included), so it is larger than the\nDISK USE column, which counts only each \
                 pod's writable layer, logs and emptyDir volumes."
                    .to_string(),
            );
            if report.unsampled_disk > 0 {
                out.push(format!(
                    "{} pod(s) had no ephemeral-storage sample — the kubelet does not report \
                     one for every\nvolume plugin. The DISK USE column under-counts those pods.",
                    report.unsampled_disk
                ));
            }
        }
    }

    if report.unscheduled > 0 {
        out.push(format!(
            "{} pod(s) are not scheduled to a node. Their requests are in the breakdown and \
             in no\nnode's REQUESTED, so the two tables will not add up until they are placed.",
            report.unscheduled
        ));
    }

    if !report.other_namespaces.is_empty() {
        out.push(format!(
            "`other` is not empty: {} pod(s) matched no bucket, in namespace(s) {}.\nThat is \
             either a workload the platform did not create, or this build's classifier is \
             behind\nthe cluster — please report the latter.",
            report
                .buckets
                .iter()
                .find(|b| b.bucket == Bucket::Other)
                .map(|b| b.totals.pods)
                .unwrap_or(0),
            report.other_namespaces.join(", ")
        ));
    }

    out
}

#[cfg(test)]
mod tests;
