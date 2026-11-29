// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1069 round 1's resolution tests: [`open_with`] and its pure
//! [`resolve_open_target`] half over one exact registration — the scoped selector and
//! namespace, the CLI's refusal ORDER, the unhealthy acknowledgment rechecked against a
//! fresh read, and the override / candidate / empty Service and port cases — with no
//! cluster, no child, no port probe and no clock. Offline by construction:
//! [`FakeKube`] only, every OS, and the outcome asserted as actual serde JSON.

use serde_json::{json, Value};

use super::{
    open_with, resolve_open_target, AppOpen, ForwardEnd, NoOpenRead, OpenReady, OpenResolution,
    ServiceInfo, UnhealthyAck, ARGOCD_NAMESPACE,
};
use crate::cancel::CancellationToken;
use crate::error::CoreError;
use crate::kube::{
    kube_error_kind, FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeList, KubeScope,
};

/// A managed registration in AppProject `apps`, logical application `shop`, sync/health
/// as given, destination namespace as given, one AppRafter workload per `workloads`
/// entry — each placed in the destination namespace, which is what a non-empty
/// destination always resolves to.
fn managed(
    name: &str,
    dest: Option<&str>,
    sync: Option<&str>,
    health: Option<&str>,
    workloads: &[&str],
) -> Value {
    let mut labels = json!({ "apprafter.io/managed-by": "apprafter" });
    labels["apprafter.io/application"] = json!("shop");
    let mut spec = json!({ "project": "apps" });
    if let Some(dest) = dest {
        spec["destination"] = json!({ "namespace": dest });
    }
    let mut status = json!({});
    if let Some(sync) = sync {
        status["sync"] = json!({ "status": sync });
    }
    if let Some(health) = health {
        status["health"] = json!({ "status": health });
    }
    status["resources"] = Value::Array(
        workloads
            .iter()
            .map(|w| {
                json!({
                    "group": "apprafter.io",
                    "kind": "Application",
                    "name": w,
                    "namespace": dest.unwrap_or_default(),
                })
            })
            .collect(),
    );
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": name, "namespace": "argocd", "labels": labels },
        "spec": spec,
        "status": status,
    })
}

/// The healthy single-workload registration every happy path starts from.
fn shop() -> Value {
    managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Healthy"),
        &["web"],
    )
}

/// The exact-object GET [`open_with`] must make: `get <resource> <name> -n argocd`.
fn named_get(name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

fn named_get_argv(name: &str) -> Vec<String> {
    [
        "get",
        "application.argoproj.io",
        name,
        "-n",
        "argocd",
        "-o",
        "json",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// The Service list the resolution must make, as the argv it records: built through
/// [`KubeList::args`], so the assertion proves the read's own selector and scope — the
/// INNER workload's label value, the registration's OWN destination namespace.
fn services_list_argv(selector: &'static str, namespace: &str) -> Vec<String> {
    KubeList {
        resource: "services",
        selector,
        scope: KubeScope::Namespace(namespace),
    }
    .args()
}

/// One Service item with one port.
fn service(name: &str, port: u16) -> Value {
    json!({
        "metadata": { "name": name },
        "spec": { "ports": [ { "port": port, "name": "http" } ] }
    })
}

fn answered(kube: &FakeKube) -> AppOpen {
    open_with(
        kube,
        "shop-prod",
        None,
        None,
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read")
}

fn resolved(kube: &FakeKube) -> super::OpenResolution {
    match answered(kube) {
        AppOpen::Resolved { resolution } => resolution,
        other => panic!("expected a resolution, got {other:?}"),
    }
}

/// The happy path: the exact GET, then ONE Service list scoped by the INNER workload's
/// label in the registration's OWN destination namespace — never the parent's name, never
/// a guessed `svc/<registration>`, and no other read of any kind.
#[test]
fn the_resolution_lists_services_by_the_inner_name_in_the_destination_namespace() {
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [service("landing-web", 80)] })).unwrap(),
            ),
        );
    let got = resolved(&kube);
    assert_eq!(got.namespace, "shop-ns");
    assert_eq!(got.workload, "web");
    assert_eq!(
        got.service,
        ServiceInfo {
            name: "landing-web".into(),
            ports: vec![80],
        }
    );
    assert_eq!(got.container_port, 80);
    assert_eq!(got.sync.as_deref(), Some("Synced"));
    assert_eq!(got.health.as_deref(), Some("Healthy"));
    // Exactly two reads, in order — and the selector value is the INNER name ("web"),
    // never the Argo CD parent ("shop-prod"), never the logical application ("shop"),
    // never a hyphen inference.
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
        ]
    );
    kube.assert_all_answered();
}

