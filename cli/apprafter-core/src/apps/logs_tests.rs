// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1064 round 2's launch-decision tests: [`logs_launch_plan`] over one exact
//! registration — the shared argv, verbatim, and every typed refusal — with no cluster, no
//! child and no clock (pure, every OS).

use serde_json::{json, Value};

use super::{logs_launch_plan, AppLogs, LogsEnd, NoLogsRead};

/// One synced registration with two workloads.
fn pair() -> Value {
    json!({
        "metadata": {"name": "pair-prod"},
        "spec": {"project": "acme", "destination": {"namespace": "pair-ns"}},
        "status": {"resources": [
            {"group": "apprafter.io", "kind": "Application", "name": "web", "namespace": "pair-ns"},
            {"group": "apprafter.io", "kind": "Application", "name": "api", "namespace": "pair-ns"}
        ]}
    })
}

/// The registration's fields the plan reads, built to order: destination namespace and
/// workload names (and whether the resources exist at all).
fn registration(destination: Option<&str>, workloads: &[&str]) -> Value {
    let resources: Vec<Value> = workloads
        .iter()
        .map(|w| {
            json!({
                "group": "apprafter.io",
                "kind": "Application",
                "name": w,
                "namespace": destination.unwrap_or_default(),
            })
        })
        .collect();
    let mut spec = json!({});
    if let Some(ns) = destination {
        spec["destination"] = json!({"namespace": ns});
    }
    json!({
        "metadata": {"name": "demo-prod"},
        "spec": spec,
        "status": {"resources": resources},
    })
}

/// The shared argv is passed through verbatim — follow, tail and container in the shared
/// builder's order, `--prefix` and the per-workload cap in selector mode.
#[test]
fn the_plan_passes_the_shared_argv_through_verbatim() {
    let app = registration(Some("demo-prod-ns"), &["web"]);
    let launch = logs_launch_plan(&app, Some("web"), None, true, 50, Some("sidecar"))
        .expect("a valid single-workload read");
    assert_eq!(launch.namespace, "demo-prod-ns");
    assert_eq!(launch.workloads, ["web"]);
    assert_eq!(
        launch.args,
        [
            "logs",
            "-l",
            "app.kubernetes.io/name=web",
            "-n",
            "demo-prod-ns",
            "-f",
            "--tail=50",
            "-c",
            "sidecar",
            "--prefix=true",
            "--max-log-requests=10",
        ]
    );
}

/// A bundle multiplexes: set-based selector over every workload, `--prefix`, and the cap
/// per WORKLOAD (two → 20).
#[test]
fn a_bundle_selects_every_workload_with_the_per_workload_cap() {
    let app = pair();
    let launch = logs_launch_plan(&app, None, None, false, -1, None).expect("a valid bundle");
    assert_eq!(launch.workloads, ["web", "api"]);
    assert_eq!(
        launch.args,
        [
            "logs",
            "-l",
            "app.kubernetes.io/name in (web,api)",
            "-n",
            "pair-ns",
            "--prefix=true",
            "--max-log-requests=20",
        ]
    );
}

/// A `--pod` overrides the selector: a positional pod, no prefix, no cap — and the
/// workload names are NOT argv, so they are not held to the name checks (the CLI's logs
/// streams the same way).
#[test]
fn a_pod_overrides_the_selector_and_the_unused_names_are_not_checked() {
    let unnameable = json!({
        "metadata": {"name": "demo-prod"},
        "spec": {"project": "acme", "destination": {"namespace": "demo-prod-ns"}},
        "status": {"resources": [
            {"group": "apprafter.io", "kind": "Application", "name": "Not_A_Name", "namespace": "demo-prod-ns"}
        ]}
    });
    let launch = logs_launch_plan(&unnameable, None, Some("pod-xyz"), false, 100, None)
        .expect("the pod overrides an unnameable bundle");
    assert_eq!(
        launch.args,
        ["logs", "pod-xyz", "-n", "demo-prod-ns", "--tail=100"]
    );
}

/// A raw-YAML registration (no AppRafter resources) falls back to the Argo object's own
/// resolved name as the selector value — the shared resolution's rule.
#[test]
fn a_raw_yaml_registration_selects_the_argo_name() {
    let app = json!({
        "metadata": {"name": "demo-prod"},
        "spec": {"project": "acme", "destination": {"namespace": "demo-prod-ns"}},
        "status": {"resources": []},
    });
    let launch = logs_launch_plan(&app, None, None, false, 0, None).expect("a valid raw app");
    assert_eq!(launch.workloads, ["demo-prod"]);
    assert_eq!(
        launch.args,
        [
            "logs",
            "-l",
            "app.kubernetes.io/name=demo-prod",
            "-n",
            "demo-prod-ns",
            "--tail=0",
            "--prefix=true",
            "--max-log-requests=10",
        ]
    );
}

