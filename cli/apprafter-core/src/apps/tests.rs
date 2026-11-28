// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.6's parity fixtures: the registrations `app list` shows, asserted as the typed facts
//! both clients render — one projection, one fold, one read. Every fact here has a
//! counterpart wording test at the CLI surface (`commands::app`'s table cells) and, from
//! the next child on, the Desktop's list: the fixtures are shared on purpose, so a change
//! that moves a fact must move its three renderings in one commit or fail here first.
//!
//! Offline by construction: the cluster is [`FakeKube`], the argv it answers are the
//! constants above, and nothing here spawns, reads the environment or touches a store.

use serde_json::{json, Value};

use super::*;
use crate::error::CoreError;
use crate::kube::{FakeKube, FakeReply};

/// A managed registration in AppProject `apps`, repo `https://github.com/acme/shop`,
/// destination namespace `namespace`, one AppRafter workload per `healths` entry (each
/// carrying that health code), the environment label when given, `Synced`. The
/// registration's own `status.health.status` is a word no fold can produce
/// (`REGISTRATION-LEVEL`), so every assertion about a bundle's verdict proves it came from
/// the WORKLOADS rather than coincidentally agreeing with what Argo CD reported for the
/// registration as a whole.
fn managed(env: Option<&str>, namespace: &str, healths: &[&str]) -> Value {
    let resources: Vec<Value> = healths
        .iter()
        .enumerate()
        .map(|(i, h)| {
            json!({
                "group": "apprafter.io",
                "kind": "Application",
                "name": format!("w{i}"),
                "namespace": namespace,
                "health": { "status": h }
            })
        })
        .collect();
    let mut labels = json!({ "apprafter.io/managed-by": "apprafter" });
    if let Some(env) = env {
        labels["apprafter.io/environment"] = json!(env);
    }
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": "shop-prod", "namespace": "argocd", "labels": labels },
        "spec": {
            "project": "apps",
            "source": { "repoURL": "https://github.com/acme/shop" },
            "destination": { "namespace": namespace }
        },
        "status": {
            "sync": { "status": "Synced" },
            "health": { "status": "REGISTRATION-LEVEL" },
            "resources": resources
        }
    })
}

/// A registration that is not apprafter-managed (`--all-managed` territory): no managed-by
/// label, no AppRafter workload — a raw YAML app's registration, whose only health verdict
/// is its own.
fn raw(name: &str, project: Option<&str>) -> Value {
    let mut app = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": name, "namespace": "argocd" },
        "spec": { "source": { "repoURL": "https://charts.example.com/stable" } },
        "status": { "health": { "status": "Progressing" } }
    });
    if let Some(project) = project {
        app["spec"]["project"] = json!(project);
    }
    app
}

#[test]
fn a_row_carries_its_facts_and_nothing_else() {
    // Whole-struct equality, so a fact added to the projection fails here until its
    // renderers exist: this type is the next Desktop IPC slice's surface, and a field that
    // rides along unseen is how raw JSON leaks onto it.
    let items = [managed(Some("prod"), "shop", &["Healthy"])];
    assert_eq!(
        row(&items[0]),
        AppListRow {
            name: Some("shop-prod".into()),
            env: Some("prod".into()),
            destination_namespace: Some("shop".into()),
            workloads: Some(1),
            repo: Some("github.com/acme/shop".into()),
            sync: Some("Synced".into()),
            health: Health::Bundle {
                fold: BundleHealth {
                    worst: "Healthy".into(),
                    worst_count: 1,
                    total: 1,
                    pinned: 0,
                }
            },
        }
    );
}

