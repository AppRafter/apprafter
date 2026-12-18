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
            // The registration's OWN verdict, off the same object — the fixture writes
            // `REGISTRATION-LEVEL`, a word no fold can produce, so this row proves the
            // parent's verdict rides BESIDE the children's roll-up, never merged into it.
            argo_health: Some("REGISTRATION-LEVEL".into()),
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
fn registration_fixture(namespace: &str, workloads: &[(&str, Option<&str>)]) -> Value {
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
    let reg = registration_fixture("shop", &[("own", Some("own-ns")), ("fallback", None)]);
    let refs = apprafter_app_refs(&reg);
    assert_eq!(
        refs,
        vec![ref_in("own", "own-ns"), ref_in("fallback", "shop")],
        "entry namespace wins, absent entry namespace falls back to the registration's"
    );

    // Fully unknown: no entry namespace and no destination namespace at all.
    let mut unplaceable = registration_fixture("shop", &[("web", None)]);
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
    let dev = registration_fixture("shop-dev", &[("api", None)]);
    let prod = registration_fixture("shop-prod", &[("web", None)]);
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
    let dev = registration_fixture("shop-dev", &[("web", None), ("api", None)]);
    let prod = registration_fixture("shop-prod", &[("web", None)]);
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

// -------------------------------------------------------------------------------------------
// WI-1056 — the selected registration's drill-in. The fixtures the acceptance names:
// multi-env hyphenated names, a legacy exact registration, a bad and a missing one,
// multi-workload names with their namespace identity, and pods that answer zero, denied
// and absent as three different facts. Cancellation propagates between and through the
// reads. Offline by construction: [`FakeKube`] only — no kubectl, no environment, no
// clock.
// -------------------------------------------------------------------------------------------

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

/// A managed registration with every drill-in fact under the test's control: the argocd
/// object name, the logical application label, the environment label, the destination
/// namespace and the workload entries (each optionally carrying its own namespace entry).
/// The sync/health fields ride along only so the row projection has its usual inputs.
fn drill_in_registration(
    name: &str,
    application: Option<&str>,
    env: Option<&str>,
    namespace: &str,
    workloads: &[(&str, Option<&str>)],
) -> Value {
    let mut labels = serde_json::Map::new();
    labels.insert("apprafter.io/managed-by".into(), json!("apprafter"));
    if let Some(a) = application {
        labels.insert("apprafter.io/application".into(), json!(a));
    }
    if let Some(e) = env {
        labels.insert("apprafter.io/environment".into(), json!(e));
    }
    let resources: Vec<Value> = workloads
        .iter()
        .map(|(n, ns)| {
            let mut entry = json!({
                "group": "apprafter.io",
                "kind": "Application",
                "name": n,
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
        "metadata": { "name": name, "namespace": "argocd", "labels": labels },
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

/// The exact-object read [`registration_with`] makes: `get <resource> <name> -n argocd`.
fn named_get(name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

/// The argv the exact-object read makes, for the calls assertions.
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

/// The pods list [`workload_pods_with`] makes for a workload in `namespace`.
fn pods_list<'a>(selector: &'a str, namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "pods",
        selector,
        scope: KubeScope::Namespace(namespace),
    }
}

/// The exact Services LIST a drill-in makes (WI-1160): the workload's own label
/// selector in its resolved namespace.
fn services_list<'a>(selector: &'a str, namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "services",
        selector,
        scope: KubeScope::Namespace(namespace),
    }
}

/// The exact ResourceClaims LIST a drill-in makes (WI-1160): the group-qualified
/// resource (bare `resourceclaim` collides with k8s 1.32+ DRA), namespace-wide —
/// the CLI's own addressing; the owner filter is client-side.
fn claims_list<'a>(namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "resourceclaim.apprafter.io",
        selector: "",
        scope: KubeScope::Namespace(namespace),
    }
}

/// The exact ReconcileTimedOut Events LIST a drill-in makes when claims exist
/// (WI-1160): the Events resource, namespace-wide (the CLI asks a field selector;
/// the seam narrows client-side in [`latest_reconcile_timeouts`]).
fn events_list<'a>(namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "events.events.k8s.io",
        selector: "",
        scope: KubeScope::Namespace(namespace),
    }
}

/// The bundle overview's first bulk read (WI-1161): every AppRafter CR in the workload
/// namespace, no selector.
fn overview_crs_list<'a>(namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "application.apprafter.io",
        selector: "",
        scope: KubeScope::Namespace(namespace),
    }
}

/// The bundle overview's second bulk read (WI-1161): every operator-rendered pod in the
/// namespace, bucketed per workload by the stamp.
fn overview_pods_list<'a>(namespace: &'a str) -> KubeList<'a> {
    KubeList {
        resource: "pods",
        selector: BUNDLE_POD_SELECTOR,
        scope: KubeScope::Namespace(namespace),
    }
}

/// An empty list answer: the read succeeded and matched nothing — a measured zero.
fn empty_items() -> FakeReply {
    FakeReply::Out(r#"{"items": []}"#.to_string())
}

#[test]
fn the_exact_named_registration_is_read_by_its_returned_name() {
    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(serde_json::to_string(&json!({ "items": [selected] })).unwrap()),
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.row.name.as_deref(), Some("shop-prod"));
    assert_eq!(status.application.as_deref(), Some("shop"));
    assert_eq!(status.row.env.as_deref(), Some("prod"));
    assert_eq!(
        status.workloads,
        vec![WorkloadRef {
            namespace: Some("shop".into()),
            name: "web".into()
        }]
    );
    // The selected registration is not its own sibling: the scope answered, and no OTHER
    // registration carries the label.
    assert_eq!(status.siblings, SiblingFacts::Listed { rows: Vec::new() });
    // Exactly the two reads, in order: the exact object, then the managed list. Nothing
    // derived the address by splitting "shop-prod" apart, and no second kind was read.
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    kube.assert_all_answered();
}

#[test]
fn a_hyphenated_name_is_never_split_to_find_the_environment_or_the_siblings() {
    // The selected name ends in "-prod" but its env label says "production", and the only
    // other registration of the application shares NO name prefix with it. A suffix split
    // would read the env as "prod" and match siblings by name prefix; neither happens:
    // the environment is the label's, the siblings are matched by the LABEL.
    let selected = drill_in_registration(
        "team-a-shop-prod",
        Some("shop"),
        Some("production"),
        "shop",
        &[("web", None)],
    );
    let sibling = drill_in_registration(
        "dev-cluster-shop",
        Some("shop"),
        Some("dev"),
        "shop-dev",
        &[("web", None)],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("team-a-shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [selected, sibling] })).unwrap(),
            ),
        );
    let out = registration_with(
        &kube,
        "team-a-shop-prod",
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.row.env.as_deref(), Some("production"));
    let SiblingFacts::Listed { rows } = &status.siblings else {
        panic!("the sibling scope answered: {:?}", status.siblings)
    };
    let names: Vec<Option<String>> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(names, [Some("dev-cluster-shop".into())]);
    assert_eq!(rows[0].env.as_deref(), Some("dev"));
    kube.assert_all_answered();
}

#[test]
fn a_legacy_unlabelled_registration_is_addressed_exactly_with_no_sibling_read() {
    // Pre-2.9: one Argo CD Application named exactly `<name>`, no application label. The
    // env is `status.environment`'s (label → status → nothing, the shared rule), the
    // siblings are EMPTY, and NO list call happens at all — exact only.
    let mut legacy = drill_in_registration("shop", None, None, "shop", &[("web", None)]);
    legacy["status"]["environment"] = json!("stage");
    let kube = FakeKube::new().on_get(
        &named_get("shop"),
        FakeReply::Out(serde_json::to_string(&legacy).unwrap()),
    );
    let out = registration_with(&kube, "shop", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.application, None);
    assert_eq!(status.row.env.as_deref(), Some("stage"));
    // No label → no ADDRESSABLE siblings: the typed no-scope answer, and no list call.
    assert_eq!(status.siblings, SiblingFacts::Unlabelled);
    assert_eq!(kube.calls(), vec![named_get_argv("shop")]);
    kube.assert_all_answered();
}

#[test]
fn a_missing_registration_is_typed_missing_and_no_sibling_is_selected_instead() {
    // NotFound on the exact object is `Missing` — Ok, typed — and the read STOPS: no
    // sibling list, no lookalike selection. A disappeared registration is reported as
    // gone, never silently replaced by another environment's.
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (NotFound): applications.argoproj.io \"shop-prod\" \
                     not found"
                .to_string(),
        },
    );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("missing is typed, not an error");
    assert!(matches!(out, NamedRegistration::Missing), "{out:?}");
    assert_eq!(kube.calls(), vec![named_get_argv("shop-prod")]);
    kube.assert_all_answered();
}

#[test]
fn an_answer_that_is_not_the_requested_object_reveals_no_facts_and_asks_for_nothing_else() {
    // The exact-object GET is asked for `shop-prod`; the cluster answers with a perfectly
    // formed MANAGED registration that names itself `shop-stage`. It is not what was
    // asked for, so NONE of its facts come out and NOTHING follows: Missing, and the
    // sibling list is never issued — a lookalike can never stand in for the selection,
    // and no unfiltered fallback goes digging for one.
    let lookalike = drill_in_registration(
        "shop-stage",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&lookalike).unwrap()),
    );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("a no-match is typed, not an error");
    assert!(matches!(out, NamedRegistration::Missing), "{out:?}");
    assert_eq!(kube.calls(), vec![named_get_argv("shop-prod")]);
    kube.assert_all_answered();
}

#[test]
fn an_unmanaged_answer_is_no_visible_registration_and_no_follow_up_happens() {
    // The object answers the requested name and sits in the visible project, but carries
    // no `apprafter.io/managed-by` label: it is not one of the registrations the visible
    // rows are scoped by, so no fact of it is revealed and no sibling list is issued.
    // (The row the reader clicked came from the managed list; an unmanaged object by the
    // same name is a lookalike, not the answer.)
    let mut unmanaged = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    unmanaged["metadata"]["labels"]
        .as_object_mut()
        .expect("labels object")
        .remove("apprafter.io/managed-by");
    let kube = FakeKube::new().on_get(
        &named_get("shop-prod"),
        FakeReply::Out(serde_json::to_string(&unmanaged).unwrap()),
    );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("a no-match is typed, not an error");
    assert!(matches!(out, NamedRegistration::Missing), "{out:?}");
    assert_eq!(kube.calls(), vec![named_get_argv("shop-prod")]);
    kube.assert_all_answered();
}

#[test]
fn a_registration_outside_the_visible_app_project_is_no_answer_until_the_scope_widens() {
    // Same object, two visibilities: under project `apps` (and all_projects off) a
    // registration of AppProject `web` is not a visible answer — Missing, no follow-up.
    // Under --all-projects visibility the SAME object IS the answer, facts and all.
    let mut stage = drill_in_registration(
        "shop-stage",
        Some("shop"),
        Some("stage"),
        "shop",
        &[("web", None)],
    );
    stage["spec"]["project"] = json!("web");
    let narrow = FakeKube::new().on_get(
        &named_get("shop-stage"),
        FakeReply::Out(serde_json::to_string(&stage).unwrap()),
    );
    let out = registration_with(
        &narrow,
        "shop-stage",
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("a no-match is typed, not an error");
    assert!(matches!(out, NamedRegistration::Missing), "{out:?}");
    assert_eq!(narrow.calls(), vec![named_get_argv("shop-stage")]);

    let wide = FakeKube::new()
        .on_get(
            &named_get("shop-stage"),
            FakeReply::Out(serde_json::to_string(&stage).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_with(&wide, "shop-stage", "apps", true, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("under the widened visibility it is the answer: {out:?}")
    };
    assert_eq!(status.row.name.as_deref(), Some("shop-stage"));
    assert_eq!(status.siblings, SiblingFacts::Listed { rows: Vec::new() });
    wide.assert_all_answered();
}

#[test]
fn a_blank_name_is_refused_before_the_cluster_is_asked_and_padding_is_canonicalised_off() {
    // Validated BEFORE the get: a blank name is no registration — Missing, and the fake
    // is NEVER asked (a zero-call read). Padding around a real name is canonicalised off,
    // so the get argv carries the trimmed name and the object it answers is compared to
    // the trimmed request.
    let kube = FakeKube::new();
    for blank in ["", "   ", "\t\n"] {
        let out = registration_with(&kube, blank, "apps", false, &CancellationToken::new())
            .expect("typed, not an error");
        assert!(
            matches!(out, NamedRegistration::Missing),
            "{blank:?}: {out:?}"
        );
    }
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());

    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let padded = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_with(
        &padded,
        "  shop-prod\t",
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the canonical name is the answer")
    };
    assert_eq!(status.row.name.as_deref(), Some("shop-prod"));
    assert_eq!(
        padded.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    padded.assert_all_answered();
}

#[test]
fn a_name_that_cannot_be_a_kubernetes_object_is_refused_before_the_get() {
    // Beyond blank: an uppercase letter, an inner space, a leading or trailing hyphen, a
    // double dot and an oversized segment are all non-DNS-subdomain identifiers. None of
    // them reaches kubectl: Missing, zero calls — the same reveal-no-facts refusal, so a
    // malformed identifier can never smuggle an argv past the read.
    let kube = FakeKube::new();
    let oversized = "a".repeat(64);
    for bad in [
        "Shop",
        "shop prod",
        "-shop",
        "shop-",
        "shop..prod",
        oversized.as_str(),
    ] {
        let out = registration_with(&kube, bad, "apps", false, &CancellationToken::new())
            .expect("typed, not an error");
        assert!(matches!(out, NamedRegistration::Missing), "{bad}: {out:?}");
    }
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn a_refused_sibling_list_keeps_the_primary_and_classifies_the_siblings_unavailable() {
    // The primary is valid; the sibling list is refused (403). The primary's facts stay
    // (Ok, not an error), and the siblings are typed UNAVAILABLE with the classified
    // kind — DISTINCT from a listed-but-empty scope, which says the scope was read and
    // has nothing else to show.
    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): applications.argoproj.io is \
                         forbidden: User \"golden\" cannot list resource \"applications\""
                    .to_string(),
            },
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the primary survives the sibling refusal");
    let NamedRegistration::Found { status } = out else {
        panic!("the primary is kept: {out:?}")
    };
    assert_eq!(status.row.name.as_deref(), Some("shop-prod"));
    assert_eq!(status.application.as_deref(), Some("shop"));
    assert_eq!(
        status.workloads,
        vec![WorkloadRef {
            namespace: Some("shop".into()),
            name: "web".into()
        }]
    );
    assert_eq!(
        status.siblings,
        SiblingFacts::Unavailable {
            reason: KubeErrorKind::Forbidden
        }
    );
    assert_ne!(
        status.siblings,
        SiblingFacts::Listed { rows: Vec::new() },
        "unavailable is not the empty scope"
    );
    // Both reads ran: the exact object, then the sibling list.
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    kube.assert_all_answered();
}

#[test]
fn siblings_keep_the_managed_and_project_scope_of_the_visible_rows() {
    // The sibling list is the SAME managed, project-scoped list the visible rows were
    // rendered from: another application's registration, an unlabelled (legacy) one and a
    // wrong-project one are all dropped; only the same application label stays, and the
    // selected registration is not its own sibling.
    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let in_env = drill_in_registration(
        "shop-dev",
        Some("shop"),
        Some("dev"),
        "shop-dev",
        &[("web", None)],
    );
    let other_app = drill_in_registration(
        "cms-prod",
        Some("cms"),
        Some("prod"),
        "cms",
        &[("web", None)],
    );
    let unlabelled = drill_in_registration("legacy-shop", None, Some("prod"), "shop", &[]);
    let mut wrong_project =
        drill_in_registration("shop-stage", Some("shop"), Some("stage"), "shop", &[]);
    wrong_project["spec"]["project"] = json!("web");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                selected, in_env, other_app, unlabelled, wrong_project,
            ] }))
                .unwrap(),
            ),
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SiblingFacts::Listed { rows } = &status.siblings else {
        panic!("the sibling scope answered: {:?}", status.siblings)
    };
    let names: Vec<Option<String>> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(names, [Some("shop-dev".into())]);
    kube.assert_all_answered();
}