/// A legacy registration (pre-2.9 `app add`: managed, no logical application label)
/// resolves exactly the same — open addresses the INNER workload's label, not the
/// application label.
#[test]
fn a_legacy_registration_without_an_application_label_resolves_the_same() {
    let mut app = shop();
    app["metadata"]["labels"]
        .as_object_mut()
        .unwrap()
        .remove("apprafter.io/application");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&app).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [service("landing-web", 80)] })).unwrap(),
            ),
        );
    assert_eq!(resolved(&kube).workload, "web");
    kube.assert_all_answered();
}

/// Every no-match is [`NoOpenRead::Missing`] and reads NOTHING else: an absent object, an
/// unmanaged lookalike, one outside the requested AppProject, and an object that answers
/// a different name than the one asked.
#[test]
fn an_absent_unmanaged_out_of_project_or_renamed_object_is_missing_and_reads_nothing_else() {
    let cases: [(String, Value); 4] = [
        (
            "absent".into(),
            json!({ "items": [] }), // unused; the GET itself fails 404 below
        ),
        ("unmanaged".into(), {
            let mut app = shop();
            app["metadata"]["labels"]
                .as_object_mut()
                .unwrap()
                .remove("apprafter.io/managed-by");
            app
        }),
        ("out-of-project".into(), {
            let mut app = shop();
            app["spec"]["project"] = json!("other");
            app
        }),
        ("renamed".into(), {
            let mut app = shop();
            app["metadata"]["name"] = json!("shop-prod2");
            app
        }),
    ];
    for (case, app) in cases {
        let kube = if case == "absent" {
            FakeKube::new().on_get(
                &named_get("shop-prod"),
                FakeReply::Fail {
                    exit: 1,
                    stderr: "Error from server (NotFound): applications.argoproj.io \
                             \"shop-prod\" not found"
                        .into(),
                },
            )
        } else {
            FakeKube::new().on_get(
                &named_get("shop-prod"),
                FakeReply::Out(serde_json::to_string(&app).unwrap()),
            )
        };
        assert_eq!(
            answered(&kube),
            AppOpen::Refused {
                why: NoOpenRead::Missing
            },
            "case {case}"
        );
        // Only the GET ran: no Service list, no fallback, no lookalike dug out.
        assert_eq!(
            kube.calls(),
            vec![named_get_argv("shop-prod")],
            "case {case}"
        );
        kube.assert_all_answered();
    }
}

/// The refusal ORDER is the CLI's: destination namespace, then the health gate, then the
/// workload. Each pair below qualifies for two refusals; the first arm wins.
#[test]
fn the_refusal_order_is_namespace_then_health_then_workload() {
    // Missing destination namespace beats an unhealthy gate AND an unknown workload.
    let app = managed(
        "shop-prod",
        None,
        Some("Synced"),
        Some("Degraded"),
        &["web"],
    );
    let got = resolve_open_target(&app, Some("api"), None);
    assert_eq!(
        got,
        Err(NoOpenRead::NoDestinationNamespace),
        "namespace beats health and workload"
    );
    // An unhealthy gate beats the workload chooser (N>1, no pick).
    let app = managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Progressing"),
        &["web", "api"],
    );
    assert_eq!(
        resolve_open_target(&app, None, None),
        Err(NoOpenRead::Unhealthy {
            sync: Some("Synced".into()),
            health: Some("Progressing".into()),
        }),
        "health beats the workload chooser"
    );
    // A healthy registration reaches the workload decision: the chooser at N>1 ...
    let app = managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Healthy"),
        &["web", "api"],
    );
    assert_eq!(
        resolve_open_target(&app, None, None),
        Err(NoOpenRead::ChooseWorkload {
            available: vec!["web".into(), "api".into()],
        }),
    );
    // ... and `--workload` is validated even at N=1, where a typo is invisible.
    let app = managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Healthy"),
        &["web"],
    );
    assert_eq!(
        resolve_open_target(&app, Some("api"), None),
        Err(NoOpenRead::UnknownWorkload {
            asked: "api".into(),
            available: vec!["web".into()],
        }),
    );
}