#[test]
fn env_facts_prefer_the_label_then_status_then_nothing() {
    // ADR 0044 (1.83j PART 2): the ENV column resolves label → status → nothing, and the
    // CLI words nothing as `(base)`. Here the third case is None, not a word.
    let labelled = json!({
        "metadata": { "labels": { "apprafter.io/environment": "dev" } },
        "status": { "environment": "prod" }
    });
    assert_eq!(deployment_environment(&labelled).as_deref(), Some("dev"));
    let from_status = json!({ "status": { "environment": "prod" } });
    assert_eq!(
        deployment_environment(&from_status).as_deref(),
        Some("prod")
    );
    let base_only = json!({ "metadata": { "name": "x" } });
    assert_eq!(deployment_environment(&base_only), None);
    assert_eq!(row(&base_only).env, None);
}

#[test]
fn workload_facts_count_only_apprafter_applications() {
    // An app-of-apps child is an `argoproj.io` Application, and a Namespace or a
    // ServiceProvider is not a workload at all. The group alone is the discriminator —
    // `is_apprafter_workload`, the same predicate the roll-up joins by.
    let app = json!({
        "metadata": { "name": "x" },
        "status": { "resources": [
            { "group": "", "kind": "Namespace", "name": "shop" },
            { "group": "apprafter.io", "kind": "Application", "name": "ours", "namespace": "shop" },
            { "group": "argoproj.io", "kind": "Application", "name": "theirs" },
            { "group": "apprafter.io", "kind": "ServiceProvider", "name": "pg" }
        ]}
    });
    assert_eq!(workload_count(&app), Some(1));
    assert_eq!(row(&app).workloads, Some(1));
}

#[test]
fn workload_facts_are_unmeasured_until_the_first_sync_not_zero() {
    // `status.resources` is absent until Argo CD has synced once: None, which the CLI
    // renders as the em-dash — `0` would read as "broken" for an application that is
    // merely new. An EMPTY array, which Argo CD writes after a sync that applied nothing,
    // IS measured: Some(0).
    let unsynced = json!({"metadata": {"name": "fresh"},
                     "spec": {"source": {"repoURL": "https://x/y"}}});
    assert_eq!(workload_count(&unsynced), None);
    let synced_empty = json!({
        "metadata": { "name": "fresh" },
        "status": { "resources": [] }
    });
    assert_eq!(workload_count(&synced_empty), Some(0));
    // …and the fold still has no workload to speak for, so the verdict falls back.
    assert_eq!(
        row(&synced_empty).health,
        Health::Registration { status: None }
    );
}

#[test]
fn repo_facts_strip_the_scheme_and_keep_other_scheme_spellings() {
    // DELIBERATELY not normalise_git_url: that REWRITES ssh:// to https://, which is right
    // on the write path and a lie here — `--all-managed` surfaces registrations this CLI
    // never wrote, and showing an ssh remote as https tells the reader their Argo CD
    // clones over a protocol it does not. The SCHEME survives; the login does not.
    assert_eq!(
        display_repo_url("https://github.com/acme/shop"),
        "github.com/acme/shop"
    );
    assert_eq!(
        display_repo_url("http://github.com/acme/shop"),
        "github.com/acme/shop"
    );
    assert_eq!(
        display_repo_url("ssh://git@github.com/acme/x"),
        "ssh://github.com/acme/x"
    );
}

#[test]
fn repo_facts_drop_the_userinfo_under_any_scheme() {
    // The credential boundary this projection owns: a repoURL that embedded a login in its
    // authority — `user` or `user:password` — used to reach the terminal and the row
    // whole. It does not any more: the userinfo is dropped WHOLE under every spelling, so
    // nothing half of a login is printed or carried; the host, the protocol and the path
    // survive.
    assert_eq!(
        display_repo_url("https://user:sekret@host.example/repo"),
        "host.example/repo"
    );
    assert_eq!(
        display_repo_url("https://user@host.example/repo"),
        "host.example/repo"
    );
    assert_eq!(
        display_repo_url("ssh://user:sekret@host.example/repo"),
        "ssh://host.example/repo"
    );
    // The scp form: no scheme, `host:path`, its `@` in front of the authority — the
    // everyday spelling stays recognisable minus the login.
    assert_eq!(
        display_repo_url("git@github.com:acme/x.git"),
        "github.com:acme/x.git"
    );
    assert_eq!(
        display_repo_url("git@host:group@v1/repo"),
        "host:group@v1/repo"
    );
    assert_eq!(
        display_repo_url("//user:test-value@host/repo"),
        "//host/repo"
    );
    // An `@` in the PATH is not a login: it stays.
    assert_eq!(
        display_repo_url("https://host.example/repo@v1"),
        "host.example/repo@v1"
    );
}