#[test]
fn multi_workload_refs_keep_every_name_and_its_namespace_identity() {
    // ADR 0062: a bundle of N workloads. Each ref keeps its OWN namespace identity: the
    // entry's namespace when the entry names one, the registration's destination
    // namespace when it does not.
    let reg = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team")), ("api", None)],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&reg).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.workloads,
        vec![
            WorkloadRef {
                namespace: Some("team".into()),
                name: "web".into()
            },
            WorkloadRef {
                namespace: Some("shop".into()),
                name: "api".into()
            },
        ]
    );
    assert_eq!(
        status.siblings,
        SiblingFacts::Listed { rows: Vec::new() },
        "the labelled primary lists its scope; nothing else carries the label"
    );
    kube.assert_all_answered();
}

#[test]
fn no_repo_login_or_token_value_rides_the_status() {
    // The row projection is the only repo fact the status carries, and it is the
    // credential-free display form: the userinfo and the query (where a token hides) are
    // gone before anything is serialised. The whole wire is asserted, not just the field.
    let mut reg = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    reg["spec"]["source"]["repoURL"] = json!("https://user:sekret@github.com/acme/shop?token=tok");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&reg).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.row.repo.as_deref(), Some("github.com/acme/shop"));
    let wire = serde_json::to_string(&status).unwrap();
    assert!(!wire.contains("sekret"), "{wire}");
    assert!(!wire.contains("token"), "{wire}");
    assert!(!wire.contains("user:"), "{wire}");
    kube.assert_all_answered();
}

// --- the drill-in pod read -------------------------------------------------------------------

/// A running pod with one ready container that has restarted twice.
fn running_pod() -> Value {
    json!({
        "metadata": { "name": "web-7d9", "namespace": "team" },
        "spec": { "containers": [{ "name": "web" }] },
        "status": {
            "phase": "Running",
            "containerStatuses": [
                { "name": "web", "ready": true, "restartCount": 2 }
            ]
        }
    })
}

#[test]
fn the_selected_workload_pods_are_read_in_their_own_namespace_by_the_operator_selector() {
    let kube = FakeKube::new().on_list(
        &pods_list("app.kubernetes.io/name=web", "team"),
        FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
    );
    let workloads = vec![
        WorkloadRef {
            namespace: Some("team".into()),
            name: "web".into(),
        },
        WorkloadRef {
            namespace: Some("shop".into()),
            name: "api".into(),
        },
    ];
    let out = workload_pods_with(&kube, &workloads, Some("web"), &CancellationToken::new())
        .expect("the read");
    let WorkloadPods::Answered {
        facts: PodFacts::Listed { pods },
    } = out
    else {
        panic!("the pods answered")
    };
    assert_eq!(
        pods,
        vec![PodFact {
            name: Some("web-7d9".into()),
            phase: Some("Running".into()),
            ready: 1,
            containers: Some(1),
            restarts: 2,
            waiting: None,
            started_at: None,
            config_freshness: None,
        }]
    );
    // Exactly one read: the namespaced selector list, in the workload's OWN namespace
    // (entry namespace "team", not the registration's destination namespace).
    assert_eq!(
        kube.calls(),
        vec![pods_list("app.kubernetes.io/name=web", "team").args()]
    );
    kube.assert_all_answered();
}

#[test]
fn the_unique_workload_of_a_single_workload_bundle_is_picked_by_default() {
    let kube = FakeKube::new().on_list(
        &pods_list("app.kubernetes.io/name=web", "team"),
        FakeReply::Out(r#"{"items": []}"#.to_string()),
    );
    let workloads = vec![WorkloadRef {
        namespace: Some("team".into()),
        name: "web".into(),
    }];
    let out =
        workload_pods_with(&kube, &workloads, None, &CancellationToken::new()).expect("the read");
    let WorkloadPods::Answered {
        facts: PodFacts::Listed { pods },
    } = out
    else {
        panic!("the pods answered")
    };
    // ZERO pods is an answered empty fact — a fact, never an error and never a refusal.
    assert!(pods.is_empty(), "{pods:?}");
    kube.assert_all_answered();
}

#[test]
fn a_denied_pod_read_is_a_typed_refusal_that_keeps_the_callers_facts() {
    // A 403 is `Failed` with the classified kind — `Ok`, so the caller's registration
    // facts stay on screen; it is never an empty list (that would read "no pods") and
    // never this read's error.
    let kube = FakeKube::new().on_list(
        &pods_list("app.kubernetes.io/name=web", "team"),
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): pods is forbidden: User \"golden\" \
                     cannot list resource \"pods\" in the namespace \"team\""
                .to_string(),
        },
    );
    let workloads = vec![WorkloadRef {
        namespace: Some("team".into()),
        name: "web".into(),
    }];
    let out = workload_pods_with(&kube, &workloads, None, &CancellationToken::new())
        .expect("a refusal is a typed fact");
    assert_eq!(
        out,
        WorkloadPods::Answered {
            facts: PodFacts::Failed {
                reason: KubeErrorKind::Forbidden
            }
        }
    );
    kube.assert_all_answered();
}

#[test]
fn an_absent_namespace_is_object_not_found_its_own_fact() {
    // The pods' namespace is not there: kubectl's NotFound on a LIST is a genuine
    // failure (B1's selector rule — never an empty list), classified
    // `object_not_found`. Distinct from zero pods AND from a refusal.
    let kube = FakeKube::new().on_list(
        &pods_list("app.kubernetes.io/name=web", "team"),
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (NotFound): namespaces \"team\" not found".to_string(),
        },
    );
    let workloads = vec![WorkloadRef {
        namespace: Some("team".into()),
        name: "web".into(),
    }];
    let out = workload_pods_with(&kube, &workloads, None, &CancellationToken::new())
        .expect("an absent namespace is a typed fact");
    assert_eq!(
        out,
        WorkloadPods::Answered {
            facts: PodFacts::Failed {
                reason: KubeErrorKind::ObjectNotFound
            }
        }
    );
    kube.assert_all_answered();
}

#[test]
fn a_bundle_without_a_pick_is_a_chooser_and_reads_nothing() {
    // Two workloads, no pick: NOT one workload's pods chosen arbitrarily — the typed
    // chooser answer, carrying what it could pick from, and NO call at all.
    let kube = FakeKube::new();
    let workloads = vec![
        WorkloadRef {
            namespace: Some("team".into()),
            name: "web".into(),
        },
        WorkloadRef {
            namespace: Some("shop".into()),
            name: "api".into(),
        },
    ];
    let out = workload_pods_with(&kube, &workloads, None, &CancellationToken::new())
        .expect("the chooser is an answer");
    assert_eq!(
        out,
        WorkloadPods::NotAsked {
            why: NoPodRead::ChooseWorkload {
                available: vec!["web".into(), "api".into()]
            }
        }
    );
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn an_unknown_pick_names_what_the_bundle_deploys_and_reads_nothing() {
    let kube = FakeKube::new();
    let workloads = vec![
        WorkloadRef {
            namespace: Some("team".into()),
            name: "web".into(),
        },
        WorkloadRef {
            namespace: Some("shop".into()),
            name: "api".into(),
        },
    ];
    let out = workload_pods_with(&kube, &workloads, Some("nope"), &CancellationToken::new())
        .expect("the answer");
    assert_eq!(
        out,
        WorkloadPods::NotAsked {
            why: NoPodRead::UnknownWorkload {
                asked: "nope".into(),
                available: vec!["web".into(), "api".into()],
            }
        }
    );
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn an_unknown_namespace_is_never_fetched() {
    // CrRef's documented None: no `-n` to read with, and a guessed namespace would read
    // another application's pods. Typed no-read, no call.
    let kube = FakeKube::new();
    let workloads = vec![WorkloadRef {
        namespace: None,
        name: "web".into(),
    }];
    let out =
        workload_pods_with(&kube, &workloads, None, &CancellationToken::new()).expect("the answer");
    assert_eq!(
        out,
        WorkloadPods::NotAsked {
            why: NoPodRead::NamespaceUnknown { name: "web".into() }
        }
    );
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn an_unsynced_bundle_has_no_workload_to_read() {
    // status.resources[] empty (or absent): nothing synced yet — the chooser's narrower
    // and wronger cousin is avoided, the same way StatusPlan avoids it.
    let kube = FakeKube::new();
    let out =
        workload_pods_with(&kube, &[], Some("web"), &CancellationToken::new()).expect("the answer");
    assert_eq!(
        out,
        WorkloadPods::NotAsked {
            why: NoPodRead::NotSynced
        }
    );
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn pod_facts_are_the_objects_verbatim_without_an_invented_status_or_age() {
    // The WI-1055 CLI fixture's shape, as a typed fact: phase Running, 0/1 ready,
    // CrashLoopBackOff verbatim, the restart counter carried — no health word invented,
    // no age computed (a fact has no clock).
    let crashlooping = json!({
        "metadata": { "name": "jobs-0", "namespace": "team" },
        "status": {
            "phase": "Running",
            "containerStatuses": [
                { "ready": false, "restartCount": 5,
                  "state": { "waiting": { "reason": "CrashLoopBackOff" } } }
            ]
        }
    });
    assert_eq!(
        pod_fact(&crashlooping),
        PodFact {
            name: Some("jobs-0".into()),
            phase: Some("Running".into()),
            ready: 0,
            containers: Some(1),
            restarts: 5,
            waiting: Some("CrashLoopBackOff".into()),
            started_at: None,
            config_freshness: None,
        }
    );
    // Not admitted yet: no container statuses — the denominator falls back to
    // spec.containers, the numerator is 0, and NOTHING is invented for the phase.
    let pending = json!({
        "metadata": { "name": "web-new" },
        "spec": { "containers": [{}, {}] },
        "status": { "phase": "Pending" }
    });
    assert_eq!(
        pod_fact(&pending),
        PodFact {
            name: Some("web-new".into()),
            phase: Some("Pending".into()),
            ready: 0,
            containers: Some(2),
            restarts: 0,
            waiting: None,
            started_at: None,
            config_freshness: None,
        }
    );
    // And the pinned 0/0 trap: containerStatuses PRESENT but EMPTY is not a denominator
    // either — the spec.containers count is, exactly as the CLI's cell computes it, so
    // this pod reads 0/2 and never 0/0.
    let statuses_empty = json!({
        "metadata": { "name": "empty-statuses" },
        "spec": { "containers": [{}, {}] },
        "status": { "phase": "Pending", "containerStatuses": [] }
    });
    assert_eq!(
        pod_fact(&statuses_empty),
        PodFact {
            name: Some("empty-statuses".into()),
            phase: Some("Pending".into()),
            ready: 0,
            containers: Some(2),
            restarts: 0,
            waiting: None,
            started_at: None,
            config_freshness: None,
        }
    );
    // Neither statuses nor spec: the denominator is None — unknown, never a made-up 1;
    // the phase is None — never an invented word.
    let bare = json!({ "metadata": { "name": "shapeless" } });
    assert_eq!(
        pod_fact(&bare),
        PodFact {
            name: Some("shapeless".into()),
            phase: None,
            ready: 0,
            containers: None,
            restarts: 0,
            waiting: None,
            started_at: None,
            config_freshness: None,
        }
    );
    // WI-1159: the pod's OWN start stamp rides verbatim — `status.startTime` when the
    // kubelet wrote one (the moment it resolved its env from Secrets)…
    let started = json!({
        "metadata": { "name": "web-7d9", "creationTimestamp": "2026-09-03T01:18:29Z" },
        "status": { "phase": "Running", "startTime": "2026-09-03T01:18:30Z",
                    "containerStatuses": [{ "ready": true, "restartCount": 0 }] }
    });
    assert_eq!(
        pod_fact(&started),
        PodFact {
            name: Some("web-7d9".into()),
            phase: Some("Running".into()),
            ready: 1,
            containers: Some(1),
            restarts: 0,
            waiting: None,
            started_at: Some("2026-09-03T01:18:30Z".into()),
            config_freshness: None,
        }
    );
    // …else the creation stamp, and a bare projection answers Unknown freshness: no
    // change stamp to compare against, and unknown never reads as stale.
    let created_only = json!({
        "metadata": { "name": "web-new", "creationTimestamp": "2026-09-03T01:18:29Z" },
        "status": { "phase": "Pending" }
    });
    assert_eq!(
        pod_fact(&created_only).started_at.as_deref(),
        Some("2026-09-03T01:18:29Z")
    );
    // The list projection keeps the cluster's order.
    let pods = pod_facts(&[running_pod(), pending]);
    assert_eq!(
        pods.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        [Some("web-7d9".into()), Some("web-new".into())]
    );
}

// --- the composed status read: primary + siblings + selected workload -------------------------

/// The workload's AppRafter `Application` CR (`application.apprafter.io`), carrying only
/// the operator's `status.phase` — deliberately nothing else a projection could leak.
fn inner_cr(phase: Option<&str>) -> Value {
    let mut cr = json!({
        "apiVersion": "apprafter.io/v1",
        "kind": "Application",
        "metadata": { "name": "web", "namespace": "team" },
        "status": {}
    });
    if let Some(phase) = phase {
        cr["status"]["phase"] = json!(phase);
    }
    cr
}

/// The exact inner-CR read of a drill-in.
fn cr_get<'a>(name: &'a str, namespace: &'a str) -> KubeGet<'a> {
    KubeGet {
        resource: "application.apprafter.io",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

fn cr_get_argv(name: &str, namespace: &str) -> Vec<String> {
    [
        "get",
        "application.apprafter.io",
        name,
        "-n",
        namespace,
        "-o",
        "json",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// A valid single-workload primary (`web` in `team`), the whole drill-in's base.
fn single_workload_primary() -> Value {
    drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    )
}

#[test]
fn the_composed_read_drills_into_the_selected_workload_cr_and_pods() {
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.row.name.as_deref(), Some("shop-prod"));
    assert_eq!(status.siblings, SiblingFacts::Listed { rows: Vec::new() });
    // An exact pick is the Detail plan (WI-1161): the overview answers NotRequested —
    // NO bulk namespace list ran, and the child reads are the only cluster reads beside
    // the primary and siblings.
    assert_eq!(status.bundle, Some(BundleSummary::NotRequested));
    assert_eq!(
        status.selected,
        SelectedWorkload::Read {
            detail: WorkloadDetail {
                workload: WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                },
                cr: CrFacts::Found {
                    phase: Some("Ready".into()),
                    pin: Some(ImagePin::NotPinned),
                    image: None,
                    diagnostics: Some(CrDiagnostics::default()),
                },
                pods: PodFacts::Listed {
                    pods: vec![PodFact {
                        config_freshness: Some(ConfigFreshness::Unknown),
                        ..pod_fact(&running_pod())
                    }]
                },
                services: Some(ServiceFacts::Listed {
                    services: Vec::new()
                }),
                claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                // The bare fixture CR binds no secrets: measured-none, not absence.
                secret_refs: Some(Vec::new()),
            }
        }
    );
    // All six reads, in order: the exact registration, the sibling scope, the exact inner
    // CR, the pods, the Services, the claims — one Kube, one cancellation.
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            REGISTRATIONS_MANAGED.args(),
            cr_get_argv("web", "team"),
            pods_list("app.kubernetes.io/name=web", "team").args(),
            services_list("app.kubernetes.io/name=web", "team").args(),
            claims_list("team").args(),
        ]
    );
    kube.assert_all_answered();
}

#[test]
fn the_unique_workload_is_picked_by_default_and_a_phase_absent_cr_is_found_with_none() {
    // No pick: the bundle's unique workload is the subject. The CR answers WITHOUT a
    // status.phase — found, phase absent, a fact and never an invented word.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(None)).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::Read {
            detail: WorkloadDetail {
                workload: WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                },
                cr: CrFacts::Found {
                    phase: None,
                    pin: Some(ImagePin::NotPinned),
                    image: None,
                    diagnostics: Some(CrDiagnostics::default()),
                },
                pods: PodFacts::Listed { pods: Vec::new() },
                services: Some(ServiceFacts::Listed {
                    services: Vec::new()
                }),
                claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                secret_refs: Some(Vec::new()),
            }
        }
    );
    // A single-workload bundle with no pick is the CLI's Detail plan (WI-1161): read
    // exactly, and the overview answers NotRequested — no bulk namespace lists ran.
    assert_eq!(status.bundle, Some(BundleSummary::NotRequested));
    // Six calls: the drill-in's own four reads, plus the WI-1160 Services and claims
    // lists — and no overview bulk list beside them (WI-1161).
    assert_eq!(kube.calls().len(), 6, "{:?}", kube.calls());
    kube.assert_all_answered();
}

