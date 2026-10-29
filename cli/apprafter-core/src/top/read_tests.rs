// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.5-e: `top`'s read on the `Kube` trait (overview §3.3, B60, B72): the reads in `top`'s
//! order, its two answers with nothing to measure, the CLI's own error for a refused read,
//! every measurement's reason in the cluster's words — our own deadline included (B8 (4)) —
//! and the report as the desktop receives it. On `FakeKube` (every OS) with d5-a2's one-node
//! cluster (`fixtures::top`); `read` on a scratch store, through the access. No test measures
//! time.

use serde_json::json;

use super::*;
use crate::fixtures::list;
use crate::fixtures::top::{node, node_metrics, pod_metrics, solo_nodes, solo_pods, summary, NODE};
use crate::kube::{raw_args, FakeKube, FakeReply};

const NOT_SERVED: &str =
    "Error from server (NotFound): the server could not find the requested resource";
const UNAVAILABLE: &str = "Error from server (ServiceUnavailable): the server is currently \
                           unable to handle the request";
const BAD_GATEWAY: &str = "Error from server (InternalError): an error on the server (\"proxy \
                           error\") has prevented the request from succeeding";
const REFUSED: &str = "The connection to the server 127.0.0.1:1 was refused - did you specify \
                       the right host or port?";

/// kubectl printing `body`, exit 0.
fn out(body: &Value) -> FakeReply {
    FakeReply::Out(body.to_string())
}

/// kubectl failing with `line` on stderr, exit 1.
fn fail(line: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!("{line}\n"),
    }
}

/// d5-a2's one-node cluster running `pods`, every read `top` makes answered.
fn answering(pods: &[Value]) -> FakeKube {
    FakeKube::new()
        .on_get(&NODES, out(&solo_nodes()))
        .on_get(&PODS, out(&list(pods.to_vec())))
        .on_raw(NODE_METRICS, out(&node_metrics()))
        .on_raw(POD_METRICS, out(&pod_metrics(pods)))
        .on_raw(&summary_path(NODE), out(&summary(pods)))
}

/// Two nodes, `a` and `b`, running nothing; their Summaries answered as given.
fn two_nodes(a: FakeReply, b: FakeReply) -> FakeKube {
    FakeKube::new()
        .on_get(
            &NODES,
            out(&list(vec![node("a", false, true), node("b", false, true)])),
        )
        .on_get(&PODS, out(&list(vec![])))
        .on_raw(NODE_METRICS, out(&node_metrics()))
        .on_raw(POD_METRICS, out(&pod_metrics(&[])))
        .on_raw(&summary_path("a"), a)
        .on_raw(&summary_path("b"), b)
}

fn read_report(kube: &FakeKube) -> TopReport {
    match read_with(kube, &CancellationToken::new()) {
        Ok(TopRead::Report { report }) => *report,
        other => panic!("expected a report, got {other:?}"),
    }
}

/// B60, B72: `top` reads the nodes, every pod, both metrics and each node's Summary, in that
/// order, and reports all four buckets — `Other` too, empty or not.
#[test]
fn a_cluster_is_read_in_tops_order_and_reported() {
    let kube = answering(&solo_pods());
    let report = read_report(&kube);
    kube.assert_all_answered();
    assert_eq!(
        kube.calls(),
        [
            NODES.args(),
            PODS.args(),
            raw_args(NODE_METRICS),
            raw_args(POD_METRICS),
            raw_args("/api/v1/nodes/solo-1/proxy/stats/summary"),
        ]
    );
    let n = &report.nodes[0];
    assert_eq!((report.nodes.len(), n.name.as_str()), (1, NODE));
    assert_eq!(n.cpu.requested, 400, "100m + 250m + 50m");
    assert_eq!(n.cpu.in_use, Some(413));
    assert_eq!(n.disk.in_use, Some(11_567_756_288));
    assert_eq!(report.cpu_mem_absent, None);
    assert_eq!(report.disk_absent, None);
    let buckets: Vec<(Bucket, usize)> = report
        .buckets
        .iter()
        .map(|b| (b.bucket, b.totals.pods))
        .collect();
    assert_eq!(
        buckets,
        [
            (Bucket::Platform, 1),
            (Bucket::Integrated, 1),
            (Bucket::Applications, 1),
            (Bucket::Other, 0),
        ]
    );
}

/// `get nodes` answered 404: no node list, and nothing more is read (today's first refusal,
/// a fact the CLI words).
#[test]
fn no_node_list_is_its_own_answer_and_reads_nothing_more() {
    let kube = FakeKube::new().on_get(&NODES, fail(NOT_SERVED));
    assert_eq!(
        read_with(&kube, &CancellationToken::new()).unwrap(),
        TopRead::NoNodeList
    );
    assert_eq!(kube.calls(), [NODES.args()]);
}

