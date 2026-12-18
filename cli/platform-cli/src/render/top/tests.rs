// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `top`'s words (D.5-e, B61): the tables, the dash for what was not measured and the notes,
//! read from the core's report of the same fixtures (`apprafter_core::top::testing`), assertions
//! unchanged. Nothing here touches a cluster.

use std::collections::BTreeMap;

use apprafter_core::top::testing::*;
use apprafter_core::top::{build_report, parse_nodes, parse_pods, Bucket, Measurements, Usage};
use serde_json::json;

use super::*;

// ---------------------------------------------------------------------------
// The arithmetic
// ---------------------------------------------------------------------------

#[test]
fn an_unscheduled_pod_is_in_the_breakdown_and_in_no_nodes_requested() {
    let pods = json!({ "items": [
        pod("apprafter", "placed", Some("solo-1"), json!({ "apprafter": "true" }), "100m", "64Mi"),
        pod("apprafter", "pending", None, json!({ "apprafter": "true" }), "900m", "512Mi"),
    ]});
    let r = build_report(
        &parse_nodes(&node_list()),
        &parse_pods(&pods),
        &Measurements::default(),
    );
    assert_eq!(r.nodes[0].cpu.requested, 100);
    assert_eq!(bucket(&r, Bucket::Applications).cpu_request, 1000);
    assert_eq!(r.unscheduled, 1);
    // And the disagreement is explained rather than left to be found.
    assert!(
        render(&r).contains("not scheduled to a node"),
        "the two tables disagree and nothing says why"
    );
}

#[test]
fn an_unclassified_pod_has_its_namespace_named_in_the_output() {
    // An `other` row that is normally empty is how a stale namespace
    // list announces itself — but only if the reader is told where to
    // look.
    let r = report(&all_measured());
    assert_eq!(r.other_namespaces, vec!["skunkworks".to_string()]);
    let text = render(&r);
    assert!(text.contains("`other` is not empty"), "{text}");
    assert!(text.contains("skunkworks"), "{text}");
}

#[test]
fn a_clean_cluster_says_nothing_about_other() {
    let pods = json!({ "items": [
        pod("apprafter", "x", Some("solo-1"), json!({ "apprafter": "true" }), "100m", "64Mi"),
    ]});
    let r = build_report(
        &parse_nodes(&node_list()),
        &parse_pods(&pods),
        &all_measured(),
    );
    assert!(r.other_namespaces.is_empty());
    assert!(!render(&r).contains("`other` is not empty"));
}

// ---------------------------------------------------------------------------
// Missing measurements
// ---------------------------------------------------------------------------

#[test]
fn what_was_not_measured_renders_as_a_dash_and_never_as_a_number() {
    let text = render(&report(&nothing_measured()));
    // The node table only: the footnotes below it talk ABOUT the mark,
    // and a filter that swept them up would pass on the sentence instead
    // of on the cell.
    let table = text
        .split("\nWorkload breakdown")
        .next()
        .expect("a node table");
    let mut rows = 0;
    for line in table.lines().filter(|l| {
        matches!(
            l.split_whitespace().next(),
            Some("CPU") | Some("Memory") | Some("Disk")
        )
    }) {
        rows += 1;
        assert_eq!(
            line.matches(UNMEASURED).count(),
            2,
            "IN-USE and FREE must both be unmeasured on: {line}"
        );
    }
    assert_eq!(rows, 3, "all three resource rows must be judged:\n{table}");
    // And the request-side columns are still real numbers.
    assert!(text.contains("425m"), "{text}");
}

#[test]
fn the_reason_a_measurement_is_missing_reaches_the_reader_verbatim() {
    // "no data" without a cause sends an operator to guess. The
    // cluster's own sentence is the one that names the fix.
    let text = render(&report(&nothing_measured()));
    assert!(
        text.contains("the server could not find the requested resource"),
        "{text}"
    );
    assert!(text.contains("metrics-server"), "{text}");
    assert!(text.contains("is forbidden"), "{text}");
    assert!(text.contains("stats/summary"), "{text}");
    // The half that is still trustworthy is named as such.
    assert!(text.contains("are unaffected"), "{text}");
}

#[test]
fn a_measured_cluster_prints_no_absence_notes() {
    let text = render(&report(&all_measured()));
    assert!(!text.contains("nothing was measured"), "{text}");
    assert!(!text.contains("could not be\nread"), "{text}");
    assert!(!text.contains("had no CPU / memory sample"), "{text}");
    // But it does explain why the node's disk figure exceeds the column.
    assert!(text.contains("container images"), "{text}");
}