#[test]
fn the_bundle_overview_runs_only_for_a_multi_workload_no_pick_ask() {
    // The CLI's Summary plan (WI-1161): no pick and MORE THAN ONE workload — exactly the
    // two namespace-scoped bulk reads answer the overview (between the sibling scope and
    // the child reads, which answer nothing here: a multi-workload bundle with no pick is
    // a chooser). A known detail — a pick, or a single workload read exactly — never
    // runs them: no redundant requests, no namespace-LIST permission demanded of a
    // detail read.
    let primary = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team")), ("worker", Some("team"))],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        // The overview's two bulk reads: a CR that names no fields (measured-absent
        // cells) and an honest empty pod list (a measured 0/0, never a denial).
        .on_list(
            &overview_crs_list("team"),
            FakeReply::Out(
                serde_json::to_string(&json!({ "items": [
                { "metadata": { "name": "web" }, "status": { "phase": "Ready" } },
            ] }))
                .unwrap(),
            ),
        )
        .on_list(&overview_pods_list("team"), empty_items());
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let BundleSummary::Read {
        namespace,
        crs,
        pods,
        rows,
    } = status
        .bundle
        .expect("the overview rode the whole-bundle ask")
    else {
        panic!("the Summary plan's overview is the Read arm")
    };
    assert_eq!(namespace, "team");
    assert_eq!(crs, SummaryListRead::Listed);
    assert_eq!(pods, SummaryListRead::Listed);
    assert_eq!(
        rows,
        vec![
            WorkloadSummaryRow {
                name: "web".into(),
                phase: Some("Ready".into()),
                image: None,
                pods: Some(WorkloadPodCounts { ready: 0, total: 0 }),
            },
            WorkloadSummaryRow {
                name: "worker".into(),
                phase: None,
                image: None,
                pods: Some(WorkloadPodCounts { ready: 0, total: 0 }),
            },
        ],
        "rows in ref order; a listed-nothing pod read is a measured zero"
    );
    // Exactly four reads: primary, siblings, the overview's two bulk lists — and no
    // child read (a chooser asks, never reads).
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            REGISTRATIONS_MANAGED.args(),
            overview_crs_list("team").args(),
            overview_pods_list("team").args(),
        ]
    );
    kube.assert_all_answered();
}

#[test]
fn a_picked_workload_on_a_multi_workload_bundle_reads_no_bulk_overview() {
    // The Detail plan again, on a MULTI-workload bundle: the exact pick descends into
    // its own CR and pods, the overview answers NotRequested, and NO namespace-wide
    // list was asked — the exact facts never demand list permissions.
    let primary = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team")), ("worker", Some("team"))],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.bundle, Some(BundleSummary::NotRequested));
    // Six calls: the exact drill-in's own four reads plus the WI-1160 Services and
    // claims lists — and still no overview bulk list beside them (WI-1161).
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            REGISTRATIONS_MANAGED.args(),
            cr_get_argv("web", "team"),
            pods_list("app.kubernetes.io/name=web", "team").args(),
            services_list("app.kubernetes.io/name=web", "team").args(),
            claims_list("team").args(),
        ],
        "no bulk namespace list beside the exact drill-in"
    );
    kube.assert_all_answered();
}

// --- WI-1120: the readback's revision and pin facts -----------------------------------------

/// The single-workload primary carrying the two revisions a status readback must keep
/// apart: `spec.source.targetRevision` (the request) and `status.sync.revision` (the
/// observation). `None` removes the field entirely — the pre-write shape.
fn revisions_primary(target: Option<&str>, synced: Option<&str>) -> Value {
    let mut primary = single_workload_primary();
    if let Some(target) = target {
        primary["spec"]["source"]["targetRevision"] = json!(target);
    }
    if let Some(synced) = synced {
        primary["status"]["sync"]["revision"] = json!(synced);
    }
    primary
}

/// The inner CR with a WI-1120 annotation map and an optional `status.image` — fields no
/// answer carried before this readback existed.
fn annotated_inner_cr(annotations: Value, image: Option<Value>) -> Value {
    let mut cr = inner_cr(Some("Ready"));
    cr["metadata"]["annotations"] = annotations;
    if let Some(image) = image {
        cr["status"]["image"] = image;
    }
    cr
}

/// The drill-in's child reads, answered: the primary and CR given, an empty sibling
/// scope, no pods, and the WI-1160 Services/claims lists measured-empty. (A
/// single-workload read is the Detail plan — the overview's bulk lists never run
/// here, WI-1161.)
fn drill_replies(primary: Value, cr: Value) -> FakeKube {
    FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&cr).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
}

#[test]
fn the_status_read_names_requested_and_synced_revisions_as_two_distinct_facts() {
    let kube = drill_replies(
        revisions_primary(Some("v1.2.3"), Some("abc123")),
        inner_cr(Some("Ready")),
    );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    // The request and the observation, verbatim and SEPARATE: neither field stands in
    // for the other.
    assert_eq!(status.target_revision.as_deref(), Some("v1.2.3"));
    assert_eq!(status.sync_revision.as_deref(), Some("abc123"));
    let wire = serde_json::to_value(&status).unwrap();
    assert_eq!(wire["targetRevision"], json!("v1.2.3"), "{wire}");
    assert_eq!(wire["syncRevision"], json!("abc123"), "{wire}");
    // No additional kubectl calls: both revisions rode the primary's ONE get — and the
    // drill-in's own child reads asked nothing more of the cluster (the Services and
    // claims lists of WI-1160 ride in `drill_replies` too; a single workload read
    // exactly — the overview is NotRequested, WI-1161).
    assert_eq!(kube.calls().len(), 6, "{:?}", kube.calls());
    kube.assert_all_answered();
}

#[test]
fn an_absent_revision_stays_absent_and_never_reads_as_the_other() {
    // Neither revision written — the shape a registration has before its first sync and
    // any explicit target: both facts absent, nothing invented, and an absent request is
    // never proof of a sync.
    let kube = drill_replies(revisions_primary(None, None), inner_cr(Some("Ready")));
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.target_revision, None);
    assert_eq!(status.sync_revision, None);
    // And the wire omits both keys, so an old consumer sees exactly the old bytes.
    let wire = serde_json::to_value(&status).unwrap();
    assert!(wire.get("targetRevision").is_none(), "{wire}");
    assert!(wire.get("syncRevision").is_none(), "{wire}");
    kube.assert_all_answered();
}