/// An empty node list: no capacity to show, and nothing more is read (today's second
/// refusal).
#[test]
fn no_nodes_is_its_own_answer_and_reads_nothing_more() {
    let kube = FakeKube::new().on_get(&NODES, out(&list(vec![])));
    assert_eq!(
        read_with(&kube, &CancellationToken::new()).unwrap(),
        TopRead::NoNodes
    );
    assert_eq!(kube.calls(), [NODES.args()]);
}

/// B2: a node read the cluster refused is the CLI's own kubectl error, whole (`top/unreachable`
/// prints it), and nothing more is read.
#[test]
fn a_refused_node_read_is_the_clis_kubectl_error() {
    let kube = FakeKube::new().otherwise(fail(REFUSED));
    let e = read_with(&kube, &CancellationToken::new()).unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("kubectl get nodes failed (exit Some(1)): {REFUSED}\n")
    );
    assert_eq!(kube.calls(), [NODES.args()]);
}

/// No metrics-server: CPU and memory are not measured and the cluster's own line says why;
/// disk, read apart, still is. Both metrics reads run: the pods' though the nodes' failed
/// (d5-a2's F9).
#[test]
fn metrics_not_served_blanks_cpu_and_memory_in_the_clusters_words() {
    let kube = answering(&solo_pods())
        .on_raw(NODE_METRICS, fail(NOT_SERVED))
        .on_raw(POD_METRICS, fail(NOT_SERVED));
    let r = read_report(&kube);
    assert_eq!(r.cpu_mem_absent.as_deref(), Some(NOT_SERVED));
    assert_eq!(r.nodes[0].cpu.in_use, None);
    assert_eq!(r.nodes[0].disk.in_use, Some(11_567_756_288));
    assert_eq!(
        kube.calls()[3],
        raw_args(POD_METRICS),
        "the pods' read ran though the nodes' failed"
    );
    assert_eq!(kube.calls().len(), 5);
}

/// The pods' samples failing blanks CPU and memory for the nodes too: a node sample without
/// the pods' is not half a measurement.
#[test]
fn a_failed_pod_sample_blanks_the_nodes_cpu_and_memory_too() {
    let kube = answering(&solo_pods()).on_raw(POD_METRICS, fail(UNAVAILABLE));
    let r = read_report(&kube);
    assert_eq!(r.cpu_mem_absent.as_deref(), Some(UNAVAILABLE));
    assert_eq!(r.nodes[0].cpu.in_use, None);
    assert_eq!(r.nodes[0].memory.in_use, None);
}

/// One node's Summary failing blanks the whole disk column, the others' figures dropped: a
/// total from some of the nodes looks whole and is not.
#[test]
fn a_failed_summary_blanks_the_whole_disk_column() {
    let kube = two_nodes(out(&summary(&[])), fail(UNAVAILABLE));
    let r = read_report(&kube);
    assert_eq!(r.disk_absent, Some(format!("b: {UNAVAILABLE}")));
    assert_eq!(
        r.nodes[0].disk.in_use, None,
        "a's own figure is dropped too"
    );
    kube.assert_all_answered();
}

/// Two Summaries failing: the reason names the first node that failed, in its words.
#[test]
fn a_summary_failure_names_the_first_node_that_failed() {
    let kube = two_nodes(fail(BAD_GATEWAY), fail(UNAVAILABLE));
    assert_eq!(
        read_report(&kube).disk_absent,
        Some(format!("a: {BAD_GATEWAY}"))
    );
}

/// B8 (4): a measurement that gets no answer within our own deadline is that measurement's
/// reason — `top` never fails on a measurement — and the rest of the report stands.
#[test]
fn a_silent_measurement_is_its_reason_never_a_failure_of_top() {
    let kube = answering(&solo_pods()).on_raw(&summary_path(NODE), FakeReply::Silent);
    let r = read_report(&kube);
    assert_eq!(
        r.disk_absent.as_deref(),
        Some("solo-1: no answer within 12 s")
    );
    assert_eq!(r.nodes[0].cpu.in_use, Some(413));
}

/// B8 (4): a node read that gets no answer within our own deadline fails `top`: unreachable.
#[test]
fn a_silent_node_read_fails_top_at_our_deadline() {
    let kube = FakeKube::new().on_get(&NODES, FakeReply::Silent);
    match read_with(&kube, &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail,
        }) => assert_eq!(detail, "no answer within 12 s"),
        other => panic!("expected our own deadline, got {other:?}"),
    }
}

/// A tripped token reads nothing.
#[test]
fn a_cancelled_read_asks_nothing() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let kube = answering(&solo_pods());
    assert!(matches!(
        read_with(&kube, &cancel),
        Err(CoreError::Cancelled)
    ));
    assert!(kube.calls().is_empty());
}