/// A bundle without a pick is a CHOOSER, and no Service list is issued for it: the only
/// cluster read is the exact GET. The candidates are Argo CD's own order.
#[test]
fn an_unnarrowed_bundle_refuses_to_choose_and_lists_no_services() {
    let app = managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Healthy"),
        &["web", "api"],
    );
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&app).unwrap()),
    );
    assert_eq!(
        answered(&kube),
        AppOpen::Refused {
            why: NoOpenRead::ChooseWorkload {
                available: vec!["web".into(), "api".into()],
            }
        }
    );
    assert_eq!(kube.calls(), vec![named_get_argv("shop-prod")]);
    kube.assert_all_answered();
}

/// A raw-YAML / unsynced registration (Argo CD tracks no AppRafter workload) refuses
/// [`NoOpenRead::NoWorkloads`]: the open resolution has no raw-YAML fallback — there is
/// no inner Application CR to take a Service label value from.
#[test]
fn a_registration_tracking_no_apprafter_workload_refuses_no_workloads() {
    for (case, app) in [
        (
            "raw yaml",
            managed(
                "shop-prod",
                Some("shop-ns"),
                Some("Synced"),
                Some("Healthy"),
                &[],
            ),
        ),
        (
            "never synced",
            json!({
                "metadata": { "name": "shop-prod", "labels": { "apprafter.io/managed-by": "apprafter" } },
                "spec": { "project": "apps", "destination": { "namespace": "shop-ns" } },
                "status": { "sync": { "status": "Synced" }, "health": { "status": "Healthy" } },
            }),
        ),
    ] {
        assert_eq!(
            resolve_open_target(&app, None, None),
            Err(NoOpenRead::NoWorkloads),
            "case {case}"
        );
    }
}

/// The unhealthy gate: the observed facts come back typed (absent Argo CD verdicts as
/// `null`, never the word `Unknown`), and an [`UnhealthyAck`] is RECHECKED against the
/// state a FRESH read of the registration reports — an acknowledgment of a state the
/// cluster no longer reports is refused again with the fresh facts.
#[test]
fn an_unhealthy_acknowledgment_is_rechecked_against_the_fresh_facts() {
    let progressing = || {
        managed(
            "shop-prod",
            Some("shop-ns"),
            Some("Synced"),
            Some("Progressing"),
            &["web"],
        )
    };
    let services = FakeReply::Out(
        serde_json::to_string(&json!({ "items": [service("landing-web", 80)] })).unwrap(),
    );
    // Without an acknowledgment: refused with exactly the observed pair.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&progressing()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            services.clone(),
        );
    assert_eq!(
        answered(&kube),
        AppOpen::Refused {
            why: NoOpenRead::Unhealthy {
                sync: Some("Synced".into()),
                health: Some("Progressing".into()),
            }
        }
    );
    // The acknowledgment (what the operator was shown) on a FRESH read of the SAME state:
    // honoured, and the resolution keeps the acknowledged, not-Healthy verdict as a fact.
    let ack = UnhealthyAck {
        sync: Some("Synced".into()),
        health: Some("Progressing".into()),
    };
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&progressing()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            services.clone(),
        );
    let got = open_with(
        &kube,
        "shop-prod",
        None,
        None,
        Some(&ack),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    assert_eq!(
        got,
        AppOpen::Resolved {
            resolution: super::OpenResolution {
                namespace: "shop-ns".into(),
                workload: "web".into(),
                service: ServiceInfo {
                    name: "landing-web".into(),
                    ports: vec![80],
                },
                container_port: 80,
                sync: Some("Synced".into()),
                health: Some("Progressing".into()),
            }
        }
    );
    kube.assert_all_answered();
    // The state MOVED between what was shown and the fresh read: the stale ack is NOT
    // honoured — refused again, carrying the FRESH facts (Degraded now, not Progressing).
    let degraded = managed(
        "shop-prod",
        Some("shop-ns"),
        Some("Synced"),
        Some("Degraded"),
        &["web"],
    );
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&degraded).unwrap()),
    );
    assert_eq!(
        open_with(
            &kube,
            "shop-prod",
            None,
            None,
            Some(&ack),
            "apps",
            false,
            &CancellationToken::new(),
        )
        .expect("the read"),
        AppOpen::Refused {
            why: NoOpenRead::Unhealthy {
                sync: Some("Synced".into()),
                health: Some("Degraded".into()),
            }
        }
    );
    kube.assert_all_answered();
    // The ack is exact: a `sync` the registration does not report does not cover it.
    let wrong_sync = UnhealthyAck {
        sync: None,
        health: Some("Progressing".into()),
    };
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&progressing()).unwrap()),
    );
    assert_eq!(
        open_with(
            &kube,
            "shop-prod",
            None,
            None,
            Some(&wrong_sync),
            "apps",
            false,
            &CancellationToken::new(),
        )
        .expect("the read"),
        AppOpen::Refused {
            why: NoOpenRead::Unhealthy {
                sync: Some("Synced".into()),
                health: Some("Progressing".into()),
            }
        }
    );
    kube.assert_all_answered();
}