#[test]
fn the_cr_read_measures_the_pin_annotation_pinned_not_pinned_and_malformed() {
    // Pinned: the annotation's reference verbatim, nothing re-derived.
    let pinned = drill_replies(
        single_workload_primary(),
        annotated_inner_cr(
            json!({ "apprafter.io/image-pin": "ghcr.io/acme/web@sha256:1234" }),
            None,
        ),
    );
    let out = registration_status_with(
        &pinned,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    assert_eq!(
        detail.cr,
        CrFacts::Found {
            phase: Some("Ready".into()),
            pin: Some(ImagePin::Pinned {
                reference: "ghcr.io/acme/web@sha256:1234".into(),
            }),
            image: None,
            diagnostics: Some(CrDiagnostics::default()),
        }
    );
    pinned.assert_all_answered();

    // Measured absence: the CR answered whole and carries no annotation — NOT pinned, a
    // fact, never a refusal dressed up. Same phase, same pods: a refresh that changes
    // only the pin changes only this fact.
    let unpinned = drill_replies(single_workload_primary(), inner_cr(Some("Ready")));
    let out = registration_status_with(
        &unpinned,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    assert_eq!(
        detail.cr,
        CrFacts::Found {
            phase: Some("Ready".into()),
            pin: Some(ImagePin::NotPinned),
            image: None,
            diagnostics: Some(CrDiagnostics::default()),
        }
    );
    unpinned.assert_all_answered();

    // Malformed: the annotation's value is not a string, so its shape is unreadable —
    // the pin state stays unavailable, never "not pinned".
    let malformed = drill_replies(
        single_workload_primary(),
        annotated_inner_cr(json!({ "apprafter.io/image-pin": 7 }), None),
    );
    let out = registration_status_with(
        &malformed,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    assert_eq!(
        detail.cr,
        CrFacts::Found {
            phase: Some("Ready".into()),
            pin: Some(ImagePin::Malformed),
            image: None,
            diagnostics: Some(CrDiagnostics::default()),
        }
    );
    malformed.assert_all_answered();
}

#[test]
fn the_cr_read_carries_tracked_tag_and_resolved_digest_when_reported() {
    // Reported: both fields verbatim, the CR's own words.
    let reported = drill_replies(
        single_workload_primary(),
        annotated_inner_cr(
            json!({}),
            Some(json!({
                "tag": "ghcr.io/acme/web:live",
                "resolved": "ghcr.io/acme/web@sha256:abcd"
            })),
        ),
    );
    let out = registration_status_with(
        &reported,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    let CrFacts::Found { image, .. } = detail.cr else {
        panic!("the CR was found")
    };
    assert_eq!(
        image,
        Some(ImageStatus {
            tag: Some("ghcr.io/acme/web:live".into()),
            resolved: Some("ghcr.io/acme/web@sha256:abcd".into()),
            resolved_at: None,
        })
    );
    reported.assert_all_answered();

    // `status.image` present but fieldless: the struct reports, the fields stay absent.
    let bare = drill_replies(
        single_workload_primary(),
        annotated_inner_cr(json!({}), Some(json!({}))),
    );
    let out = registration_status_with(
        &bare,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    let CrFacts::Found { image, .. } = detail.cr else {
        panic!("the CR was found")
    };
    assert_eq!(
        image,
        Some(ImageStatus {
            tag: None,
            resolved: None,
            resolved_at: None,
        })
    );
    bare.assert_all_answered();

    // No `status.image` at all (resolution opted out, or none yet): no image facts, and
    // none invented.
    let none = drill_replies(single_workload_primary(), inner_cr(Some("Ready")));
    let out = registration_status_with(
        &none,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    let CrFacts::Found { image, .. } = detail.cr else {
        panic!("the CR was found")
    };
    assert_eq!(image, None);
    none.assert_all_answered();
}

#[test]
fn the_new_facts_omit_url_and_credential_shaped_values_never_echoing_them() {
    // The annotation map in a shape no kubectl answer carries — null, or a string —
    // cannot be vouched for: the pin stays unavailable, never "not pinned".
    for annotations in [json!(null), json!("annotations")] {
        let broken = drill_replies(
            single_workload_primary(),
            annotated_inner_cr(annotations, None),
        );
        let out = registration_status_with(
            &broken,
            "shop-prod",
            Some("web"),
            "apps",
            false,
            &CancellationToken::new(),
        )
        .expect("the read");
        let NamedRegistration::Found { status } = out else {
            panic!("the registration is there")
        };
        let SelectedWorkload::Read { detail } = status.selected else {
            panic!("the pick descends")
        };
        let CrFacts::Found { pin, .. } = detail.cr else {
            panic!("the CR was found")
        };
        assert_eq!(pin, Some(ImagePin::Malformed), "{pin:?}");
        broken.assert_all_answered();
    }

    // A pin value that is blank, or carries a URL/credential shape no image reference
    // has, is omitted into the same unavailable — never echoed, never a pin. A
    // scheme-less bare token in a registry authority (`userinfo@host.example/image`)
    // is a login all the same: withheld, though it carries no colon.
    for reference in [
        "   ",
        "https://ghcr.io/acme/web?token=tok",
        "user:pass@ghcr.io/x",
        "userinfo@host.example/image",
        "name:secret@bare",
    ] {
        let shaped = drill_replies(
            single_workload_primary(),
            annotated_inner_cr(json!({ "apprafter.io/image-pin": reference }), None),
        );
        let out = registration_status_with(
            &shaped,
            "shop-prod",
            Some("web"),
            "apps",
            false,
            &CancellationToken::new(),
        )
        .expect("the read");
        let NamedRegistration::Found { status } = out else {
            panic!("the registration is there")
        };
        let SelectedWorkload::Read { detail } = status.selected else {
            panic!("the pick descends")
        };
        let CrFacts::Found { pin, .. } = detail.cr else {
            panic!("the CR was found")
        };
        assert_eq!(pin, Some(ImagePin::Malformed), "{reference}: {pin:?}");
        shaped.assert_all_answered();
    }

    // Honest OCI references are carried VERBATIM, their `@` a digest separator and not
    // a login: the short repository digests (`nginx@sha256:…`, `name:tag@sha256:…` — no
    // authority at all), the canonical long repo digest, and a registry host WITH A
    // PORT (`localhost:5000/x` is not a login).
    for reference in [
        "nginx@sha256:3f7a9c2e5b1d8f04a6c9e2b7d5f0813a4c6e9b2d5f8a1c4e7b0d3f6a9c2e5b18",
        "acme/web:live@sha256:9c2f7e21b6a8d305f4e1c7b9a2d8e6f03b5c8a1d4e7f0b2c5d8e1a4b7c0d3f69",
        "ghcr.io/acme/web@sha256:3f7a9c2e5b1d8f04a6c9e2b7d5f0813a4c6e9b2d5f8a1c4e7b0d3f6a9c2e5b18",
        "localhost:5000/x/web@sha256:1234",
    ] {
        let carried = drill_replies(
            single_workload_primary(),
            annotated_inner_cr(json!({ "apprafter.io/image-pin": reference }), None),
        );
        let out = registration_status_with(
            &carried,
            "shop-prod",
            Some("web"),
            "apps",
            false,
            &CancellationToken::new(),
        )
        .expect("the read");
        let NamedRegistration::Found { status } = out else {
            panic!("the registration is there")
        };
        let SelectedWorkload::Read { detail } = status.selected else {
            panic!("the pick descends")
        };
        let CrFacts::Found { pin, .. } = detail.cr else {
            panic!("the CR was found")
        };
        assert_eq!(
            pin,
            Some(ImagePin::Pinned {
                reference: reference.to_string(),
            }),
            "{reference}: {pin:?}"
        );
        carried.assert_all_answered();
    }

    // The image fields follow the same rule: a URL-shaped tag is omitted — the field is
    // unreported, never the raw echo.
    let url_tag = drill_replies(
        single_workload_primary(),
        annotated_inner_cr(
            json!({}),
            Some(json!({ "tag": "https://ghcr.io/x?token=1" })),
        ),
    );
    let out = registration_status_with(
        &url_tag,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    let CrFacts::Found { image, .. } = detail.cr else {
        panic!("the CR was found")
    };
    assert_eq!(
        image,
        Some(ImageStatus {
            tag: None,
            resolved: None,
            resolved_at: None,
        }),
        "{image:?}"
    );
    url_tag.assert_all_answered();

    // And a revision fact: a URL-shaped "targetRevision" is omitted while the sync
    // revision beside it rides verbatim — the guard omits one field, never the pair.
    let url_target = drill_replies(
        revisions_primary(Some("https://user:pass@example/acme/shop"), Some("abc123")),
        inner_cr(Some("Ready")),
    );
    let out = registration_status_with(
        &url_target,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.target_revision, None);
    assert_eq!(status.sync_revision.as_deref(), Some("abc123"));
    url_target.assert_all_answered();
}

#[test]
fn an_answer_without_these_facts_serializes_as_the_old_bytes() {
    // A recorded answer that predates the readback's facts — the pin and image fields
    // absent — serializes to exactly the old shape: recorded answers keep their bytes,
    // and an absent pin stays unavailable, never "not pinned".
    let cr = CrFacts::Found {
        phase: Some("Ready".into()),
        pin: None,
        image: None,
        // The OLDER answer's shape: the diagnostics field absent on the wire —
        // unavailable, never read as healthy or as anything else.
        diagnostics: None,
    };
    assert_eq!(
        serde_json::to_string(&cr).unwrap(),
        r#"{"cr":"found","phase":"Ready"}"#
    );
}

// --- the registration's own Argo CD diagnostics (WI-1157) --------------------------------------
// (`super::*` already carries the new pure projections, the sentinel and the types.)

/// The WI-1157 condition fixture: a real-shaped `ComparisonError` whose message opens
/// with the CMP transport framing and carries the failing-workload table, an interior
/// blank and the remedy — the structure the fold must keep.
fn comparison_error_app() -> Value {
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    app["status"]["conditions"] = json!([
        {
            "type": "ComparisonError",
            "message": concat!(
                "Failed to load target state: failed to generate manifest for source 1 of 1: ",
                "rpc error: code = Unknown desc = … exit status 1: ",
                "::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment\n",
                "  web   declares: production\n",
                "  cms   declares: staging\n",
                "\n",
                "Remedy: give every workload the same spec.environment, then re-sync."
            )
        }
    ]);
    app
}

#[test]
fn conditions_carry_the_folded_multiline_remedy_of_a_comparison_error() {
    // The BENIGN multiline sentinel regression under whole-input redaction: the CLI's
    // fold, as typed facts, with NO credential shape anywhere in the message — the
    // transport framing ahead of OUR sentinel is dropped, the first line names the
    // refusal, the failing-workload table and the remedy keep their lines, and the
    // interior blank is kept (collapsed to one). The whole-message scan must leave such
    // a remedy byte-intact. A summary or a "(+N more lines)" count would re-create the
    // Argo CD UI trip.
    let conditions = argo_conditions(&comparison_error_app()).expect("the set is present");
    assert_eq!(conditions.dropped, 0);
    assert_eq!(conditions.items.len(), 1);
    let cond = &conditions.items[0];
    assert_eq!(cond.type_, "ComparisonError");
    assert!(!cond.truncated);
    assert_eq!(
        cond.lines,
        vec![
            "::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment".to_string(),
            "  web   declares: production".to_string(),
            "  cms   declares: staging".to_string(),
            String::new(),
            "Remedy: give every workload the same spec.environment, then re-sync.".to_string(),
        ]
    );
}

#[test]
fn conditions_absent_and_measured_empty_are_two_facts_not_one() {
    // `status.conditions` unwritten is None — honest absence; a present empty array is
    // Some with no items — Argo CD reporting the set and finding none. The wire keeps both.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    assert_eq!(argo_conditions(&app), None);
    app["status"]["conditions"] = json!([]);
    assert_eq!(
        argo_conditions(&app),
        Some(RegistrationConditions {
            items: Vec::new(),
            dropped: 0,
        })
    );
}

#[test]
fn condition_text_is_bounded_and_login_shaped_urls_are_masked_before_the_wire() {
    // A pathological refusal: every line past the bound is cut and the condition says
    // so (`truncated`), and a quoted clone URL's login never crosses — scheme and host
    // stay, the credential does not.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    let many_lines: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
    let long_line = "x".repeat(600);
    app["status"]["conditions"] = json!([
        { "type": "ComparisonError",
          "message": format!("failed to clone https://deploy:sekret@git.example/acme/web\n{long_line}\n{}", many_lines.join("\n")) }
    ]);
    let conditions = argo_conditions(&app).expect("the set is present");
    assert_eq!(conditions.dropped, 0);
    let cond = &conditions.items[0];
    assert!(cond.truncated, "{:?}", cond.lines.len());
    assert!(
        cond.lines.len() <= 48,
        "the lines bound held: {}",
        cond.lines.len()
    );
    assert_eq!(
        cond.lines[0], "failed to clone https://[redacted]@git.example/acme/web",
        "{:?}",
        cond.lines[0]
    );
    let total: usize = cond.lines.iter().map(|l| l.chars().count()).sum();
    assert!(total <= 6_000 + 400, "the total bound held: {total}");
}

#[test]
fn diagnostic_text_is_redacted_by_the_existing_policy_before_the_wire() {
    // The realistic refusal the redaction exists for: one `ComparisonError` whose CMP
    // message quotes a signed-query clone URL, a bare stale bearer token, an operator's
    // private key, an env-style secret LAST (a bare sensitive value consumes the rest
    // of the input, so it rides after the remedy), and — the part that must survive ALL
    // of that — the multiline remedy. The WHOLE diagnostic is one redaction scan before
    // folding, so none of the shapes can leak across a line boundary.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    app["status"]["conditions"] = json!([
        {
            "type": "ComparisonError",
            "message": concat!(
                "::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment\n",
                "  web   declares: production\n",
                "  cms   declares: staging\n",
                "clone of https://deploy:sekret@git.example/acme/web?token=hunter2 failed\n",
                "stale rollout still holding Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1In0.x\n",
                "operator key:\n",
                "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBg\n-----END PRIVATE KEY-----\n",
                "\n",
                "Remedy: give every workload the same spec.environment, then re-sync.\n",
                "the deploy env also carried DATABASE_PASSWORD=swordfish"
            )
        }
    ]);
    let conditions = argo_conditions(&app).expect("the set is present");
    assert_eq!(conditions.dropped, 0);
    let cond = &conditions.items[0];
    assert_eq!(cond.type_, "ComparisonError");
    let text = cond.lines.join("\n");
    // No secret shape survives, in the projection…
    assert!(!text.contains("sekret"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!text.contains("eyJ"), "{text}");
    assert!(!text.contains("swordfish"), "{text}");
    assert!(!text.contains("MIIEvQ"), "{text}");
    assert!(
        !text.contains("BEGIN PRIVATE KEY"),
        "the key block goes whole: {text}"
    );
    // …nor in the SERIALIZED IPC bytes the screen will receive.
    let wire = serde_json::to_string(&conditions).unwrap();
    for secret in ["sekret", "hunter2", "eyJ", "swordfish", "MIIEvQ"] {
        assert!(!wire.contains(secret), "{secret} crossed the wire: {wire}");
    }
    // The unaffected multiline remedy rides whole, its lines intact — the blank
    // separating it from the table kept, the fail-closed secret sitting AFTER it.
    assert!(
        text.contains("  web   declares: production\n  cms   declares: staging"),
        "{text}"
    );
    assert!(
        text.contains("Remedy: give every workload the same spec.environment, then re-sync."),
        "{text}"
    );
}

#[test]
fn a_multiline_credential_field_consumes_the_rest_fail_closed() {
    // The notifier's established rule, now spanning lines correctly: a YAML block-scalar
    // credential field (`secret: |`) has no trustworthy terminator in free text, so the
    // whole diagnostic fails closed to the marker — the continuation lines can never
    // leak. Documented over-redaction, not a bug.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    app["status"]["conditions"] = json!([
        {
            "type": "ComparisonError",
            "message": "::cue-cmp:: bundle_refuse: paste follows\nsecret: |\n  hunter2-part-a\n  hunter2-part-b\nRemedy: align spec.environment."
        }
    ]);
    let conditions = argo_conditions(&app).expect("the set is present");
    let cond = &conditions.items[0];
    assert_eq!(
        cond.lines,
        vec!["[redacted]".to_string()],
        "{:?}",
        cond.lines
    );
    let wire = serde_json::to_string(&conditions).unwrap();
    assert!(!wire.contains("hunter2"), "{wire}");
}

#[test]
fn the_condition_set_bound_says_how_many_whole_conditions_were_dropped() {
    // More conditions than the set bound: the first ten ride, and the count of dropped
    // WHOLE conditions is the answer's own fact — never a silently shortened list.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    let twelve: Vec<Value> = (0..12)
        .map(|i| {
            json!({
                "type": if i == 0 { "ComparisonError" } else { "OrphanedResourceWarning" },
                "message": format!("condition {i}: the resources it names")
            })
        })
        .collect();
    app["status"]["conditions"] = Value::Array(twelve);
    let conditions = argo_conditions(&app).expect("the set is present");
    assert_eq!(conditions.items.len(), 10, "the set bound held");
    assert_eq!(conditions.dropped, 2);
    assert_eq!(conditions.items[0].type_, "ComparisonError");
    assert_eq!(
        conditions.items[0].lines,
        vec!["condition 0: the resources it names".to_string()],
        "{:?}",
        conditions.items[0]
    );
}

#[test]
fn the_condition_fold_is_the_clis_rule_moved_whole() {
    // The exact fold the CLI's golden blocks pin: trailing whitespace gone, leading and
    // trailing blanks dropped, interior blank RUNS collapsed to one — nothing else.
    assert_eq!(
        fold_condition_message("\n\n  a  \n\n\n\nb\n  \n\n"),
        vec!["  a".to_string(), String::new(), "b".to_string()]
    );
    assert!(fold_condition_message("").is_empty());
    assert!(fold_condition_message("\n  \n\n").is_empty());
    // The transport prefix cut is ours: everything ahead of the FIRST sentinel is
    // framing, the sentinel and after is content.
    let message = "rpc error: exit 1: ::cue-cmp:: one\n::cue-cmp:: two";
    assert_eq!(
        strip_transport_prefix(message),
        "::cue-cmp:: one\n::cue-cmp:: two"
    );
    assert_eq!(
        strip_transport_prefix("no sentinel here"),
        "no sentinel here"
    );
    assert_eq!(CUE_CMP_SENTINEL, "::cue-cmp::");
}

/// The WI-1157 history fixture: five dated deployments, oldest first, as Argo CD
/// appends them — plus a URL-shaped `revision` on the newest entry to prove the
/// readback's echo rule.
fn history_app(history: Value) -> Value {
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    app["status"]["history"] = history;
    app
}

#[test]
fn history_keeps_the_last_three_deployments_newest_first() {
    let history = json!([
        { "id": 1, "revision": "rev-1", "deployedAt": "2026-01-01T10:00:00Z" },
        { "id": 2, "revision": "rev-2", "deployedAt": "2026-01-02T10:00:00Z" },
        { "id": 3, "revision": "rev-3", "deployedAt": "2026-01-03T10:00:00Z" },
        { "id": 4, "revision": "rev-4", "deployedAt": "2026-01-04T10:00:00Z" },
        { "id": 5, "revision": "rev-5", "deployedAt": "2026-01-05T10:00:00Z" }
    ]);
    let entries = registration_history(&history_app(history)).expect("the list is present");
    assert_eq!(entries.len(), 3, "the CLI's same cap of three");
    assert_eq!(entries[0].id, Some(5), "newest first");
    assert_eq!(entries[0].revision.as_deref(), Some("rev-5"));
    assert_eq!(
        entries[0].deployed_at.as_deref(),
        Some("2026-01-05T10:00:00Z"),
        "the cluster's own timestamp, verbatim"
    );
    assert_eq!(entries[2].id, Some(3));
    assert_eq!(entries[2].revision.as_deref(), Some("rev-3"));
}

#[test]
fn history_absent_measured_empty_and_a_url_shaped_revision_stay_honest() {
    // No history field at all: None, never a made-up empty list.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    assert_eq!(registration_history(&app), None);
    // A present empty array: measured-empty, Some and distinct from absence.
    app["status"]["history"] = json!([]);
    assert_eq!(registration_history(&app), Some(Vec::new()));
    // A revision that is not a plain reference is omitted, never echoed — the two
    // readback revisions' rule.
    let history = json!([{ "id": 9, "revision": "https://user:tok@host/r", "deployedAt": "2026-02-01T10:00:00Z" }]);
    let entries = registration_history(&history_app(history)).expect("the list is present");
    assert_eq!(entries[0].id, Some(9));
    assert_eq!(entries[0].revision, None);
    assert_eq!(
        entries[0].deployed_at.as_deref(),
        Some("2026-02-01T10:00:00Z")
    );
}

#[test]
fn tracked_resources_carry_a_raw_service_beside_the_workloads() {
    // The `--resources` table's rows as facts: the bundle's AppRafter workload beside a
    // raw tracked Service, each field the cluster's own answer — the Service Argo CD
    // has not health-checked keeps its health ABSENT, never "Unknown" invented.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    app["status"]["resources"][0]["health"] = json!({ "status": "Healthy" });
    app["status"]["resources"][0]["status"] = json!("Synced");
    let service = json!({
        "group": "",
        "kind": "Service",
        "name": "web-svc",
        "namespace": "team",
        "status": "Synced"
    });
    let nameless = json!({ "group": "", "kind": "Secret", "status": "Synced" });
    if let Some(arr) = app
        .pointer_mut("/status/resources")
        .and_then(Value::as_array_mut)
    {
        arr.push(service);
        arr.push(nameless);
    }
    let rows = tracked_resource_rows(&app).expect("the list is present");
    assert_eq!(rows.len(), 2, "the nameless Secret is dropped, not shown");
    assert_eq!(rows[0].kind.as_deref(), Some("Application"));
    assert_eq!(rows[0].name, "web");
    assert_eq!(rows[0].namespace.as_deref(), Some("team"));
    assert_eq!(rows[0].status.as_deref(), Some("Synced"));
    assert_eq!(rows[0].health.as_deref(), Some("Healthy"));
    assert_eq!(rows[1].kind.as_deref(), Some("Service"));
    assert_eq!(rows[1].name, "web-svc");
    assert_eq!(rows[1].namespace.as_deref(), Some("team"));
    assert_eq!(rows[1].status.as_deref(), Some("Synced"));
    assert_eq!(rows[1].health, None, "absent stays absent");
    // And `status.resources` unwritten is None, never a made-up empty list.
    let mut unsynced = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    unsynced["status"]
        .as_object_mut()
        .unwrap()
        .remove("resources");
    assert_eq!(tracked_resource_rows(&unsynced), None);
    unsynced["status"]["resources"] = json!([]);
    assert_eq!(tracked_resource_rows(&unsynced), Some(Vec::new()));
}

#[test]
fn the_read_carries_project_source_and_argo_health_beside_the_bundle_fold() {
    // The drill-in's two health facts from one GET: the registration's OWN
    // `status.health.status` (`Healthy`), and the workload fold over the bundle
    // (`Degraded`) — they can disagree, and neither stands in for the other. Project
    // and source directory ride from the same spec.
    let mut app = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team"))],
    );
    // `drill_in_registration` writes the sentinel "REGISTRATION-LEVEL" verdict and no
    // workload health: make the disagreement real.
    app["status"]["health"]["status"] = json!("Healthy");
    app["status"]["resources"][0]["health"] = json!({ "status": "Degraded" });
    app["spec"]["source"]["path"] = json!("deploy/prod");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&app).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_with(&kube, "shop-prod", "apps", false, &CancellationToken::new())
        .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(status.argo_health.as_deref(), Some("Healthy"));
    assert_eq!(
        status.row.health,
        Health::Bundle {
            fold: BundleHealth {
                worst: "Degraded".into(),
                worst_count: 1,
                total: 1,
                pinned: 0,
            }
        },
        "the fold answers from the workload, the verdict beside it"
    );
    assert_eq!(status.project.as_deref(), Some("apps"));
    assert_eq!(status.source_path.as_deref(), Some("deploy/prod"));
    assert_eq!(status.conditions, None, "the fixture writes no conditions");
    assert_eq!(status.history, None, "the fixture writes no history");
    assert_eq!(
        status.resources.as_ref().map(Vec::len),
        Some(1),
        "{status:?}"
    );
    kube.assert_all_answered();
}

// --- WI-1159: the drill-in's workload diagnostics and per-pod freshness ----------------------

/// The inner CR carrying every diagnostic field, all synthetic: a held reconcile, an
/// in-horizon and an out-of-horizon ledger entry, a VPA recommendation, a public expose,
/// an effective-probe shape and the env-config rotation boundary.
fn diagnostic_inner_cr() -> Value {
    json!({
        "apiVersion": "apprafter.io/v1",
        "kind": "Application",
        "metadata": { "name": "web", "namespace": "team" },
        "spec": {"base": {"expose": {"network": "public", "hostname": "app.example.com",
                                     "port": 8080}}},
        "status": {
            "phase": "EnvSecretMissing",
            "conditions": [{"type": "Ready", "status": "False", "reason": "EnvSecretMissing",
                            "message": "env STRIPE_KEY → secret \"appsecret/token\": no key"}],
            "recentProblems": [
                {"reason": "ReconcileFailed", "message": "render failed",
                 "firstSeen": "2026-09-01T10:00:00Z", "lastSeen": "2026-09-01T10:05:00Z",
                 "count": 3},
                {"reason": "TooOld", "message": "outside the horizon",
                 "firstSeen": "2026-08-01T10:00:00Z", "lastSeen": "2026-08-01T10:05:00Z",
                 "count": 1}
            ],
            "recommendedResources": {"recommendation": {"target": {"memory": "512Mi"}}},
            "envConfig": {"changedAt": "2026-09-03T01:20:00+00:00"}
        }
    })
}

/// The pods list fixture for the freshness facts: one pod started a minute BEFORE the
/// rotation (old), one started in the change's own second (current — the truncated
/// metav1.Time must not read as stale), and one the kubelet has not stamped yet
/// (unknown).
fn freshness_pods() -> Value {
    json!({ "items": [
        { "metadata": { "name": "web-old", "namespace": "team" },
          "spec": { "containers": [{ "name": "web" }] },
          "status": { "phase": "Running", "startTime": "2026-09-03T01:19:00Z",
                      "containerStatuses": [{ "ready": true, "restartCount": 0 }] } },
        { "metadata": { "name": "web-same", "namespace": "team" },
          "spec": { "containers": [{ "name": "web" }] },
          "status": { "phase": "Running", "startTime": "2026-09-03T01:20:00Z",
                      "containerStatuses": [{ "ready": true, "restartCount": 0 }] } },
        { "metadata": { "name": "web-new", "namespace": "team" },
          "spec": { "containers": [{ "name": "web" }] },
          "status": { "phase": "Pending" } }
    ]})
}

#[test]
fn the_drill_in_carries_the_workload_diagnostics_and_each_pods_freshness() {
    // The four reads, with the CR answering every diagnostic field. The read runs at a
    // pinned `now` — the ledger's horizon filter is the one clock-bearing projection
    // (B62), and its seam is `registration_status_with_at`.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&diagnostic_inner_cr()).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&freshness_pods()).unwrap()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with_at(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        chrono::DateTime::parse_from_rfc3339("2026-09-01T10:06:00+00:00")
            .unwrap()
            .with_timezone(&chrono::Utc),
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = status.selected else {
        panic!("the pick descends")
    };
    // The CR facts keep the drill-in's shape, and the diagnostics ride WHOLE: the hold
    // names the reason and the operator's message; the ledger keeps the in-horizon
    // entry and drops the month-old one; the recommendation, the public URL and the
    // rotation boundary are the CR's own.
    let CrFacts::Found {
        diagnostics: Some(d),
        ..
    } = detail.cr
    else {
        panic!("the CR was found with diagnostics")
    };
    let hold = d.not_ready.expect("the CR is not Ready");
    assert_eq!(hold.reason, "EnvSecretMissing");
    assert!(
        hold.message.contains("appsecret/token"),
        "{:?}",
        hold.message
    );
    assert_eq!(d.problems.len(), 1, "{:?}", d.problems);
    assert_eq!(d.problems[0].reason, "ReconcileFailed");
    assert_eq!(d.problems[0].count, 3);
    let reco = d.recommendation.expect("a recommendation");
    assert_eq!(reco.entries.len(), 1);
    assert_eq!(reco.entries[0].display_key, "limits.memory");
    assert_eq!(reco.entries[0].target, "512Mi");
    assert_eq!(d.public_urls, vec!["https://app.example.com".to_string()]);
    // The probes the pod actually gets: declared none, exposed 8080 — the readiness
    // default and, with no liveness, nothing derived.
    assert_eq!(d.probes.len(), 1, "{:?}", d.probes);
    assert_eq!(d.probes[0].name, "readiness");
    assert!(d.probes[0].platform_default);
    assert_eq!(d.probes[0].port, Some(8080));
    assert_eq!(
        d.config_changed_at.as_deref(),
        Some("2026-09-03T01:20:00+00:00")
    );

    // Each pod's freshness is the composed read's answer against the CR's own stamp:
    // old predates the rotation; the same-second start does NOT (the apiserver
    // truncation is applied to both sides); and the unstamped pod is unknown — never
    // read as stale.
    let PodFacts::Listed { pods } = detail.pods else {
        panic!("the pods answered")
    };
    assert_eq!(
        pods.iter()
            .map(|p| (p.name.as_deref(), p.config_freshness))
            .collect::<Vec<_>>(),
        vec![
            (Some("web-old"), Some(ConfigFreshness::Old)),
            (Some("web-same"), Some(ConfigFreshness::Current)),
            (Some("web-new"), Some(ConfigFreshness::Unknown)),
        ],
        "{pods:?}"
    );
    assert_eq!(
        pods.iter()
            .map(|p| p.started_at.as_deref())
            .collect::<Vec<_>>(),
        vec![
            Some("2026-09-03T01:19:00Z"),
            Some("2026-09-03T01:20:00Z"),
            None,
        ],
        "each pod's own start stamp rides verbatim for the client's age clock"
    );
    kube.assert_all_answered();
}

#[test]
fn an_answer_without_the_diagnostic_facts_serializes_without_them() {
    // A readback-shaped answer with every WI-1157 fact absent serializes to the old
    // key set: recorded answers keep their bytes, and a client sees absence — never a
    // fabricated empty set.
    let status = RegistrationStatus {
        row: row(&drill_in_registration(
            "shop-prod",
            Some("shop"),
            Some("prod"),
            "shop",
            &[("web", Some("team"))],
        )),
        application: Some("shop".into()),
        workloads: workload_refs(&drill_in_registration(
            "shop-prod",
            Some("shop"),
            Some("prod"),
            "shop",
            &[("web", Some("team"))],
        )),
        siblings: SiblingFacts::Unlabelled,
        // WI-1158's eligibility is part of every answer's shape now; this old-shape
        // fixture carries the default's eligible fact — the assertions below bind only
        // the WI-1157 diagnostics keys' absence.
        operations_eligible: true,
        target_revision: None,
        sync_revision: None,
        project: None,
        source_path: None,
        argo_health: None,
        conditions: None,
        history: None,
        resources: None,
        bundle: None,
        selected: SelectedWorkload::NotRequested,
    };
    let v = serde_json::to_value(&status).unwrap();
    for key in [
        "project",
        "sourcePath",
        "argoHealth",
        "conditions",
        "history",
        "resources",
        "bundle",
    ] {
        assert!(v.get(key).is_none(), "{key} must be absent: {v}");
    }
}

#[test]
fn a_missing_inner_cr_is_typed_missing_and_the_pods_still_answer() {
    // The inner CR is not there (NotFound) — but the pods read is INDEPENDENT: it still
    // runs and its facts ride with the typed missing CR. Neither failure eats the other.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): application.apprafter.io \"web\" \
                         not found"
                    .to_string(),
            },
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::Read {
            detail: WorkloadDetail {
                workload: WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                },
                cr: CrFacts::Missing,
                pods: PodFacts::Listed {
                    pods: vec![PodFact {
                        config_freshness: Some(ConfigFreshness::Unknown),
                        ..pod_fact(&running_pod())
                    }]
                },
                services: Some(ServiceFacts::Listed {
                    services: Vec::new()
                }),
                claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                // No CR was read: the bindings question is not asked of an answer that
                // has no CR — unreported, never an empty list.
                secret_refs: None,
            }
        }
    );
    kube.assert_all_answered();
}