#[test]
fn repo_facts_cut_the_query_and_the_fragment_off() {
    // A credential can hide where nobody looks for one: `?token=…` and `#…` are cut off
    // before the authority is even found, so an `@` or `:` inside them cannot confuse the
    // cut either.
    assert_eq!(
        display_repo_url("https://host.example/repo?token=sekret"),
        "host.example/repo"
    );
    assert_eq!(
        display_repo_url("https://host.example/repo#frag"),
        "host.example/repo"
    );
    assert_eq!(
        display_repo_url("https://user:sekret@host.example/x?token=a@b#f"),
        "host.example/x"
    );
    // …and the everyday forms without one are untouched by the cut.
    assert_eq!(
        display_repo_url("github.com/acme/shop"),
        "github.com/acme/shop"
    );
}

#[test]
fn health_folds_the_worst_by_the_charts_ordering_not_by_count() {
    // gitops-engine's healthOrder, which component_argocd.cue's "SECOND-healthiest" note
    // is keyed to: Healthy < Suspended < Progressing < Missing < Degraded < Unknown. The
    // MINORITY status leads whenever it is the worse one — "2/3 fine" is not the sentence
    // a reader needs. Deliberately no `Suspended` in here: the pin is the next test's
    // subject, and duplicating it would make both flip on one defect.
    let fold = |healths: &[&str]| row(&managed(None, "shop", healths)).health;
    let Health::Bundle { fold: f } = fold(&["Degraded", "Missing", "Missing"]) else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total, f.pinned),
        ("Degraded", 1, 3, 0)
    );
    let Health::Bundle { fold: f } = fold(&["Missing", "Progressing", "Progressing"]) else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total),
        ("Missing", 1, 3)
    );
    let Health::Bundle { fold: f } = fold(&["Progressing", "Healthy"]) else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total),
        ("Progressing", 1, 2)
    );
}

#[test]
fn health_sorts_an_unrecognised_status_worst_not_healthiest() {
    // gitops-engine's own IsWorse leaves a code it cannot find at index 0 — the HEALTHIEST
    // slot — so an unheard-of status would vanish behind the majority word. This fold puts
    // it last instead, so the reader is told a workload is in a state no client can name.
    // Including against Degraded, the worst code that is recognised.
    let fold = |healths: &[&str]| row(&managed(None, "shop", healths)).health;
    for healths in [&["Healthy", "Quiesced"][..], &["Degraded", "Quiesced"][..]] {
        let Health::Bundle { fold: f } = fold(healths) else {
            panic!("a bundle with workloads folds, never falls back");
        };
        assert_eq!(f.worst, "Quiesced", "healths {healths:?}");
        assert_eq!(f.worst_count, 1);
        assert_eq!(f.total, 2);
    }
}

#[test]
fn health_counts_a_pin_a_sibling_would_otherwise_mask() {
    // component_argocd.cue — Suspended overrides Healthy and nothing else, so a
    // Progressing sibling hides the pin on the Argo tile. The fold must say it anyway;
    // `app list` is the only listing in the product where a pin shows up at all.
    let Health::Bundle { fold: f } =
        row(&managed(None, "shop", &["Suspended", "Progressing"])).health
    else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total, f.pinned),
        ("Progressing", 1, 2, 1)
    );
    // …and the pin count is there even when the worst IS the pin — the client decides
    // whether its cell needs to repeat it.
    let Health::Bundle { fold: f } = row(&managed(None, "shop", &["Suspended", "Healthy"])).health
    else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total, f.pinned),
        ("Suspended", 1, 2, 1)
    );
}