/// B61, B72: the CLI fetch layer's test, its stderr fixtures and assertions kept — a kubectl
/// diagnostic is reduced to the sentence that names the problem, and a silent failure has
/// `top`'s own words — now through `Kube::raw` and the measurement it fails.
#[test]
fn a_kubectl_diagnostic_is_reduced_to_the_sentence_that_names_the_problem() {
    let disk = |stderr: &str| {
        let reply = FakeReply::Fail {
            exit: 1,
            stderr: stderr.to_string(),
        };
        read_report(&answering(&solo_pods()).on_raw(&summary_path(NODE), reply)).disk_absent
    };
    let diagnostic = concat!(
        "\nError from server (NotFound): the server could not find the requested resource\n",
        "Usage:\n  kubectl get\n"
    );
    assert_eq!(disk(diagnostic), Some(format!("solo-1: {NOT_SERVED}")));
    assert_eq!(
        disk("   \n\n").as_deref(),
        Some("solo-1: kubectl failed without a message")
    );
}

/// The report as the desktop receives it (d5-g freezes it): camelCase fields, snake_case
/// buckets, the outcome tagged by `status`.
#[test]
fn the_read_serialises_in_camel_case_tagged_by_status() {
    assert_eq!(
        serde_json::to_value(TopRead::NoNodes).unwrap(),
        json!({"status": "no_nodes"})
    );
    assert_eq!(
        serde_json::to_value(TopRead::NoNodeList).unwrap(),
        json!({"status": "no_node_list"})
    );
    let read = read_with(&answering(&solo_pods()), &CancellationToken::new()).unwrap();
    let v = serde_json::to_value(&read).unwrap();
    assert_eq!(v["status"], "report");
    let r = &v["report"];
    assert_eq!(r["buckets"][1]["bucket"], "integrated");
    assert_eq!(r["nodes"][0]["cpu"]["inUse"], 413);
    assert_eq!(r["total"]["cpuRequest"], 400);
    assert_eq!(r["unsampledUsage"], 0);
    assert_eq!(r["otherNamespaces"], json!([]));
    assert!(r.get("cpuMemAbsent").is_some_and(Value::is_null), "{r}");
}

/// `read` opens the target's cluster through the one door before it reads: a target with no
/// server is the access's own refusal.
#[test]
fn read_is_refused_where_the_access_is() {
    let (_dir, ctx) = crate::target::testkit::store(&["prod"], Some("prod"));
    let prod = TargetRef::named(&ctx, "prod").unwrap();
    let got = read(&ctx, &prod, &CancellationToken::new());
    assert!(
        matches!(
            &got,
            Err(CoreError::NoCluster {
                target,
                why: crate::cluster::NoClusterWhy::NotProvisioned,
            }) if target == "prod"
        ),
        "{got:?}"
    );
}

/// `read` is the access, then [`read_with`] over it: on a target whose kubeconfig is cached in
/// clear, a kubectl that answers an empty node list reads as no nodes.
#[cfg(unix)]
#[test]
fn read_opens_the_targets_cluster_then_reads_it() {
    let (dir, ctx) = crate::target::testkit::store(&["prod"], Some("prod"));
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    crate::kube::tests::fake_kubectl(&bin, r#"printf '%s' '{"items":[]}'"#);
    // Critic round, M1: the full path, so Windows' cross-clippy sees no Unix-only import.
    let ctx = ctx.with_tool_search_path(bin.into_os_string(), crate::context::PathSource::Explicit);
    let state = json!({"hetzner_cloud": {
        "server_id": 7,
        "server_name": "n",
        "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n"
    }});
    crate::target::testkit::seed_state_raw(&ctx, "prod", &state.to_string());
    let prod = TargetRef::named(&ctx, "prod").unwrap();
    assert_eq!(
        read(&ctx, &prod, &CancellationToken::new()).unwrap(),
        TopRead::NoNodes
    );
}

/// The desktop's view (d5-g): every Line inside the serialized report
/// carries Core's computed `schedulable`/`free` next to the raw facts —
/// and the unmeasured shape keeps its `null`s, explicitly.
#[test]
fn report_serialized_lines_have_core_computed_fields() {
    // Measured: the JSON carries what the Line's methods computed,
    // saved before serializing.
    let report = read_report(&answering(&solo_pods()));
    let cpu = &report.nodes[0].cpu;
    let expected = json!({
        "capacity": cpu.capacity,
        "allocatable": cpu.allocatable,
        "requested": cpu.requested,
        "inUse": cpu.in_use,
        "schedulable": cpu.schedulable(),
        "free": cpu.free(),
    });
    let v = serde_json::to_value(&report).unwrap();
    assert_eq!(v["nodes"][0]["cpu"], expected);

    // Unmeasured: the nested Line keeps explicit nulls, and
    // `schedulable` still answers from what was claimed.
    let kube = answering(&solo_pods())
        .on_raw(NODE_METRICS, fail(NOT_SERVED))
        .on_raw(POD_METRICS, fail(NOT_SERVED));
    let r = read_report(&kube);
    let cpu = &r.nodes[0].cpu;
    assert_eq!(cpu.in_use, None);
    assert_eq!(cpu.free(), None);
    let expected = json!({
        "capacity": cpu.capacity,
        "allocatable": cpu.allocatable,
        "requested": cpu.requested,
        "inUse": Value::Null,
        "schedulable": cpu.schedulable(),
        "free": Value::Null,
    });
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["nodes"][0]["cpu"], expected);
}