#[test]
fn partial_child_facts_survive_a_refused_child_read_either_way() {
    // Refused CR + answered pods; then answered CR + refused pods. Both ways the OTHER
    // child's facts ride along in one `Read` — never an all-or-nothing error.
    let refused_cr = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): application.apprafter.io \"web\" is \
                         forbidden: User \"golden\" cannot get resource \"applications\""
                    .to_string(),
            },
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &refused_cr,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::Read {
            detail: WorkloadDetail {
                workload: WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                },
                cr: CrFacts::Failed {
                    reason: KubeErrorKind::Forbidden
                },
                pods: PodFacts::Listed {
                    pods: vec![PodFact {
                        config_freshness: Some(ConfigFreshness::Unknown),
                        ..pod_fact(&running_pod())
                    }]
                },
                services: Some(ServiceFacts::Listed {
                    services: Vec::new()
                }),
                claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                secret_refs: None,
            }
        }
    );
    refused_cr.assert_all_answered();

    // The mirror: the CR answers with its phase, the pods read is refused.
    let refused_pods = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): pods is forbidden: User \"golden\" \
                         cannot list resource \"pods\" in the namespace \"team\""
                    .to_string(),
            },
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &refused_pods,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::Read {
            detail: WorkloadDetail {
                workload: WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                },
                cr: CrFacts::Found {
                    phase: Some("Ready".into()),
                    pin: Some(ImagePin::NotPinned),
                    image: None,
                    diagnostics: Some(CrDiagnostics::default()),
                },
                pods: PodFacts::Failed {
                    reason: KubeErrorKind::Forbidden
                },
                services: Some(ServiceFacts::Listed {
                    services: Vec::new()
                }),
                claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                secret_refs: Some(Vec::new()),
            }
        }
    );
    refused_pods.assert_all_answered();
}

#[test]
fn the_drill_in_wire_tags_both_child_outcomes_and_leaks_no_cluster_text() {
    // A partial result, serialised: both child outcomes are tagged on one wire — the CR
    // refused, the pods listed — and neither kubectl's stderr nor any repo credential
    // rides along.
    let mut selected = single_workload_primary();
    selected["spec"]["source"]["repoURL"] =
        json!("https://user:sekret@github.com/acme/shop?token=tok");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): application.apprafter.io \"web\" is \
                         forbidden"
                    .to_string(),
            },
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let wire = serde_json::to_string(&status).unwrap();
    assert!(
        wire.contains("\"selected\":{\"selected\":\"read\""),
        "{wire}"
    );
    assert!(
        wire.contains("\"cr\":{\"cr\":\"failed\",\"reason\":\"forbidden\"}"),
        "{wire}"
    );
    assert!(wire.contains("\"pods\":{\"kind\":\"listed\""), "{wire}");
    assert!(!wire.contains("sekret"), "{wire}");
    assert!(!wire.contains("token"), "{wire}");
    assert!(!wire.contains("Error from server"), "{wire}");

    // And the no-read shape serialises typed too: a bundle without a pick is a chooser —
    // tagged not_asked/choose_workload, carrying what it could pick from.
    let bundle = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team")), ("api", Some("shop"))],
    );
    let chooser = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&bundle).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &chooser,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let wire = serde_json::to_string(&status).unwrap();
    assert!(
        wire.contains(
            "\"selected\":{\"selected\":\"not_asked\",\"why\":{\"why\":\"choose_workload\""
        ),
        "{wire}"
    );
    chooser.assert_all_answered();
}

#[test]
fn a_composed_chooser_or_unknown_namespace_triggers_no_child_read() {
    // The two no-read arms the drill-in owes the bundle: a chooser (no pick, several
    // workloads) and an unknown namespace. NEITHER may fire the inner CR get or the pods
    // list — the calls stay at the primary's own two reads.
    let bundle = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", Some("team")), ("api", Some("shop"))],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&bundle).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::NotAsked {
            why: NoPodRead::ChooseWorkload {
                available: vec!["web".into(), "api".into()]
            }
        }
    );
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    kube.assert_all_answered();

    // Unknown namespace: the resources entry and the destination namespace both silent —
    // still exactly the primary's own two reads, no guessed `-n`.
    let mut placeless = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    placeless["spec"]["destination"]
        .as_object_mut()
        .expect("destination object")
        .remove("namespace");
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&placeless).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::NotAsked {
            why: NoPodRead::NamespaceUnknown { name: "web".into() }
        }
    );
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    kube.assert_all_answered();
}

#[test]
fn an_invalid_inner_identity_is_never_used_as_an_address() {
    // The primary's resources name the workload `Web` in namespace `Bad_Ns` — neither can
    // be a Kubernetes object address (an uppercase letter; an underscore). No CR get and
    // no pods list is built from them: the typed no-read carries the unusable identity.
    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("Web", Some("Bad_Ns"))],
    );
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        None,
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    assert_eq!(
        status.selected,
        SelectedWorkload::NotAsked {
            why: NoPodRead::InvalidIdentity {
                name: "Web".into(),
                namespace: Some("Bad_Ns".into()),
            }
        }
    );
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("shop-prod"), REGISTRATIONS_MANAGED.args()]
    );
    kube.assert_all_answered();
}

// --- cancellation ----------------------------------------------------------------------------

/// The exact-object read answers, and the cancel lands with the reply: the sibling list
/// that follows must stop on the check the seam makes before every call.
struct TripsOnGet {
    inner: FakeKube,
    cancel: CancellationToken,
    tripped: AtomicBool,
}

impl Kube for TripsOnGet {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<crate::kube::KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let answer = self.inner.get(q, cancel);
        if !self.tripped.swap(true, AtomicOrdering::SeqCst) {
            self.cancel.cancel();
        }
        answer
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.inner.list(q, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}

/// The inner-CR get answers and the cancel lands with the reply: the pods read that
/// follows must not run — a cancellation is never a partial success.
struct TripsOnCrGet {
    inner: FakeKube,
    cancel: CancellationToken,
    tripped: AtomicBool,
}

impl Kube for TripsOnCrGet {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<crate::kube::KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let answer = self.inner.get(q, cancel);
        if q.resource == "application.apprafter.io"
            && !self.tripped.swap(true, AtomicOrdering::SeqCst)
        {
            self.cancel.cancel();
        }
        answer
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.inner.list(q, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}

#[test]
fn a_cancel_landing_with_the_inner_cr_answer_is_never_a_partial_success() {
    // Every read answers in the fake, but the cancel trips with the inner CR's reply: the
    // pods read that follows stops on the seam's pre-call check, and the WHOLE read is
    // `Cancelled` — never a `Read` with one child missing, never a partial success.
    let inner = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&json!({ "items": [running_pod()] })).unwrap()),
        );
    let cancel = CancellationToken::new();
    let kube = TripsOnCrGet {
        inner,
        cancel: cancel.clone(),
        tripped: AtomicBool::new(false),
    };
    let out = registration_status_with(&kube, "shop-prod", None, "apps", false, &cancel);
    assert!(
        matches!(out, Err(CoreError::Cancelled)),
        "the cancel aborts the whole drill-in: {out:?}"
    );

    // …and a pre-cancelled token stops the composed read before its first call.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let kube = FakeKube::new();
    let out = registration_status_with(&kube, "shop-prod", None, "apps", false, &cancel);
    assert!(matches!(out, Err(CoreError::Cancelled)), "{out:?}");
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

#[test]
fn a_cancel_landing_with_the_registration_answer_stops_the_sibling_list() {
    // BETWEEN reads: the get is answered, the token trips with the reply in flight, and
    // the sibling list that follows returns `Cancelled` — never a half-typed status, and
    // never the sibling list "successfully" skipped.
    let selected = drill_in_registration(
        "shop-prod",
        Some("shop"),
        Some("prod"),
        "shop",
        &[("web", None)],
    );
    let inner = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&selected).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let cancel = CancellationToken::new();
    let kube = TripsOnGet {
        inner,
        cancel: cancel.clone(),
        tripped: AtomicBool::new(false),
    };
    let out = registration_with(&kube, "shop-prod", "apps", false, &cancel);
    assert!(
        matches!(out, Err(CoreError::Cancelled)),
        "the cancel stops the read: {out:?}"
    );
}