#[test]
fn health_calls_an_unchecked_workload_unknown_and_keeps_the_denominator() {
    // An entry Argo CD has recorded but not yet health-checked carries no `health` key. It
    // is still a tracked workload, so the fold must not drop it (that would misreport the
    // denominator) — `Unknown` is what every client of this fold calls an absent health.
    let Health::Bundle { fold: f } = row(&managed(None, "shop", &["Healthy", "Unknown"])).health
    else {
        panic!("a bundle with workloads folds, never falls back");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total),
        ("Unknown", 1, 2)
    );
}

#[test]
fn health_ignores_non_workload_resources() {
    // A Degraded Namespace or an app-of-apps child is not a workload of this bundle and
    // must not colour its verdict — the same GROUP discriminator the count uses.
    let app = json!({
        "metadata": { "name": "shop" },
        "status": {
            "health": { "status": "REGISTRATION-LEVEL" },
            "resources": [
                { "group": "", "kind": "Namespace", "name": "shop",
                  "health": { "status": "Degraded" } },
                { "group": "argoproj.io", "kind": "Application", "name": "theirs",
                  "health": { "status": "Missing" } },
                { "group": "apprafter.io", "kind": "Application", "name": "ours",
                  "namespace": "shop", "health": { "status": "Healthy" } }
            ]
        }
    });
    let r = row(&app);
    assert_eq!(r.workloads, Some(1));
    let Health::Bundle { fold: f } = r.health else {
        panic!("the one tracked workload folds");
    };
    assert_eq!(
        (f.worst.as_str(), f.worst_count, f.total),
        ("Healthy", 1, 1)
    );
}

#[test]
fn an_unsynced_or_raw_registration_falls_back_to_its_own_verdict() {
    // Before the first sync, and for a raw-YAML app surfaced by --all-managed, there is no
    // AppRafter workload to fold: the verdict is the registration's own
    // `status.health.status`, or nothing when Argo CD has not health-checked it at all.
    // `workload_health_cell`'s None was never "Unknown" — the word is each client's.
    assert_eq!(
        row(&raw("stray", Some("apps"))).health,
        Health::Registration {
            status: Some("Progressing".into())
        }
    );
    let unchecked = json!({
        "metadata": { "name": "x" },
        "spec": { "source": { "repoURL": "https://x/y" } }
    });
    assert_eq!(
        row(&unchecked).health,
        Health::Registration { status: None }
    );
}

#[test]
fn the_filter_is_an_allow_list_on_an_exact_project_match() {
    // INVARIANT: without all_projects an Application whose `spec.project` is absent is
    // DROPPED, not kept — an unparseable CR cannot leak into a project-scoped listing.
    let apps_shop = managed(None, "shop", &["Healthy"]);
    let web_blog = json!({
        "metadata": { "name": "blog" },
        "spec": { "project": "web" }
    });
    let no_project = json!({ "metadata": { "name": "stray" } });
    let items = [apps_shop, web_blog, no_project];

    let kept: Vec<String> = filter(&items, "apps", false)
        .into_iter()
        .filter_map(|a| string_at(a, "/metadata/name"))
        .collect();
    assert_eq!(kept, ["shop-prod"]);

    let all: Vec<String> = filter(&items, "apps", true)
        .into_iter()
        .filter_map(|a| string_at(a, "/metadata/name"))
        .collect();
    assert_eq!(all, ["shop-prod", "blog", "stray"]);

    // Nothing matches, or nothing was listed: rows is empty, and that is Ok — an empty
    // answer is not a failed read.
    assert!(rows(&items, "nomatch", false).is_empty());
    assert!(rows(&[], "apps", false).is_empty());
}