/// Absent Argo CD verdicts are facts (`null`), not the word `Unknown` — and an ack of
/// exactly that absent pair covers them. A registration the fresh read finds Healthy
/// takes no acknowledgment at all.
#[test]
fn absent_verdicts_are_null_facts_and_a_healthy_registration_takes_no_ack() {
    let unjudged = managed("shop-prod", Some("shop-ns"), None, None, &["web"]);
    assert_eq!(
        resolve_open_target(&unjudged, None, None),
        Err(NoOpenRead::Unhealthy {
            sync: None,
            health: None,
        })
    );
    let ack = UnhealthyAck {
        sync: None,
        health: None,
    };
    assert_eq!(
        resolve_open_target(&unjudged, None, Some(&ack)),
        Ok(super::OpenTarget {
            namespace: "shop-ns".into(),
            workload: "web".into(),
            sync: None,
            health: None,
        })
    );
    // Healthy passes alone; the ack (even a mismatched one) is never demanded.
    let healthy = shop();
    assert_eq!(
        resolve_open_target(&healthy, None, None),
        Ok(super::OpenTarget {
            namespace: "shop-ns".into(),
            workload: "web".into(),
            sync: Some("Synced".into()),
            health: Some("Healthy".into()),
        })
    );
}

/// The honest identity guards: an EMPTY destination namespace (kubectl would fall through
/// to the kubeconfig's default), a namespace that cannot be a DNS label, and an inner
/// name that cannot be a label value — each refused BEFORE the Service list, so no argv
/// and no cluster read is ever built past them.
#[test]
fn invalid_identities_are_refused_before_any_service_list() {
    for (case, dest, workload, workloads, want) in [
        (
            "empty destination",
            Some(""),
            None,
            &["web"] as &[&str],
            NoOpenRead::InvalidIdentity {
                name: None,
                namespace: Some(String::new()),
            },
        ),
        (
            "namespace not a dns label",
            Some("Bad_Ns"),
            None,
            &["web"],
            NoOpenRead::InvalidIdentity {
                name: None,
                namespace: Some("Bad_Ns".into()),
            },
        ),
        (
            // The name the CLUSTER answered fails the check: the resources entry is
            // "Web", it is the bundle's sole workload, and a label value it could never
            // have been stamped with is refused before any list is scoped by it.
            "inner name not a label value",
            Some("shop-ns"),
            None,
            &["Web"],
            NoOpenRead::InvalidIdentity {
                name: Some("Web".into()),
                namespace: None,
            },
        ),
    ] {
        let health = if dest == Some("") {
            // The namespace is decided BEFORE the gate: even a degraded registration
            // answers with the namespace refusal.
            "Degraded"
        } else {
            "Healthy"
        };
        let app = managed("shop-prod", dest, Some("Synced"), Some(health), workloads);
        let kube = FakeKube::new().on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&app).unwrap()),
        );
        assert_eq!(
            open_with(
                &kube,
                "shop-prod",
                workload,
                None,
                None,
                "apps",
                false,
                &CancellationToken::new(),
            )
            .expect("the read"),
            AppOpen::Refused { why: want },
            "case {case}"
        );
        // Only the GET ran — the list is never issued past the check.
        assert_eq!(
            kube.calls(),
            vec![named_get_argv("shop-prod")],
            "case {case}"
        );
        kube.assert_all_answered();
    }
}