/// Every typed refusal, each with the identity the checks blame.
#[test]
fn every_refusal_is_typed_with_the_identity_that_failed() {
    // No destination namespace at all.
    let app = json!({
        "metadata": {"name": "demo-prod"},
        "spec": {"project": "acme"},
        "status": {"resources": []},
    });
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::NoDestinationNamespace)
    );
    // An EMPTY destination namespace with synced resources is the shared resolution's own
    // `Unplaceable` — its documented edge (the empty string is filtered back out of the
    // refs, so the workload has no placement).
    let app = registration(Some(""), &["web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::Unplaceable { name: "web".into() })
    );
    // An EMPTY destination namespace on a raw-YAML registration DOES pass the shared
    // resolution (the fallback names no placement) — and is caught by the namespace
    // check: `kubectl -n ""` would fall through to the kubeconfig's default namespace.
    let app = registration(Some(""), &[]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::InvalidIdentity {
            name: None,
            namespace: Some(String::new()),
        })
    );
    // A namespace that cannot be a DNS label.
    let app = registration(Some("Bad_Ns"), &["web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::InvalidIdentity {
            name: None,
            namespace: Some("Bad_Ns".into()),
        })
    );
    // A workload name that cannot be a selector value.
    let app = registration(Some("demo-prod-ns"), &["Web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::InvalidIdentity {
            name: Some("Web".into()),
            namespace: None,
        })
    );
    // A `--pod` that cannot be a pod name.
    let app = registration(Some("demo-prod-ns"), &["web"]);
    assert_eq!(
        logs_launch_plan(&app, None, Some("Pod_X"), false, -1, None),
        Err(NoLogsRead::InvalidIdentity {
            name: Some("Pod_X".into()),
            namespace: None,
        })
    );
    // A container that cannot be a container name.
    let app = registration(Some("demo-prod-ns"), &["web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, Some("side car")),
        Err(NoLogsRead::InvalidIdentity {
            name: Some("side car".into()),
            namespace: None,
        })
    );
    // The shared resolution's own arms, unmoved: an unknown `--workload`, an unplaceable
    // workload (a namespace-less entry beside an empty destination), and the empty
    // namespace decided BEFORE any workload resolution.
    let app = registration(Some("demo-prod-ns"), &["web"]);
    assert_eq!(
        logs_launch_plan(&app, Some("api"), None, false, -1, None),
        Err(NoLogsRead::UnknownWorkload {
            asked: "api".into(),
            available: vec!["web".into()],
        })
    );
    let app = registration(None, &["web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::NoDestinationNamespace)
    );
    let app = registration(Some("Bad_Ns"), &["Web"]);
    assert_eq!(
        logs_launch_plan(&app, None, None, false, -1, None),
        Err(NoLogsRead::InvalidIdentity {
            name: None,
            namespace: Some("Bad_Ns".into()),
        })
    );
}

/// The outcome serialises under its tags, camelCase fields — what a Desktop command
/// returns and its UI keys on.
#[test]
fn the_outcome_serialises_under_its_tags() {
    let refused = serde_json::to_value(AppLogs::Refused {
        why: NoLogsRead::Missing,
    })
    .unwrap();
    assert_eq!(refused["logs"], "refused");
    assert_eq!(refused["why"]["why"], "missing");
    let why = logs_launch_plan(
        &registration(Some(""), &["web"]),
        None,
        None,
        false,
        -1,
        None,
    )
    .unwrap_err();
    assert_eq!(
        serde_json::to_value(AppLogs::Refused { why }).unwrap(),
        json!({"logs":"refused","why":{"why":"unplaceable","name":"web"}})
    );
    let stopped = serde_json::to_value(AppLogs::Ran {
        namespace: "ns".into(),
        workloads: vec!["web".into()],
        end: LogsEnd::Stopped {
            counts: super::LogsCounts {
                stdout_events: 1,
                stderr_events: 0,
                stdout_bytes: 4,
                stderr_bytes: 0,
            },
        },
    })
    .unwrap();
    assert_eq!(stopped["logs"], "ran");
    assert_eq!(stopped["end"]["end"], "stopped");
    assert_eq!(stopped["end"]["counts"]["stdoutEvents"], 1);
    let exited = serde_json::to_value(LogsEnd::Exited {
        exit: Some(7),
        counts: super::LogsCounts {
            stdout_events: 0,
            stderr_events: 0,
            stdout_bytes: 0,
            stderr_bytes: 0,
        },
    })
    .unwrap();
    assert_eq!(exited["end"], "exited");
    assert_eq!(exited["exit"], 7);
}