#[test]
fn a_cancelled_token_stops_before_the_first_read() {
    // THROUGH reads: a token already tripped meets the seam's pre-call check — no call is
    // made, no fact is typed.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let kube = FakeKube::new();
    let out = registration_with(&kube, "shop-prod", "apps", false, &cancel);
    assert!(matches!(out, Err(CoreError::Cancelled)), "{out:?}");
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());

    // …and the pod read has the same rule, on both of its paths: the no-read arms run
    // no call at all, so a cancelled token surfaces only where a read would go out.
    let out = workload_pods_with(
        &kube,
        &[WorkloadRef {
            namespace: Some("team".into()),
            name: "web".into(),
        }],
        None,
        &cancel,
    );
    assert!(matches!(out, Err(CoreError::Cancelled)), "{out:?}");
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
}

/// The `ts` feature compiles the drill-in types' TypeScript declarations (WI-1056; the
/// desktop's exports consume them; here they only have to exist, name themselves and
/// carry the wire shape — nothing is written or exported).
#[cfg(feature = "ts")]
#[test]
fn the_drill_in_types_carry_typescript_declarations() {
    use ts_rs::{Config, TS};
    let cfg = Config::new().with_large_int("number");
    assert_eq!(<RegistrationStatus as TS>::name(&cfg), "RegistrationStatus");
    assert_eq!(<NamedRegistration as TS>::name(&cfg), "NamedRegistration");
    assert_eq!(<SiblingFacts as TS>::name(&cfg), "SiblingFacts");
    assert_eq!(<WorkloadRef as TS>::name(&cfg), "WorkloadRef");
    assert_eq!(<PodFact as TS>::name(&cfg), "PodFact");
    assert_eq!(<PodFacts as TS>::name(&cfg), "PodFacts");
    assert_eq!(<WorkloadPods as TS>::name(&cfg), "WorkloadPods");
    assert_eq!(<NoPodRead as TS>::name(&cfg), "NoPodRead");
    assert_eq!(<CrFacts as TS>::name(&cfg), "CrFacts");
    assert_eq!(<WorkloadDetail as TS>::name(&cfg), "WorkloadDetail");
    assert_eq!(<SelectedWorkload as TS>::name(&cfg), "SelectedWorkload");
    assert_eq!(<ImagePin as TS>::name(&cfg), "ImagePin");
    assert_eq!(<ImageStatus as TS>::name(&cfg), "ImageStatus");
    // The wire, not the Rust type: camelCase fields, nullable unknowns, and the tagged
    // arms the desktop switches on.
    let wl = WorkloadRef::inline(&cfg);
    assert!(wl.contains("namespace: string | null"), "{wl}");
    assert!(wl.contains("name: string"), "{wl}");
    let pod = PodFact::inline(&cfg);
    for field in [
        "name: string | null",
        "phase: string | null",
        "ready: number",
        "containers: number | null",
        "restarts: number",
        "waiting: string | null",
    ] {
        assert!(pod.contains(field), "{field} missing from {pod}");
    }
    let facts = PodFacts::inline(&cfg);
    assert!(facts.contains("pods: Array<PodFact>"), "{facts}");
    assert!(facts.contains("reason: KubeErrorKind"), "{facts}");
    let sib = SiblingFacts::inline(&cfg);
    for arm in ["listed", "unavailable", "unlabelled"] {
        assert!(sib.contains(arm), "{arm} missing from {sib}");
    }
    assert!(sib.contains("rows: Array<AppListRow>"), "{sib}");
    assert!(sib.contains("reason: KubeErrorKind"), "{sib}");
    let asked = NoPodRead::inline(&cfg);
    for arm in [
        "not_synced",
        "choose_workload",
        "unknown_workload",
        "namespace_unknown",
        "invalid_identity",
    ] {
        assert!(asked.contains(arm), "{arm} missing from {asked}");
    }
    assert!(asked.contains("available: Array<string>"), "{asked}");
    assert!(asked.contains("namespace: string | null"), "{asked}");
    let cr = CrFacts::inline(&cfg);
    for arm in ["found", "missing", "failed"] {
        assert!(cr.contains(arm), "{arm} missing from {cr}");
    }
    assert!(cr.contains("phase: string | null"), "{cr}");
    // WI-1120: the pin and image facts ride the found arm as OPTIONAL fields — absent on
    // old answers, never defaulted to a word.
    assert!(cr.contains("pin?: ImagePin"), "{cr}");
    assert!(cr.contains("image?: ImageStatus"), "{cr}");
    let pin = ImagePin::inline(&cfg);
    for arm in ["pinned", "not_pinned", "malformed"] {
        assert!(pin.contains(arm), "{arm} missing from {pin}");
    }
    assert!(pin.contains("reference: string"), "{pin}");
    let image = ImageStatus::inline(&cfg);
    assert!(image.contains("tag?: string"), "{image}");
    assert!(image.contains("resolved?: string"), "{image}");
    let status = RegistrationStatus::inline(&cfg);
    // WI-1120: the two revisions, requested and synced, as separate optional facts.
    assert!(status.contains("targetRevision?: string"), "{status}");
    assert!(status.contains("syncRevision?: string"), "{status}");
}

// -------------------------------------------------------------------------------------------
// The logs read's addressing and argv (WI-1061, round 1): directed cases only, argv
// byte-exact — these are the values `app logs` hands `kubectl` today, and the shared rule
// the Desktop will resolve from must reproduce them exactly. No spawn, no cluster: the
// resolution is a pure projection of one Argo CD Application object.

/// A registration for the logs resolution: `names` are the INNER workload names in
/// `status.resources[]` (no per-ref namespace entries), `namespace` the destination
/// namespace — `None` removes the field entirely, an empty string is the field PRESENT
/// but empty (the one state [`LogsResolution::Unplaceable`] is reachable in, since
/// [`apprafter_app_refs`] filters empty namespaces back out of the refs).
fn logs_registration(names: &[&str], namespace: Option<&str>) -> Value {
    let resources: Vec<Value> = names
        .iter()
        .map(|n| json!({ "group": "apprafter.io", "kind": "Application", "name": n }))
        .collect();
    let mut app = json!({
        "metadata": { "name": "shop" },
        "status": { "resources": resources }
    });
    if let Some(ns) = namespace {
        app["spec"]["destination"]["namespace"] = json!(ns);
    }
    app
}

/// The resolution's happy arm, unwrapped: the namespace and the workload names a caller
/// streams.
fn streamed(app: &Value, argo_name: &str, workload: Option<&str>) -> (String, Vec<String>) {
    match resolve_logs_workload(app, argo_name, workload) {
        LogsResolution::Stream {
            namespace,
            workloads,
        } => (namespace, workloads),
        other => panic!("expected a Stream, got {other:?}"),
    }
}

#[test]
fn one_workload_selects_by_equality_and_streams_the_fleets_exact_argv() {
    // N = 1 must be byte-identical to pre-2.27b, order included: the set form would be a
    // gratuitous change to the command every existing user runs, and
    // `--max-log-requests` must not move either.
    let app = logs_registration(&["storefront"], Some("apps"));
    let (namespace, workloads) = streamed(&app, "shop", None);
    assert_eq!(namespace, "apps");
    assert_eq!(workloads, vec!["storefront".to_string()]);
    let args = build_kubectl_logs_args(
        &build_kubectl_logs_target(&workloads, None),
        &namespace,
        true,
        -1,
        None,
    );
    assert_eq!(
        args,
        vec![
            "logs",
            "-l",
            "app.kubernetes.io/name=storefront",
            "-n",
            "apps",
            "-f",
            "--prefix=true",
            "--max-log-requests=10",
        ]
    );
}

#[test]
fn a_bundle_multiplexes_every_workload_into_one_set_based_stream() {
    // The logs decision (ADR 0062): a bundle is deployed together, so its workloads'
    // lines interleave into one story. The set-based selector spans every workload, and
    // the per-workload stream budget scales with it — three workloads get three times
    // kubectl's ceiling, or `-f` on a replicated bundle fails with a flag the CLI does
    // not expose.
    let app = logs_registration(&["api", "web", "worker"], Some("shop"));
    let (namespace, workloads) = streamed(&app, "shop", None);
    assert_eq!(
        namespace, "shop",
        "the namespace is the destination's, not a ref's"
    );
    assert_eq!(workloads, vec!["api", "web", "worker"]);
    let target = build_kubectl_logs_target(&workloads, None);
    assert_eq!(
        target,
        KubectlLogsTarget::Selector {
            selector: "app.kubernetes.io/name in (api,web,worker)".to_string(),
            workloads: 3,
        }
    );
    assert_eq!(
        build_kubectl_logs_args(&target, &namespace, true, -1, None),
        vec![
            "logs",
            "-l",
            "app.kubernetes.io/name in (api,web,worker)",
            "-n",
            "shop",
            "-f",
            "--prefix=true",
            "--max-log-requests=30",
        ]
    );
}

#[test]
fn narrowing_a_bundle_to_one_workload_returns_to_the_equality_selector() {
    // `--workload` resolves ONE inner name, so the selector drops back to the equality
    // form and the stream budget drops back to one workload's — the narrowed read is
    // byte-identical to a single-workload app's.
    let app = logs_registration(&["api", "web", "worker"], Some("shop"));
    let (_, workloads) = streamed(&app, "shop", Some("web"));
    assert_eq!(workloads, vec!["web".to_string()]);
    let target = build_kubectl_logs_target(&workloads, None);
    assert_eq!(
        target,
        KubectlLogsTarget::Selector {
            selector: "app.kubernetes.io/name=web".to_string(),
            workloads: 1,
        }
    );
    assert!(
        build_kubectl_logs_args(&target, "shop", false, -1, None)
            .contains(&"--max-log-requests=10".to_string()),
        "the narrowed read is one workload's stream, budget included"
    );
}

#[test]
fn the_selector_uses_the_inner_workload_name_not_the_argo_parent() {
    // The 2.4g walk bug: Argo CD app "cms" renders an AppRafter Application
    // "landing-cms"; the workload pods carry the operator's
    // `app.kubernetes.io/name=landing-cms` label, NOT the Argo parent name. Selecting
    // by the parent finds no pods.
    let app = json!({
        "metadata": { "name": "cms" },
        "spec": { "destination": { "namespace": "landing" } },
        "status": { "resources": [
            { "group": "apprafter.io", "kind": "Application", "name": "landing-cms" }
        ] }
    });
    let (namespace, workloads) = streamed(&app, "cms", None);
    assert_eq!(namespace, "landing");
    assert_eq!(workloads, vec!["landing-cms".to_string()]);
    assert_eq!(
        build_kubectl_logs_target(&workloads, None),
        KubectlLogsTarget::Selector {
            selector: "app.kubernetes.io/name=landing-cms".to_string(),
            workloads: 1,
        }
    );
}

#[test]
fn a_raw_yaml_registration_falls_back_to_the_resolved_argo_name() {
    // Argo tracks no AppRafter CR at all, so the Argo object's own name is the best
    // selector value available — the RESOLVED `<name>-<env>` when one was passed, never
    // the bare logical name, and never an error: a raw app's logs streamed before
    // bundles existed and must stream still.
    let app = logs_registration(&[], Some("shop-prod"));
    let (namespace, workloads) = streamed(&app, "shop-prod", None);
    assert_eq!(namespace, "shop-prod");
    assert_eq!(workloads, vec!["shop-prod".to_string()]);
    assert_eq!(
        build_kubectl_logs_target(&workloads, None),
        KubectlLogsTarget::Selector {
            selector: "app.kubernetes.io/name=shop-prod".to_string(),
            workloads: 1,
        }
    );
}

#[test]
fn a_pod_overrides_the_selector_at_any_bundle_size() {
    // `--pod` makes the target Pod regardless of how many workloads resolved — a
    // direct pod read is one pod, whatever the bundle holds, and it emits none of the
    // selector-mode-only flags: no `-l`, no `--prefix`, no `--max-log-requests`.
    let trio = vec!["api".to_string(), "web".to_string(), "worker".to_string()];
    let target = build_kubectl_logs_target(&trio, Some("api-7f9c-xyz"));
    assert_eq!(target, KubectlLogsTarget::Pod("api-7f9c-xyz".to_string()));
    assert_eq!(
        build_kubectl_logs_args(&target, "shop", false, 100, Some("web")),
        vec![
            "logs",
            "api-7f9c-xyz",
            "-n",
            "shop",
            "--tail=100",
            "-c",
            "web",
        ]
    );
}

#[test]
fn tail_zero_is_explicit_but_a_negative_tail_omits_the_flag() {
    // `--tail=0` is a real request (from the beginning), while the CLI's no-tail shape
    // is the NEGATIVE sentinel — kubectl's own default. Collapsing either into the
    // other changes what the reader sees.
    let target = build_kubectl_logs_target(&["web".to_string()], None);
    let zero = build_kubectl_logs_args(&target, "apps", false, 0, Some("sidecar"));
    assert_eq!(
        zero,
        vec![
            "logs",
            "-l",
            "app.kubernetes.io/name=web",
            "-n",
            "apps",
            "--tail=0",
            "-c",
            "sidecar",
            "--prefix=true",
            "--max-log-requests=10",
        ]
    );
    let none = build_kubectl_logs_args(&target, "apps", false, -1, None);
    assert!(
        !none.iter().any(|a| a.starts_with("--tail=")),
        "a negative tail is the sentinel for kubectl's own default: {none:?}"
    );
    assert!(!none.contains(&"-f".to_string()), "follow is off: {none:?}");
    assert!(
        !none.iter().any(|a| a == &"-c".to_string()),
        "no container was named: {none:?}"
    );
    assert!(
        none.contains(&"--prefix=true".to_string()),
        "selector mode still names its lines: {none:?}"
    );
}

#[test]
fn a_missing_destination_namespace_refuses_before_resolving_workloads() {
    // The refusal order is the CLI's: with no `spec.destination.namespace` there is
    // nothing to point kubectl at, and that refusal wins even over a `--workload` that
    // would not resolve — the caller hears the namespace problem first.
    let app = logs_registration(&["api", "web"], None);
    assert_eq!(
        resolve_logs_workload(&app, "shop", Some("typo")),
        LogsResolution::NoDestinationNamespace
    );
    assert_eq!(
        resolve_logs_workload(&app, "shop", None),
        LogsResolution::NoDestinationNamespace
    );
}

#[test]
fn an_unknown_workload_names_the_workloads_the_bundle_actually_deploys() {
    // The likeliest cause is a typo, and the candidate list is what corrects it — the
    // names are the bundle's INNER names, in Argo CD's own order.
    let app = logs_registration(&["api", "web", "worker"], Some("shop"));
    assert_eq!(
        resolve_logs_workload(&app, "shop", Some("cms")),
        LogsResolution::UnknownWorkload {
            asked: "cms".to_string(),
            available: vec!["api".to_string(), "web".to_string(), "worker".to_string()],
        }
    );
    // Validated even at N = 1: accepting any name when there is only one workload
    // would let a typo stream a different object than the reader asked for.
    let solo = logs_registration(&["storefront"], Some("apps"));
    assert_eq!(
        resolve_logs_workload(&solo, "shop", Some("shop")),
        LogsResolution::UnknownWorkload {
            asked: "shop".to_string(),
            available: vec!["storefront".to_string()],
        }
    );
}

#[test]
fn a_workload_that_names_no_namespace_is_refused_not_defaulted() {
    // `kubectl -n ""` does not error — it falls through to the kubeconfig's default
    // namespace — so a defaulted placement would stream, silently, whatever shares the
    // name there. The empty destination namespace is the one state a chosen ref can be
    // unnamed in (`apprafter_app_refs` filters the empty string out of its fallback),
    // and the FIRST unnamed workload of a bundle is the one named.
    let solo = logs_registration(&["storefront"], Some(""));
    assert_eq!(
        resolve_logs_workload(&solo, "shop", None),
        LogsResolution::Unplaceable("storefront".to_string())
    );
    let duo = logs_registration(&["api", "web"], Some(""));
    assert_eq!(
        resolve_logs_workload(&duo, "shop", Some("web")),
        LogsResolution::Unplaceable("web".to_string())
    );
    assert_eq!(
        resolve_logs_workload(&duo, "shop", None),
        LogsResolution::Unplaceable("api".to_string())
    );
}