/// The Service arms: zero matches, several matches (candidates in cluster order), a
/// Service with no ports, and the shared parse rule (a nameless item is skipped — a
/// Service that cannot be named has nothing to forward).
#[test]
fn zero_ambiguous_and_portless_services_are_three_different_refusals() {
    // Zero matches.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [] })).unwrap()),
        );
    assert_eq!(
        answered(&kube),
        AppOpen::Refused {
            why: NoOpenRead::NoServiceMatch
        }
    );
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
        ]
    );
    kube.assert_all_answered();
    // Several matches: every candidate, in the order the cluster listed them.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(
                serde_json::to_string(&json!({
                    "items": [service("first", 80), service("second", 3000)]
                }))
                .unwrap(),
            ),
        );
    assert_eq!(
        answered(&kube),
        AppOpen::Refused {
            why: NoOpenRead::AmbiguousService {
                candidates: vec![
                    ServiceInfo {
                        name: "first".into(),
                        ports: vec![80],
                    },
                    ServiceInfo {
                        name: "second".into(),
                        ports: vec![3000],
                    },
                ]
            }
        }
    );
    kube.assert_all_answered();
    // A Service that declares no ports and no override: nothing to target.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [ {
                    "metadata": { "name": "headless" },
                    "spec": { "ports": [] },
                } ] }))
                .unwrap(),
            ),
        );
    assert_eq!(
        answered(&kube),
        AppOpen::Refused {
            why: NoOpenRead::NoServicePort {
                service: "headless".into(),
            }
        }
    );
    kube.assert_all_answered();
    // The parse rule is the shared one: a nameless item is skipped, and the one named
    // Service resolves — never a second interpretation of what the cluster answered.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                { "spec": { "ports": [ { "port": 80 } ] } },
                service("landing-web", 80),
            ] }))
                .unwrap(),
            ),
        );
    assert_eq!(resolved(&kube).service.name, "landing-web");
    kube.assert_all_answered();
}