#[test]
fn rows_keep_the_cluster_list_order() {
    // Nothing sorts: the table lists the registrations the way the cluster answered, so a
    // re-ordering on the server is visible instead of hidden by an alphabetical lie.
    let mut first = managed(Some("prod"), "shop", &["Healthy"]);
    first["metadata"]["name"] = json!("zulu");
    let second = json!({
        "metadata": { "name": "alpha" },
        "spec": { "project": "apps" }
    });
    let rows = rows(&[first, second], "apps", true);
    let names: Vec<Option<String>> = rows.into_iter().map(|r| r.name).collect();
    assert_eq!(names, [Some("zulu".into()), Some("alpha".into())]);
}

#[test]
fn read_with_reads_the_scoped_managed_list_and_projects_the_rows() {
    let items = vec![
        managed(Some("prod"), "shop", &["Healthy"]),
        raw("stray", Some("apps")), // in project, but its verdict is its own
    ];
    let argv = REGISTRATIONS_MANAGED.args();
    assert_eq!(
        argv,
        [
            "get",
            "application.argoproj.io",
            "-l",
            "apprafter.io/managed-by=apprafter",
            "-n",
            "argocd",
            "-o",
            "json"
        ]
    );
    let kube = FakeKube::new().on_list(
        &REGISTRATIONS_MANAGED,
        FakeReply::Out(serde_json::to_string(&json!({ "items": items })).unwrap()),
    );
    let rows = read_with(&kube, "apps", false, false, &CancellationToken::new()).expect("the read");
    let names: Vec<Option<String>> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(names, [Some("shop-prod".into()), Some("stray".into())]);
    assert_eq!(
        rows[0].health,
        Health::Bundle {
            fold: BundleHealth {
                worst: "Healthy".into(),
                worst_count: 1,
                total: 1,
                pinned: 0,
            }
        }
    );
    assert_eq!(
        rows[1].health,
        Health::Registration {
            status: Some("Progressing".into())
        }
    );
    kube.assert_all_answered();
}

#[test]
fn all_managed_reads_the_unfiltered_list() {
    // --all-managed: the label filter is gone from the argv, so the raw apps arrive. Only
    // the unfiltered list was asked for — the managed arm is not in the table, so a call
    // to it would land in `unanswered` and fail the case.
    let raw_app = raw("stray", Some("apps"));
    let kube = FakeKube::new().on_list(
        &REGISTRATIONS_ALL,
        FakeReply::Out(serde_json::to_string(&json!({ "items": [raw_app] })).unwrap()),
    );
    let rows = read_with(&kube, "apps", false, true, &CancellationToken::new()).expect("the read");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name.as_deref(), Some("stray"));
    assert_eq!(rows[0].workloads, None);
    kube.assert_all_answered();
}

#[test]
fn an_empty_list_is_ok_not_a_failure() {
    let kube = FakeKube::new().on_list(
        &REGISTRATIONS_MANAGED,
        FakeReply::Out(r#"{"items": []}"#.to_string()),
    );
    let rows = read_with(&kube, "apps", false, false, &CancellationToken::new())
        .expect("empty is not an error");
    assert!(rows.is_empty());
    kube.assert_all_answered();
}

#[test]
fn a_failed_read_is_the_reads_error_never_an_empty_list() {
    // B1's selector rule: a failed `list` is kubectl's own failure, classified — here a
    // 403 — so a client can word "the cluster refused" and never mistake it for "no apps".
    let kube = FakeKube::new().on_list(
        &REGISTRATIONS_MANAGED,
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): applications.argoproj.io is forbidden: \
                     User \"golden\" cannot list resource \"applications\""
                .to_string(),
        },
    );
    let err = read_with(&kube, "apps", false, false, &CancellationToken::new())
        .expect_err("a failed read");
    // B2: the failure is the CLI's own `CliError::Kubectl`, passed through whole — every
    // line that quotes it stays byte for byte, and a client classifies it via
    // [`kube::kube_error_kind`].
    let CoreError::Cli(cli_core::CliError::Kubectl { stderr, exit, .. }) = &err else {
        panic!("a kubectl failure, not {err:?}")
    };
    assert_eq!(*exit, Some(1));
    assert!(
        stderr.contains("cannot list resource"),
        "the stderr is kubectl's own: {stderr}"
    );
}