// -------------------------------------------------------------------------------------------
// The open verb's Service facts and port decision (WI-1066): the `kubectl get svc` payload
// parser, the Service selection and the remote-port resolution, asserted as the typed
// answers both clients resolve from. The CLI words each refusal at its own surface (its
// unit tests pin those words byte-for-byte); the Desktop words its own. No kubectl, no
// cluster: fixture JSON in, typed answers out — the same fixture-driven style the CLI's
// pre-move tests used, now pinning the SHARED rule.

/// A `kubectl get svc -o json` payload over the given `(name, ports)` pairs, in list
/// order — the shape [`parse_services`] consumes.
fn svc_payload(services: &[(&str, &[u16])]) -> Value {
    let items: Vec<Value> = services
        .iter()
        .map(|(name, ports)| {
            json!({
                "metadata": { "name": name },
                "spec": { "ports": ports.iter()
                    .map(|p| json!({ "port": p }))
                    .collect::<Vec<Value>>() }
            })
        })
        .collect();
    json!({ "items": items })
}

#[test]
fn parse_services_extracts_names_and_ports_in_list_order() {
    // Two Services, one port each — the happy multi-entry listing, order preserved:
    // the selection's enumeration and the first-port-wins rule both ride on it.
    let payload = svc_payload(&[("landing-web", &[80]), ("landing-cms", &[3000])]);
    let svcs = parse_services(&payload);
    assert_eq!(
        svcs,
        vec![
            ServiceInfo {
                name: "landing-web".into(),
                ports: vec![80],
            },
            ServiceInfo {
                name: "landing-cms".into(),
                ports: vec![3000],
            },
        ]
    );
}

#[test]
fn parse_services_keeps_declared_port_order_for_first_port_wins() {
    // A multi-port Service (http + grpc on one object): the ports list preserves
    // declared order, because `resolve_container_port` defaults to the FIRST entry.
    let payload = svc_payload(&[("api", &[8080, 9090])]);
    assert_eq!(parse_services(&payload)[0].ports, vec![8080, 9090]);
}

#[test]
fn parse_services_drops_unnamed_items_and_keeps_portless_ones() {
    // Shape drift: an item without a name cannot be addressed (`svc/<name>`) and is
    // dropped whole; an item WITH a name but missing or unparseable ports is kept with
    // an EMPTY list — "exists, declares no ports" is a different fact from "does not
    // exist", and the caller words them differently. Non-integer and out-of-`u16` ports
    // are not Service ports; the item survives, the port does not.
    let payload = json!({
        "items": [
            { "spec": { "ports": [{ "port": 80 }] } },            // no name
            { "metadata": { "name": "noports" } },                 // no spec.ports
            { "metadata": { "name": "stringport" },
              "spec": { "ports": [{ "port": "eighty" }] } },       // non-int port
            { "metadata": { "name": "hugeport" },
              "spec": { "ports": [{ "port": 70000 }] } },          // outside u16
            { "metadata": { "name": "ok" },
              "spec": { "ports": [{ "port": 80 }] } }
        ]
    });
    let svcs = parse_services(&payload);
    let names: Vec<&str> = svcs.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["noports", "stringport", "hugeport", "ok"]);
    for svc in &svcs {
        if svc.name != "ok" {
            assert!(svc.ports.is_empty(), "{} must carry no ports", svc.name);
        }
    }
    assert_eq!(svcs[3].ports, vec![80]);
}

#[test]
fn parse_services_answers_an_empty_listing_with_no_facts() {
    // `items: []` and a payload without `items` at all are both simply no Services.
    assert!(parse_services(&json!({ "items": [] })).is_empty());
    assert!(parse_services(&json!({})).is_empty());
}

#[test]
fn a_single_service_is_the_selection_and_composes_with_the_parser() {
    // Exactly one match is the happy arm: `app open` forwards it whole, facts intact.
    let svcs = parse_services(&svc_payload(&[("landing-web", &[80])]));
    assert_eq!(
        select_service(&svcs),
        ServiceSelection::Single(ServiceInfo {
            name: "landing-web".into(),
            ports: vec![80],
        })
    );
}

#[test]
fn an_empty_listing_selects_no_service() {
    // Zero matches is a typed arm, not an error: the caller words the diagnostic (the
    // CLI's names the label value and three causes; Desktop words its own).
    assert_eq!(select_service(&[]), ServiceSelection::NoMatch);
    let empty = parse_services(&json!({ "items": [] }));
    assert_eq!(select_service(&empty), ServiceSelection::NoMatch);
}

#[test]
fn an_ambiguous_listing_carries_every_candidate_in_list_order() {
    // Several matches: every candidate rides along in cluster list order — that order
    // is what a caller's enumeration shows, and dropping any of them would hide a
    // Service the operator could forward manually.
    let svcs = parse_services(&svc_payload(&[("first", &[80]), ("second", &[3000])]));
    match select_service(&svcs) {
        ServiceSelection::Ambiguous(many) => {
            let names: Vec<&str> = many.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, vec!["first", "second"]);
        }
        other => panic!("expected Ambiguous, got {other:?}"),
    }
}

#[test]
fn an_override_port_wins_over_the_services_own_ports() {
    // `--container-port 9090` over a Service declaring 80 and 443: the operator's
    // explicit pin outranks every declared port.
    let svc = ServiceInfo {
        name: "api".into(),
        ports: vec![80, 443],
    };
    assert_eq!(
        resolve_container_port(Some(9090), &svc),
        PortResolution::Port(9090)
    );
}

#[test]
fn without_an_override_the_first_declared_port_is_the_target() {
    // First-port-wins: declared order is load-bearing ([`ServiceInfo::ports`]).
    let svc = ServiceInfo {
        name: "api".into(),
        ports: vec![8080, 9090],
    };
    assert_eq!(
        resolve_container_port(None, &svc),
        PortResolution::Port(8080)
    );
}

#[test]
fn an_override_needs_no_service_ports_but_no_override_has_no_answer() {
    // A Service that declares no ports (headless, or rendered without user-app
    // traffic): an explicit override still pins a port onto it — exactly how an
    // operator forwards such a Service — while without one there is nothing to pick,
    // and the caller words the hint.
    let headless = ServiceInfo {
        name: "headless".into(),
        ports: vec![],
    };
    assert_eq!(
        resolve_container_port(Some(9090), &headless),
        PortResolution::Port(9090)
    );
    assert_eq!(
        resolve_container_port(None, &headless),
        PortResolution::NoPorts
    );
}

// -------------------------------------------------------------------------------------------
// WI-1171 cross-feature regression — the combined registration GET with BOTH accepted
// sources on one tree: a registration OUTSIDE the default AppProject, read through the
// visibility that names it, yields its own multiline ComparisonError, its project,
// source path, health and history; it stays read-only (`operations_eligible` false —
// the default visibility every write verifies is not the one it answers to); a sibling
// outside the read's own project visibility is still filtered out (the scope's rule
// survives beside the diagnostics); and every fact the reads DID answer — the primary's
// own diagnostics and the CR's phase — survives a DENIED subordinate (pods) read, the
// refusal carried as the typed fact, never discarding the page.
#[test]
fn an_out_of_project_registration_reads_its_own_diagnostics_read_only_through_a_denied_pod_read() {
    // The accepted diagnostics fixture (the benign multiline ComparisonError), moved
    // outside the default AppProject and given its own source directory, health and
    // deployment history — all facts of the ONE exact get this read makes.
    let mut app = comparison_error_app();
    app["spec"]["project"] = json!("shop");
    app["spec"]["source"]["path"] = json!("charts/shop");
    app["status"]["health"]["status"] = json!("Healthy");
    app["status"]["history"] = json!([
        { "id": 4, "revision": "rev-4", "deployedAt": "2026-11-28T10:00:00Z" },
        { "id": 5, "revision": "rev-5", "deployedAt": "2026-11-29T10:00:00Z" },
        { "id": 6, "revision": "rev-6", "deployedAt": "2026-11-30T10:00:00Z" },
        { "id": 7, "revision": "rev-7", "deployedAt": "2026-12-01T10:00:00Z" }
    ]);

    // One sibling of the same logical application in ANOTHER project: inside no
    // requested filter, outside THIS read's "shop" visibility — the scope's own
    // allow-list must still drop it beside everything else this answer carries.
    let sibling = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "shop-stage",
            "namespace": "argocd",
            "labels": {
                "apprafter.io/managed-by": "apprafter",
                "apprafter.io/application": "shop"
            }
        },
        "spec": { "project": "ops" }
    });

    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&app).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(serde_json::to_string(&json!({ "items": [sibling] })).unwrap()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): pods is forbidden: User \"golden\" \
                         cannot list resource \"pods\" in the namespace \"team\""
                    .to_string(),
            },
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );

    // The visibility that NAMES the registration (`--project shop`): the drill-in is
    // the scope's own composed read — primary, siblings, child reads, one shape.
    let out = registration_status_with_scope(
        &kube,
        "shop-prod",
        Some("web"),
        &AppListScope::new("shop", false, false),
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is visible to its own project's scope")
    };

    // Read-only: the registration answers outside the default project, so the
    // operations' exact visibility never applies — the wider read never widens it.
    assert!(
        !status.operations_eligible,
        "outside the default project the registration reads read-only"
    );

    // The registration's own diagnostics, off the SAME exact get: project, source
    // directory, health, the folded multiline ComparisonError, the history.
    assert_eq!(status.project.as_deref(), Some("shop"));
    assert_eq!(status.source_path.as_deref(), Some("charts/shop"));
    assert_eq!(status.argo_health.as_deref(), Some("Healthy"));
    let conditions = status.conditions.as_ref().expect("the condition set rides");
    assert_eq!(conditions.dropped, 0);
    assert_eq!(conditions.items.len(), 1);
    assert_eq!(conditions.items[0].type_, "ComparisonError");
    assert!(!conditions.items[0].truncated);
    assert_eq!(
        conditions.items[0].lines,
        vec![
            "::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment".to_string(),
            "  web   declares: production".to_string(),
            "  cms   declares: staging".to_string(),
            String::new(),
            "Remedy: give every workload the same spec.environment, then re-sync.".to_string(),
        ],
        "the failing table and the remedy keep their line structure"
    );
    let history = status.history.as_ref().expect("the history rides");
    assert_eq!(history.len(), 3, "the CLI's same cap of three");
    assert_eq!(history[0].id, Some(7), "newest first");
    assert_eq!(history[0].revision.as_deref(), Some("rev-7"));
    assert_eq!(
        history[0].deployed_at.as_deref(),
        Some("2026-12-01T10:00:00Z"),
        "the cluster's own timestamp, verbatim"
    );

    // The scope's sibling rule survives beside the diagnostics: the same-label sibling
    // in `ops` is outside this read's project visibility and is not surfaced.
    assert_eq!(
        status.siblings,
        SiblingFacts::Listed { rows: Vec::new() },
        "a sibling outside the read's own visibility is filtered out"
    );

    // The known data survives the DENIED subordinate read: the CR answered, the pods'
    // refusal is the typed fact, and the registration facts above all stand.
    let SelectedWorkload::Read { detail } = &status.selected else {
        panic!("the picked workload was descended into")
    };
    assert_eq!(detail.workload.name, "web");
    assert_eq!(
        detail.cr,
        CrFacts::Found {
            phase: Some("Ready".into()),
            pin: Some(ImagePin::NotPinned),
            image: None,
            // The live CR read now always measures the CR's own diagnostics (WI-1159);
            // this bare fixture writes none of them, so the measured answer is the
            // all-absent default — not the OLDER answer's shape (None).
            diagnostics: Some(CrDiagnostics::default()),
        },
        "the CR's own answer survives the pods' denial"
    );
    assert_eq!(
        detail.pods,
        PodFacts::Failed {
            reason: KubeErrorKind::Forbidden
        },
        "the denied pod list is the typed refusal, never a discard"
    );
    kube.assert_all_answered();

    // The wire keeps the multiline remedy whole — no summary line stands in for it.
    let wire = serde_json::to_string(&status).unwrap();
    assert!(
        wire.contains("Remedy: give every workload the same spec.environment, then re-sync."),
        "{wire}"
    );
}

// --- WI-1160: the selected workload's Services, ResourceClaims and secret refs ---------------

/// A Services list payload: one fully-stated Service, one minimal (API defaults apply),
/// one the list answered without a name (not a row).
fn services_payload() -> Value {
    json!({ "items": [
        { "metadata": { "name": "web" },
          "spec": { "type": "LoadBalancer", "clusterIP": "10.0.0.9",
                    "ports": [ { "port": 8080, "protocol": "TCP" },
                               { "port": 9090, "protocol": "UDP" } ] } },
        { "metadata": { "name": "web-headless",
                        "labels": { "app.kubernetes.io/name": "web" } },
          "spec": {} },
        { "spec": { "type": "ClusterIP" } }
    ]})
}

/// A namespace-wide ResourceClaims payload: three claims THIS inner `web` Application
/// owns (stated, minimal, and one holding its not-Ready why), a claim owned by another
/// Application, and one whose owner is not an Application — the last two must not
/// surface.
fn claims_payload() -> Value {
    json!({ "items": [
        { "metadata": { "name": "web-db",
                        "uid": "u-db-1",
                        "ownerReferences": [ { "kind": "Application", "name": "web" } ] },
          "status": { "provider": "pg", "ready": true,
                      "conditions": [ { "type": "Scheduled", "status": "True" },
                                      { "type": "Ready", "status": "True" } ],
                      "connectionSecretRef": "web-db-conn",
                      "capacity": { "usedBytes": 5_368_709_120i64, "capacityBytes": 10_737_418_240i64 } } },
        { "metadata": { "name": "web-cache",
                        "uid": "u-cache-2",
                        "ownerReferences": [ { "kind": "Application", "name": "web" } ] },
          "status": { "instance": "redis-0", "dbnum": 2,
                      "connectionSecretRef": { "name": "web-cache-secret" } },
          "spec": { "size": "1Gi" } },
        { "metadata": { "name": "web-vol",
                        "uid": "u-vol-3",
                        "ownerReferences": [ { "kind": "Application", "name": "web" } ] },
          "status": { "provider": "disk",
                      "conditions": [ { "type": "Ready", "status": "False",
                                        "reason": "CapacityBound",
                                        "message": "waiting on vg capacity; retry token Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1In0.x withheld" },
                                      { "type": "JetstreamBudget", "status": "True",
                                        "message": "budget 80% used; reduce consumers" } ] } },
        { "metadata": { "name": "other-db",
                        "ownerReferences": [ { "kind": "Application", "name": "other" } ] },
          "status": { "provider": "pg", "ready": true } },
        { "metadata": { "name": "orphaned",
                        "ownerReferences": [ { "kind": "Deployment", "name": "web" } ] },
          "status": { "provider": "disk" } }
    ]})
}

/// The inner CR declaring secret bindings: two in `spec.base/env`, one literal and one
/// claim ref that are NOT Secret dependencies, one malformed ref, and one binding in a
/// `prod` environment override.
fn bindings_inner_cr() -> Value {
    json!({
        "apiVersion": "apprafter.io/v1",
        "kind": "Application",
        "metadata": { "name": "web", "namespace": "team" },
        "status": {},
        "spec": {
            "base": { "env": {
                "DATABASE_URL": { "secret": "web-db-conn/url", "value": "CANARY-PLAINTEXT-VALUE" },
                "CACHE_KEY": { "secret": "web-cache-secret/redis-key" },
                "PLAIN": "literal, not a secret",
                "CLAIMED": { "claim": "web-db" },
                "BROKEN": { "secret": "no-slash-escape" }
            } },
            "environments": { "prod": { "env": {
                "STRIPE_KEY": { "secret": "stripe/secret_key" }
            } } }
        }
    })
}