/// The remote port: the operator's override wins over declared ports and needs no ports
/// at all; without one, the Service's FIRST declared port is the target.
#[test]
fn the_port_override_wins_and_the_first_declared_port_is_the_default() {
    let services = |ports: Value| {
        FakeReply::Out(
            serde_json::to_string(&json!({ "items": [ {
                "metadata": { "name": "landing-web" },
                "spec": { "ports": ports },
            } ] }))
            .unwrap(),
        )
    };
    let with_services = |reply: FakeReply| {
        FakeKube::new()
            .on_get(
                &named_get("shop-prod"),
                FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
            )
            .on(
                services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
                reply,
            )
    };
    // Override over declared ports.
    let kube = with_services(services(json!([{ "port": 80 }, { "port": 443 }])));
    let got = open_with(
        &kube,
        "shop-prod",
        None,
        Some(9090),
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    assert_eq!(
        got,
        AppOpen::Resolved {
            resolution: super::OpenResolution {
                namespace: "shop-ns".into(),
                workload: "web".into(),
                service: ServiceInfo {
                    name: "landing-web".into(),
                    ports: vec![80, 443],
                },
                container_port: 9090,
                sync: Some("Synced".into()),
                health: Some("Healthy".into()),
            }
        }
    );
    kube.assert_all_answered();
    // No override: the first declared port.
    let kube = with_services(services(json!([{ "port": 8080 }, { "port": 9090 }])));
    assert_eq!(resolved(&kube).container_port, 8080);
    kube.assert_all_answered();
    // An override onto a portless (headless) Service is exactly how one is forwarded.
    let kube = with_services(FakeReply::Out(
        serde_json::to_string(&json!({ "items": [ {
            "metadata": { "name": "headless" },
            "spec": { "ports": [] },
        } ] }))
        .unwrap(),
    ));
    let got = open_with(
        &kube,
        "shop-prod",
        None,
        Some(9090),
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    assert_eq!(
        got,
        AppOpen::Resolved {
            resolution: super::OpenResolution {
                namespace: "shop-ns".into(),
                workload: "web".into(),
                service: ServiceInfo {
                    name: "headless".into(),
                    ports: vec![],
                },
                container_port: 9090,
                sync: Some("Synced".into()),
                health: Some("Healthy".into()),
            }
        }
    );
    kube.assert_all_answered();
}

/// A cancelled or refused read is the read's own `Err` — never a typed refusal: a cancel
/// before the GET, and a 403 on the Service list.
#[test]
fn a_cancelled_or_refused_read_is_an_error_never_a_refusal() {
    // The cancel lands before the GET: `Cancelled`, not `Missing`.
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let out = open_with(&kube, "shop-prod", None, None, None, "apps", false, &cancel);
    assert!(matches!(out, Err(CoreError::Cancelled)), "{out:?}");
    // A refused Service list: the classified cluster error, never `NoServiceMatch`.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&shop()).unwrap()),
        )
        .on(
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): services is forbidden".into(),
            },
        );
    let out = open_with(
        &kube,
        "shop-prod",
        None,
        None,
        None,
        "apps",
        false,
        &CancellationToken::new(),
    );
    let Err(e) = out else {
        panic!("the refused list is the read's error, got {out:?}")
    };
    assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden), "{e}");
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            services_list_argv("app.kubernetes.io/name=web", "shop-ns"),
        ]
    );
}

/// The outcome serialises under its tags — what a Desktop command returns and its UI
/// keys on: `open: refused | resolved`, snake_case whys, camelCase fields, `null` for
/// absent Argo CD verdicts, and the ambiguous candidates as typed Service facts.
#[test]
fn the_outcome_serialises_under_its_tags() {
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::Missing,
        })
        .unwrap(),
        json!({ "open": "refused", "why": { "why": "missing" } })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::Unhealthy {
                sync: None,
                health: Some("Degraded".into()),
            },
        })
        .unwrap(),
        json!({
            "open": "refused",
            "why": { "why": "unhealthy", "sync": null, "health": "Degraded" },
        })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::ChooseWorkload {
                available: vec!["web".into(), "api".into()],
            },
        })
        .unwrap(),
        json!({
            "open": "refused",
            "why": { "why": "choose_workload", "available": ["web", "api"] },
        })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::AmbiguousService {
                candidates: vec![ServiceInfo {
                    name: "first".into(),
                    ports: vec![80],
                }],
            },
        })
        .unwrap(),
        json!({
            "open": "refused",
            "why": {
                "why": "ambiguous_service",
                "candidates": [ { "name": "first", "ports": [80] } ],
            },
        })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::NoServicePort {
                service: "headless".into(),
            },
        })
        .unwrap(),
        json!({
            "open": "refused",
            "why": { "why": "no_service_port", "service": "headless" },
        })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Refused {
            why: NoOpenRead::InvalidIdentity {
                name: None,
                namespace: Some(String::new()),
            },
        })
        .unwrap(),
        json!({
            "open": "refused",
            "why": { "why": "invalid_identity", "name": null, "namespace": "" },
        })
    );
    assert_eq!(
        serde_json::to_value(AppOpen::Resolved {
            resolution: super::OpenResolution {
                namespace: "shop-ns".into(),
                workload: "web".into(),
                service: ServiceInfo {
                    name: "landing-web".into(),
                    ports: vec![80, 443],
                },
                container_port: 9090,
                sync: Some("Synced".into()),
                health: Some("Healthy".into()),
            },
        })
        .unwrap(),
        json!({
            "open": "resolved",
            "resolution": {
                "namespace": "shop-ns",
                "workload": "web",
                "service": { "name": "landing-web", "ports": [80, 443] },
                "containerPort": 9090,
                "sync": "Synced",
                "health": "Healthy",
            },
        })
    );
    // The acknowledgment is part of the surface too: the exact facts it binds.
    assert_eq!(
        serde_json::to_value(UnhealthyAck {
            sync: Some("Synced".into()),
            health: Some("Progressing".into()),
        })
        .unwrap(),
        json!({ "sync": "Synced", "health": "Progressing" })
    );
}