#[test]
fn a_pod_metrics_has_no_sample_for_yet_is_counted_as_uncounted_not_as_idle() {
    // metrics-server scrapes on an interval. A pod younger than the last
    // scrape contributes 0 to its bucket, and a 0 that means "not
    // sampled" is the exact lie this command exists not to tell — so the
    // shortfall is named even though the cell cannot be blanked (the
    // other pods in the bucket were measured).
    let mut m = all_measured();
    m.pods
        .remove(&("apprafter".to_string(), "shop-prod-7f9c".to_string()));
    m.pod_disk_used
        .remove(&("apprafter".to_string(), "shop-prod-7f9c".to_string()));
    let r = build_report(&parse_nodes(&node_list()), &parse_pods(&pod_list()), &m);
    assert_eq!(r.unsampled_usage, 1);
    assert_eq!(r.unsampled_disk, 1);
    assert_eq!(bucket(&r, Bucket::Applications).cpu_use, Some(0));
    let text = render(&r);
    assert!(
        text.contains("1 pod(s) had no CPU / memory sample"),
        "{text}"
    );
    assert!(text.contains("under-count"), "{text}");
    assert!(
        text.contains("1 pod(s) had no ephemeral-storage sample"),
        "{text}"
    );
}

#[test]
fn an_unmeasurable_cluster_does_not_also_report_every_pod_as_unsampled() {
    // It would be true and useless: the columns are already `—` with a
    // reason, and a second note counting the same pods reads as a
    // separate fault.
    let r = report(&nothing_measured());
    assert_eq!(r.unsampled_usage, 0);
    assert_eq!(r.unsampled_disk, 0);
    assert!(!render(&r).contains("had no CPU / memory sample"));
}

#[test]
fn a_pending_pod_is_unscheduled_not_unsampled() {
    // A pod with no node can never have a metrics sample and is also using
    // nothing, so counting it as "not sampled yet" blames the scrape
    // interval for a pod the scrape was right to skip — and the footnote
    // then claims the USE columns under-count by an amount that is zero.
    // It is already reported on its own, as `unscheduled`.
    let mut pods = pod_list();
    pods["items"].as_array_mut().unwrap().push(pod(
        "apprafter",
        "waiting-for-room",
        None,
        json!({ "apprafter.io/application": "shop" }),
        "50m",
        "64Mi",
    ));
    let r = build_report(
        &parse_nodes(&node_list()),
        &parse_pods(&pods),
        &all_measured(),
    );
    assert_eq!(
        r.unscheduled, 1,
        "the Pending pod is reported as unscheduled"
    );
    assert_eq!(
        r.unsampled_usage, 0,
        "a Pending pod must not be counted as awaiting a scrape"
    );
    assert_eq!(r.unsampled_disk, 0);
    let text = render(&r);
    assert!(!text.contains("had no CPU / memory sample"), "{text}");
    assert!(!text.contains("under-count"), "{text}");
}