// -------------------------------------------------------------------------------------------
// WI-1055 — `app status` registration addressing. The decision table the CLI's
// `status_render_plan_tests` pinned, now pinned at the shared surface itself: one
// projection, one fold, and the namespace rules it leans on. Offline by construction —
// `Value` fixtures only, no cluster, no kubectl.
// -------------------------------------------------------------------------------------------

/// A workload reference with a known namespace.
fn ref_in(name: &str, namespace: &str) -> CrRef {
    CrRef {
        namespace: Some(namespace.to_string()),
        name: name.to_string(),
    }
}

/// A registration whose `status.resources[]` deploys the named AppRafter workloads, each
/// optionally carrying its own namespace entry (`None` = no `namespace` key on the entry,
/// which must fall back to the registration's `spec.destination.namespace`).
fn registration_with(namespace: &str, workloads: &[(&str, Option<&str>)]) -> Value {
    let resources: Vec<Value> = workloads
        .iter()
        .map(|(name, ns)| {
            let mut entry = json!({
                "group": "apprafter.io",
                "kind": "Application",
                "name": name,
            });
            if let Some(ns) = ns {
                entry["namespace"] = json!(ns);
            }
            entry
        })
        .collect();
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": "shop", "namespace": "argocd" },
        "spec": { "destination": { "namespace": namespace } },
        "status": { "resources": resources }
    })
}

#[test]
fn a_registration_with_no_synced_workload_is_no_workloads_even_with_a_selector() {
    // Before the first sync `status.resources[]` is empty, and that is NOT "this
    // registration deploys nothing" — it is "nothing is known yet". A selector must
    // not narrow it into the narrower and wronger "there is no workload `api`".
    assert_eq!(status_render_plan(&[], None), StatusPlan::NoWorkloads);
    assert_eq!(
        status_render_plan(&[], Some("api")),
        StatusPlan::NoWorkloads
    );
}

#[test]
fn a_single_workload_renders_detail_without_a_selector() {
    assert_eq!(
        status_render_plan(&[ref_in("solo", "shop")], None),
        StatusPlan::Detail(ref_in("solo", "shop"))
    );
}

#[test]
fn a_bundle_renders_one_summary_not_n_blocks() {
    let bundle = [ref_in("api", "shop"), ref_in("web", "shop")];
    assert_eq!(
        status_render_plan(&bundle, None),
        StatusPlan::Summary(bundle.to_vec())
    );
}

#[test]
fn a_selector_picks_the_named_workload() {
    let bundle = [ref_in("api", "shop"), ref_in("web", "shop")];
    assert_eq!(
        status_render_plan(&bundle, Some("web")),
        StatusPlan::Detail(ref_in("web", "shop"))
    );
}

#[test]
fn a_missing_selector_names_what_exists_instead() {
    let plan = status_render_plan(&[ref_in("api", "shop")], Some("nope"));
    assert_eq!(
        plan,
        StatusPlan::UnknownWorkload {
            asked: "nope".to_string(),
            available: vec!["api".to_string()],
        }
    );
}

#[test]
fn a_selector_is_validated_even_at_one_workload() {
    // Naming the one workload is fine; naming a different one is NOT silently
    // accepted, or a typo would render another application's block — at N=1 the
    // registration name and the workload name are usually the same string.
    assert_eq!(
        status_render_plan(&[ref_in("solo", "shop")], Some("solo")),
        StatusPlan::Detail(ref_in("solo", "shop"))
    );
    assert!(matches!(
        status_render_plan(&[ref_in("solo", "shop")], Some("other")),
        StatusPlan::UnknownWorkload { .. }
    ));
}