/// The round-2 wire shapes under their tags: the `Forwarded` arm with each forward end —
/// the child's own exit split by readiness, the cancel's stop, the early failure, the
/// exhausted bound — and the once-only ready fact, `camelCase` fields throughout.
#[test]
fn the_forwarded_outcome_serialises_under_its_tags() {
    let counts = super::LogsCounts {
        stdout_events: 3,
        stderr_events: 1,
        stdout_bytes: 96,
        stderr_bytes: 41,
    };
    let resolution = || OpenResolution {
        namespace: "shop-ns".into(),
        workload: "web".into(),
        service: ServiceInfo {
            name: "landing-web".into(),
            ports: vec![18080],
        },
        container_port: 18080,
        sync: Some("Synced".into()),
        health: Some("Healthy".into()),
    };
    let forwarded = |end| {
        serde_json::to_value(AppOpen::Forwarded {
            resolution: resolution(),
            local_port: 18080,
            end,
        })
        .unwrap()
    };
    // The arm and the pinned loopback port; the resolution's shape is pinned by the
    // resolved-shape test above.
    let shape = forwarded(ForwardEnd::Exited {
        exit: Some(0),
        counts: counts.clone(),
    });
    assert_eq!(shape["open"], "forwarded");
    assert_eq!(shape["localPort"], 18080);
    assert_eq!(shape["resolution"]["workload"], "web");
    // The child's own end after readiness: its exit code is the value it is.
    assert_eq!(
        shape["end"],
        json!({ "end": "exited", "exit": 0, "counts": {
            "stdoutEvents": 3, "stderrEvents": 1, "stdoutBytes": 96, "stderrBytes": 41,
        }})
    );
    // A signal-ended own exit is a null code, never a made-up one.
    assert_eq!(
        forwarded(ForwardEnd::Exited {
            exit: None,
            counts: counts.clone(),
        })["end"]["exit"],
        json!(null)
    );
    // The cancel's stop, and the early failure before any readiness.
    assert_eq!(
        forwarded(ForwardEnd::Stopped {
            counts: counts.clone(),
        })["end"]["end"],
        "stopped"
    );
    assert_eq!(
        forwarded(ForwardEnd::Failed {
            exit: Some(1),
            counts: counts.clone(),
        })["end"],
        json!({ "end": "failed", "exit": 1, "counts": {
            "stdoutEvents": 3, "stderrEvents": 1, "stdoutBytes": 96, "stderrBytes": 41,
        }})
    );
    // The exhausted readiness bound.
    assert_eq!(
        forwarded(ForwardEnd::NotReady {
            counts: counts.clone(),
        })["end"]["end"],
        "not_ready"
    );
    // The ready fact: the numeric loopback port and the resolution's identities — no
    // URL anywhere on the wire.
    let ready = serde_json::to_value(OpenReady {
        local_port: 18080,
        namespace: "shop-ns".into(),
        service: "landing-web".into(),
        workload: "web".into(),
        container_port: 18080,
    })
    .unwrap();
    assert_eq!(
        ready,
        json!({
            "localPort": 18080,
            "namespace": "shop-ns",
            "service": "landing-web",
            "workload": "web",
            "containerPort": 18080,
        })
    );
}