#[test]
fn the_selected_workload_carries_typed_services_claims_and_secret_refs() {
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&bindings_inner_cr()).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(serde_json::to_string(&services_payload()).unwrap()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(serde_json::to_string(&claims_payload()).unwrap()),
        )
        .on_list(
            &events_list("team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = &status.selected else {
        panic!("the pick descends")
    };

    // Services: the cells the CLI's table renders, with the API defaults the cell
    // applies; the nameless row is dropped, never invented.
    let ServiceFacts::Listed { services } = detail.services.as_ref().unwrap() else {
        panic!("the services answered")
    };
    assert_eq!(
        services,
        &vec![
            ServiceFact {
                name: "web".into(),
                type_: "LoadBalancer".into(),
                cluster_ip: "10.0.0.9".into(),
                ports: vec!["8080/TCP".into(), "9090/UDP".into()],
            },
            ServiceFact {
                name: "web-headless".into(),
                type_: "ClusterIP".into(),
                cluster_ip: "-".into(),
                ports: Vec::new(),
            },
        ],
        "{services:?}"
    );

    // Claims: the namespace-wide list narrowed to the claims THIS Application owns,
    // provider/ready/scheduled as separate facts, the connection Secret's NAME only,
    // backing and size the CLI's cell rules moved whole.
    let ClaimFacts::Listed { claims } = detail.claims.as_ref().unwrap() else {
        panic!("the claims answered")
    };
    assert_eq!(
        claims,
        &vec![
            ResourceClaimFact {
                name: "web-db".into(),
                provider: Some("pg".into()),
                ready: Some(true),
                scheduled: true,
                not_ready: None,
                advisories: Vec::new(),
                // The Events read answered empty: no timeout facts, never a guess.
                reconcile_timeout: None,
                secret_ref: Some("web-db-conn".into()),
                backing: None,
                size: Some("5.0 GB / 10 GB (50%)".into()),
            },
            ResourceClaimFact {
                name: "web-cache".into(),
                provider: None,
                // No `status.ready` written: UNAVAILABLE — never a measured false.
                ready: None,
                scheduled: false,
                not_ready: None,
                advisories: Vec::new(),
                reconcile_timeout: None,
                secret_ref: Some("web-cache-secret".into()),
                backing: Some("redis-0 (db 2)".into()),
                size: None,
            },
            ResourceClaimFact {
                name: "web-vol".into(),
                provider: Some("disk".into()),
                ready: None,
                scheduled: false,
                // The CLI's richer why, redacted at this boundary — the token shape is
                // consumed, the reason rides.
                not_ready: Some(ClaimNotReady {
                    reason: "CapacityBound".into(),
                    message: "waiting on vg capacity; retry token Bearer [redacted] withheld"
                        .into(),
                }),
                // The other FIRING condition rides as its own advisory, redacted.
                advisories: vec![ClaimAdvisory {
                    type_: "JetstreamBudget".into(),
                    message: "budget 80% used; reduce consumers".into(),
                }],
                reconcile_timeout: None,
                secret_ref: None,
                backing: None,
                size: None,
            },
        ],
        "{claims:?}"
    );

    // Secret refs: names and scope from the ALREADY-READ CR, in the CLI parser's own
    // order for one Application — the global (namespace, secret, app, env) sort
    // resolves to (secret, env) here; the literal, the claim ref and the malformed ref
    // are not Secret dependencies and do not appear.
    assert_eq!(
        detail.secret_refs.as_ref().unwrap(),
        &vec![
            SecretRefFact {
                env: "STRIPE_KEY".into(),
                secret: "stripe".into(),
                key: "secret_key".into(),
                scope: "prod".into(),
            },
            SecretRefFact {
                env: "CACHE_KEY".into(),
                secret: "web-cache-secret".into(),
                key: "redis-key".into(),
                scope: "base".into(),
            },
            SecretRefFact {
                env: "DATABASE_URL".into(),
                secret: "web-db-conn".into(),
                key: "url".into(),
                scope: "base".into(),
            },
        ],
        "{:?}",
        detail.secret_refs
    );

    // The names cross IPC, a VALUE never does: the fixture CR itself carries a literal
    // value marker beside a binding (synthetic, admission-ignored), and the WHOLE
    // answer's serialized bytes hold the names/key/scope but never that marker — the
    // projection reads the `secret:` ref and nothing else. And no Secret is ever
    // fetched: no argv of this read names the secrets resource at all.
    let wire = serde_json::to_string(&status).unwrap();
    assert!(wire.contains("\"secretRefs\""), "{wire}");
    assert!(wire.contains("DATABASE_URL"), "{wire}");
    assert!(wire.contains("web-db-conn"), "{wire}");
    assert!(
        !wire.contains("CANARY-PLAINTEXT-VALUE"),
        "a value marker crossed: {wire}"
    );
    assert!(
        !kube
            .calls()
            .iter()
            .any(|argv| argv.iter().any(|arg| arg.to_lowercase().contains("secret"))),
        "a Secret read was made: {:?}",
        kube.calls()
    );

    // The Services read asked the workload's OWN selector, and the claims read asked the
    // group-qualified resource namespace-wide, then — claims existing — the Events LIST
    // once: the exact argv, no host probes, no Secret reads: seven reads in all.
    assert_eq!(
        kube.calls(),
        vec![
            named_get_argv("shop-prod"),
            REGISTRATIONS_MANAGED.args(),
            cr_get_argv("web", "team"),
            pods_list("app.kubernetes.io/name=web", "team").args(),
            services_list("app.kubernetes.io/name=web", "team").args(),
            claims_list("team").args(),
            events_list("team").args(),
        ]
    );
    kube.assert_all_answered();
}

#[test]
fn a_denied_services_or_claims_read_is_a_typed_child_failure_that_keeps_every_other_fact() {
    // Both new reads are refused; the CR and the pods answer. Every fact stands: the
    // registration's, the CR's (diagnostics), the pods', and the secret refs projected
    // from the ALREADY-READ CR — the denials are the children's own typed arms, never
    // an all-or-nothing discard.
    let denied = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&bindings_inner_cr()).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): services is forbidden: User \
                         \"golden\" cannot list resource \"services\" in the namespace \
                         \"team\""
                    .to_string(),
            },
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): resourceclaims.apprafter.io is \
                         forbidden: User \"golden\" cannot list resource \
                         \"resourceclaims\" in the namespace \"team\""
                    .to_string(),
            },
        );
    let out = registration_status_with(
        &denied,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = &status.selected else {
        panic!("the pick descends")
    };
    assert_eq!(
        detail.services,
        Some(ServiceFacts::Failed {
            reason: KubeErrorKind::Forbidden
        }),
        "the denied Services list is the typed refusal"
    );
    assert_eq!(
        detail.claims,
        Some(ClaimFacts::Failed {
            reason: KubeErrorKind::Forbidden
        }),
        "the denied claims list is the typed refusal"
    );
    assert_eq!(
        detail.pods,
        PodFacts::Listed { pods: Vec::new() },
        "the answered pods read rides"
    );
    assert!(
        matches!(detail.cr, CrFacts::Found { .. }),
        "the answered CR rides"
    );
    assert_eq!(
        detail.secret_refs.as_ref().map(Vec::len),
        Some(3),
        "the CR's own bindings survive both denials"
    );
    // And none of the refusals' text crosses the wire.
    let wire = serde_json::to_string(&status).unwrap();
    assert!(!wire.contains("cannot list resource"), "{wire}");
    assert!(!wire.contains("Error from server"), "{wire}");
    denied.assert_all_answered();
}

#[test]
fn claim_backing_and_size_cells_keep_the_clis_arms() {
    // Backing: the PVC arm, the jetstream stream count (with its dynamic split), the
    // measured `no streams`, and nothing when no backend is named.
    assert_eq!(
        claim_backing_cell(&json!({ "status": { "volumeClaimRef": "pvc-web-db" } })),
        Some("pvc/pvc-web-db".into())
    );
    assert_eq!(
        claim_backing_cell(&json!({ "status": {
            "streams": { "declared": ["a", "b"], "dynamic": ["c"] } } })),
        Some("3 streams (1 dynamic)".into())
    );
    assert_eq!(
        claim_backing_cell(&json!({ "status": { "streams": {} } })),
        Some("no streams".into()),
        "the empty inventory is the MEASURED answer, not a dash"
    );
    assert_eq!(claim_backing_cell(&json!({ "status": {} })), None);
    // Size: the host-disk label leads with the requested size; pg's bytes; redis's key
    // count; unmeasured stays None.
    assert_eq!(
        claim_size_cell(&json!({
            "spec": { "size": "1Gi" },
            "status": { "capacity": { "usedBytes": 107_374_182,
                                      "capacityBytes": 1_073_741_824,
                                      "scope": "host" } } })),
        Some("1Gi · host disk 10% full".into())
    );
    assert_eq!(
        claim_size_cell(&json!({ "status": { "size": { "bytes": 2_147_483_648i64 } } })),
        Some("2.0 GB".into())
    );
    assert_eq!(
        claim_size_cell(&json!({ "status": { "size": { "keys": 42 } } })),
        Some("42 keys".into())
    );
    assert_eq!(claim_size_cell(&json!({ "status": {} })), None);
}

#[test]
fn the_owner_filter_drops_every_claim_this_application_does_not_own() {
    // The namespace-wide list narrowed client-side: a foreign Application's claim and a
    // non-Application owner are not this workload's claims, in the pure projection too.
    let claims = resource_claim_facts(
        claims_payload().get("items").unwrap().as_array().unwrap(),
        "web",
    );
    assert_eq!(
        claims.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["web-db", "web-cache", "web-vol"]
    );
    assert!(resource_claim_facts(&[], "web").is_empty());
}

#[test]
fn a_workload_detail_without_the_resource_facts_serializes_as_the_old_bytes() {
    // The OLDER answer's shape: no services, claims or secretRefs keys on the wire — a
    // recorded answer predating WI-1160 keeps its bytes, and absence stays absence.
    let detail = WorkloadDetail {
        workload: WorkloadRef {
            namespace: Some("team".into()),
            name: "web".into(),
        },
        cr: CrFacts::Found {
            phase: Some("Ready".into()),
            pin: None,
            image: None,
            diagnostics: None,
        },
        pods: PodFacts::Listed { pods: Vec::new() },
        services: None,
        claims: None,
        secret_refs: None,
    };
    let v = serde_json::to_value(&detail).unwrap();
    for key in ["services", "claims", "secretRefs"] {
        assert!(v.get(key).is_none(), "{key} must be absent: {v}");
    }
}

#[test]
fn the_claims_carry_the_clis_reconcile_verdicts_and_firing_advisories() {
    // WI-400's `Reconcile:` line, typed: the ACTIVE timeout (shown; the operator's
    // remedy), the RESOLVED one (the provisioner wrote the status after the Event —
    // hidden by the CLI, its own arm here) and the STALE one (an earlier object of
    // the same name — hidden too). The advisory is the other FIRING condition, its
    // multiline "; " remedy kept whole for the client to split.
    let events = json!({ "items": [
        { "type": "Warning", "reason": "ReconcileTimedOut",
          "regarding": { "kind": "ResourceClaim", "name": "web-db", "uid": "u-db-1",
                         "apiVersion": "apprafter.io/v1" },
          "reportingController": "apprafter-resourceclaim-provisioner",
          "note": "Reconcile did not finish within 300s",
          "eventTime": "2026-09-01T09:00:00Z" },
        { "type": "Warning", "reason": "ReconcileTimedOut",
          "regarding": { "kind": "ResourceClaim", "name": "web-cache", "uid": "u-cache-2",
                         "apiVersion": "apprafter.io/v1" },
          "reportingController": "apprafter-resourceclaim-provisioner",
          "note": "Reconcile did not finish within 60s",
          "eventTime": "2026-09-01T09:00:00Z" },
        { "type": "Warning", "reason": "ReconcileTimedOut",
          "regarding": { "kind": "ResourceClaim", "name": "web-vol", "uid": "u-OLD",
                         "apiVersion": "apprafter.io/v1" },
          "reportingController": "apprafter-resourceclaim-provisioner",
          "eventTime": "2026-09-01T09:00:00Z" }
    ]});
    // The RESOLVED verdict is only claimable from an answer that CARRIED the claim's
    // managedFields: web-cache's status write under the provisioner's own manager,
    // whole seconds after the Event.
    let mut payload = claims_payload();
    if let Some(items) = payload.pointer_mut("/items").and_then(Value::as_array_mut) {
        for item in items.iter_mut() {
            if item.pointer("/metadata/name").and_then(Value::as_str) == Some("web-cache") {
                item["metadata"]["managedFields"] = json!([
                    { "manager": "resourceclaim-provisioner", "operation": "Update",
                      "subresource": "status", "time": "2026-09-01T09:05:00Z" }
                ]);
            }
        }
    }
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(serde_json::to_string(&payload).unwrap()),
        )
        .on_list(
            &events_list("team"),
            FakeReply::Out(serde_json::to_string(&events).unwrap()),
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = &status.selected else {
        panic!("the pick descends")
    };
    let Some(ClaimFacts::Listed { claims }) = &detail.claims else {
        panic!("the claims answered")
    };
    assert_eq!(
        claims
            .iter()
            .map(|c| (&c.name, &c.reconcile_timeout))
            .collect::<Vec<_>>(),
        vec![
            (
                &"web-db".to_string(),
                &Some(ReconcileTimeoutFact::Active {
                    at: "2026-09-01T09:00:00+00:00".to_string(),
                    deadline_secs: Some(300),
                }),
            ),
            (
                &"web-cache".to_string(),
                &Some(ReconcileTimeoutFact::Resolved),
            ),
            (&"web-vol".to_string(), &Some(ReconcileTimeoutFact::Stale)),
        ],
        "the three verdicts, exactly the CLI's extraction: {claims:?}"
    );
    // The advisory's multiline remedy rides WHOLE (the client splits at "; ").
    let web_vol = claims.iter().find(|c| c.name == "web-vol").unwrap();
    assert_eq!(
        web_vol.advisories,
        vec![ClaimAdvisory {
            type_: "JetstreamBudget".into(),
            message: "budget 80% used; reduce consumers".into(),
        }],
        "{:?}",
        web_vol.advisories
    );
    kube.assert_all_answered();
}

#[test]
fn a_refused_events_read_is_no_timeout_facts_and_never_a_claims_failure() {
    // The CLI's own tolerance: the Events read is context, and failing it must not
    // cost the claims their facts (and must not warn). Every claim's timeout is
    // simply absent — never read as resolved, never as active.
    let kube = FakeKube::new()
        .on_get(
            &named_get("shop-prod"),
            FakeReply::Out(serde_json::to_string(&single_workload_primary()).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_get(
            &cr_get("web", "team"),
            FakeReply::Out(serde_json::to_string(&inner_cr(Some("Ready"))).unwrap()),
        )
        .on_list(
            &pods_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &services_list("app.kubernetes.io/name=web", "team"),
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        )
        .on_list(
            &claims_list("team"),
            FakeReply::Out(serde_json::to_string(&claims_payload()).unwrap()),
        )
        .on_list(
            &events_list("team"),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): events.events.k8s.io is forbidden: \
                         User \"golden\" cannot list resource \"events\" in the namespace \"team\""
                    .to_string(),
            },
        );
    let out = registration_status_with(
        &kube,
        "shop-prod",
        Some("web"),
        "apps",
        false,
        &CancellationToken::new(),
    )
    .expect("the read");
    let NamedRegistration::Found { status } = out else {
        panic!("the registration is there")
    };
    let SelectedWorkload::Read { detail } = &status.selected else {
        panic!("the pick descends")
    };
    let Some(ClaimFacts::Listed { claims }) = &detail.claims else {
        panic!("the claims answered")
    };
    assert_eq!(claims.len(), 3);
    assert!(
        claims.iter().all(|c| c.reconcile_timeout.is_none()),
        "no timeout facts: {claims:?}"
    );
    // The claims facts themselves all stand.
    assert_eq!(claims[0].provider.as_deref(), Some("pg"));
    assert_eq!(claims[0].secret_ref.as_deref(), Some("web-db-conn"));
    kube.assert_all_answered();
}