#[test]
fn a_cluster_with_metrics_but_no_summary_blanks_only_the_disk_half() {
    // The two sources fail independently; telling the reader "no
    // metrics" while half the table is populated sends them to fix the
    // wrong thing.
    let mut m = all_measured();
    m.node_disk_used.clear();
    m.pod_disk_used.clear();
    m.disk_absent = Some("solo-1: nodes \"solo-1\" is forbidden".into());
    let r = build_report(&parse_nodes(&node_list()), &parse_pods(&pod_list()), &m);
    assert_eq!(r.nodes[0].cpu.in_use, Some(413));
    assert_eq!(r.nodes[0].disk.in_use, None);
    assert_eq!(bucket(&r, Bucket::Platform).cpu_use, Some(31));
    assert_eq!(bucket(&r, Bucket::Platform).disk_use, None);
    let text = render(&r);
    assert!(!text.contains("metrics-server"), "{text}");
    assert!(text.contains("stats/summary"), "{text}");
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

#[test]
fn every_bucket_gets_a_row_even_when_it_holds_nothing() {
    // The empty row is the point: a reader who never sees `other` cannot
    // tell an empty bucket from a bucket that was dropped.
    let pods = json!({ "items": [
        pod("kube-system", "only", Some("solo-1"), json!({}), "10m", "8Mi"),
    ]});
    let text = render(&build_report(
        &parse_nodes(&node_list()),
        &parse_pods(&pods),
        &all_measured(),
    ));
    for b in Bucket::ALL {
        assert!(
            text.contains(bucket_label(b)),
            "missing row {}: {text}",
            bucket_label(b)
        );
    }
    assert!(text.contains("TOTAL"), "{text}");
}

#[test]
fn the_six_column_headings_are_all_present_and_so_is_their_definition() {
    let text = render(&report(&all_measured()));
    for h in [
        "CAPACITY",
        "ALLOCATABLE",
        "REQUESTED",
        "SCHEDULABLE",
        "IN-USE",
        "FREE",
    ] {
        assert!(text.contains(h), "missing column {h}: {text}");
    }
    assert!(text.contains("allocatable − requested"), "{text}");
    assert!(text.contains("allocatable − in-use"), "{text}");
}

#[test]
fn a_second_node_gets_its_own_table_and_a_cluster_total() {
    let nodes = json!({ "items": [ node("a", false, true), node("b", true, true) ] });
    let pods = json!({ "items": [
        pod("apprafter", "x", Some("a"), json!({ "apprafter": "true" }), "100m", "64Mi"),
        pod("apprafter", "y", Some("b"), json!({ "apprafter": "true" }), "700m", "256Mi"),
    ]});
    let measured = Measurements {
        nodes: BTreeMap::from([
            (
                "a".into(),
                Usage {
                    cpu_milli: 300,
                    mem_bytes: 1_000_000,
                },
            ),
            (
                "b".into(),
                Usage {
                    cpu_milli: 900,
                    mem_bytes: 2_000_000,
                },
            ),
        ]),
        node_disk_used: BTreeMap::from([("a".into(), 10), ("b".into(), 20)]),
        ..Measurements::default()
    };
    let r = build_report(&parse_nodes(&nodes), &parse_pods(&pods), &measured);
    let text = render(&r);
    assert!(text.contains("Node a — Ready · schedulable"), "{text}");
    assert!(text.contains("Node b — Ready · cordoned"), "{text}");
    assert!(text.contains("Cluster total"), "{text}");
    // 2 + 2 cores of capacity, and both nodes' usage added up.
    let summed = sum_nodes(&r.nodes);
    assert_eq!(summed.cpu.capacity, 4000);
    assert_eq!(summed.cpu.in_use, Some(1200));
    assert_eq!(summed.cpu.requested, 800);
    assert_eq!(summed.disk.in_use, Some(30));
}

#[test]
fn one_node_gets_no_cluster_total_because_it_would_be_the_same_table_twice() {
    assert!(!render(&report(&all_measured())).contains("Cluster total"));
}

#[test]
fn a_cluster_total_missing_one_nodes_usage_is_absent_rather_than_short() {
    // Adding up the nodes that answered produces a number that looks
    // whole and is not — the one failure mode a total has.
    let nodes = json!({ "items": [ node("a", false, true), node("b", false, true) ] });
    let measured = Measurements {
        nodes: BTreeMap::from([(
            "a".into(),
            Usage {
                cpu_milli: 300,
                mem_bytes: 1,
            },
        )]),
        ..Measurements::default()
    };
    let r = build_report(&parse_nodes(&nodes), &[], &measured);
    assert_eq!(r.nodes[0].cpu.in_use, Some(300));
    assert_eq!(r.nodes[1].cpu.in_use, None);
    assert_eq!(sum_nodes(&r.nodes).cpu.in_use, None);
}

/// D.5-e: today's two refusals, moved from the arm with their words — `top/no_nodes` pins the
/// second end to end; nothing else pins the first.
#[test]
fn a_cluster_with_nothing_to_measure_is_refused_in_todays_words() {
    let words = |read: TopRead| match screen(&read) {
        Err(CliError::Other(text)) => text,
        other => panic!("expected the catch-all refusal, got {other:?}"),
    };
    assert_eq!(
        words(TopRead::NoNodeList),
        "the cluster returned no node list — is the apiserver reachable?"
    );
    assert_eq!(
        words(TopRead::NoNodes),
        "the cluster reports no nodes, so there is no capacity to show"
    );
}

/// D.5-e: a report is the screen `render` prints.
#[test]
fn a_report_is_the_screen() {
    let r = report(&all_measured());
    let read = TopRead::Report {
        report: Box::new(r.clone()),
    };
    assert_eq!(screen(&read).unwrap(), render(&r));
}