#[test]
fn namespace_fallback_and_unknown_namespace_reach_the_plan() {
    // An entry that names its own namespace keeps it; an entry without one falls back
    // to the registration's `spec.destination.namespace`; with neither the namespace
    // is UNKNOWN — the ref is still returned (dropping it would lose a workload).
    let reg = registration_with("shop", &[("own", Some("own-ns")), ("fallback", None)]);
    let refs = apprafter_app_refs(&reg);
    assert_eq!(
        refs,
        vec![ref_in("own", "own-ns"), ref_in("fallback", "shop")],
        "entry namespace wins, absent entry namespace falls back to the registration's"
    );

    // Fully unknown: no entry namespace and no destination namespace at all.
    let mut unplaceable = registration_with("shop", &[("web", None)]);
    unplaceable["spec"]["destination"]
        .as_object_mut()
        .expect("destination object")
        .remove("namespace");
    let unknown_ns = apprafter_app_refs(&unplaceable);
    assert_eq!(
        unknown_ns,
        vec![CrRef {
            namespace: None,
            name: "web".to_string()
        }],
        "unknown is None, never defaulted to `default` or the empty string"
    );

    // Naming an UNKNOWN-namespace workload IS a match: the name was found, only the
    // rendering is impossible. Deriving "matched" from "rendered" is what once made
    // `app status` answer `deploys no workload 'web'. It deploys: web.` and exit
    // non-zero on this state.
    let plan = status_render_plan(&unknown_ns, Some("web"));
    assert!(matches!(plan, StatusPlan::Detail(_)), "{plan:?}");
    assert!(plan_matched_selector(&plan), "{plan:?}");
}

#[test]
fn multi_env_where_only_one_registration_matches_is_not_an_error() {
    // ADR 0062: `--workload web` against dev (deploys `api`) and prod (deploys `web`).
    // dev's plan is per-registration `UnknownWorkload` — not fatal; prod's `Detail`
    // answers the selector. ONE match suffices: the whole command exits zero, and only
    // a selector that matched NOWHERE is the caller's error.
    let dev = registration_with("shop-dev", &[("api", None)]);
    let prod = registration_with("shop-prod", &[("web", None)]);
    let plans = [&dev, &prod]
        .iter()
        .map(|app| status_render_plan(&apprafter_app_refs(app), Some("web")))
        .collect::<Vec<_>>();
    assert!(
        matches!(plans[0], StatusPlan::UnknownWorkload { .. }),
        "{plans:?}"
    );
    assert!(matches!(plans[1], StatusPlan::Detail(_)), "{plans:?}");
    assert!(any_matched_selector(&plans), "{plans:?}");

    // The other two aggregate shapes: matched nowhere (the caller's error), and the
    // vacuous no-registration case (an empty application cannot match either).
    let nowhere = [
        status_render_plan(&[ref_in("api", "shop")], Some("nope")),
        status_render_plan(&[ref_in("web", "shop")], Some("nope")),
    ];
    assert!(!any_matched_selector(&nowhere));
    assert!(!any_matched_selector(&[]));
}

#[test]
fn deployed_workload_names_dedup_across_environments_and_sort() {
    // The same bundle deployed to two environments names each workload twice; the
    // candidate list behind the not-found message is each name ONCE, sorted — stable
    // regardless of the order the registrations arrived in.
    let dev = registration_with("shop-dev", &[("web", None), ("api", None)]);
    let prod = registration_with("shop-prod", &[("web", None)]);
    assert_eq!(
        deployed_workload_names(&[dev.clone(), prod.clone()]),
        vec!["api".to_string(), "web".to_string()]
    );
    // Order of the input is irrelevant to the output.
    assert_eq!(
        deployed_workload_names(&[prod, dev]),
        vec!["api".to_string(), "web".to_string()]
    );
    // Unsynced registrations contribute nothing, and the empty application is empty —
    // which the caller's message words as "not synced yet", never as an empty list.
    assert!(deployed_workload_names(&[]).is_empty());
}
