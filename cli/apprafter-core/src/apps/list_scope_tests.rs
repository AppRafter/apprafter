// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Applications list scope's own proofs (WI-1158): the canonical identity (one
//! spelling per visibility — trimmed, blank-is-default, all-projects pins the ignored
//! project), the default visibility, the list read asking exactly the list its
//! selectors name, and the drill-in carrying the SAME filters — name, project and
//! LABEL scope alike, primary and siblings — while the row's operation eligibility is
//! the read object's own fact, never the scope's. Offline by construction: the cluster
//! is [`FakeKube`], no live application, no host probe.

use serde_json::{json, Value};

use super::list_scope::{AppListScope, DEFAULT_PROJECT};
use super::{
    AppListRow, Health, NamedRegistration, RegistrationStatus, REGISTRATIONS_ALL,
    REGISTRATIONS_MANAGED,
};
use crate::cancel::CancellationToken;
use crate::kube::{FakeKube, FakeReply, KubeGet, KubeScope};
use crate::rollup::ARGOCD_NAMESPACE;

/// A registration in AppProject `project`: managed when `managed` (the apprafter-managed
/// label, a repo URL, one synced Healthy workload, and — when `labelled` — the logical
/// application label), else a raw app with no managed-by label, no AppRafter workload
/// and no application label — the row `--all-managed` adds.
fn registration(name: &str, project: &str, managed: bool) -> Value {
    let mut object = json!({
        "metadata": { "name": name, "namespace": "argocd" },
        "spec": {
            "project": project,
            "destination": { "namespace": format!("{name}-ns") }
        }
    });
    if managed {
        object["metadata"]["labels"] = json!({
            "apprafter.io/managed-by": "apprafter",
            "apprafter.io/application": name.trim_end_matches("-prod").trim_end_matches("-dev"),
        });
        object["spec"]["source"] = json!({ "repoURL": "https://github.com/acme/shop" });
        object["status"] = json!({
            "sync": { "status": "Synced" },
            "health": { "status": "Healthy" },
            "resources": [{
                "group": "apprafter.io",
                "kind": "Application",
                "name": name,
                "namespace": format!("{name}-ns"),
                "health": { "status": "Healthy" }
            }]
        });
    }
    object
}

/// The whole demo namespace: the default scope's two managed `apps` rows, a managed
/// registration in ANOTHER project, and a raw unmanaged app in `apps`.
fn items() -> Vec<Value> {
    vec![
        registration("web-prod", "apps", true),
        registration("api-prod", "apps", true),
        registration("ops-prod", "ops", true),
        registration("helm-web", "apps", false),
    ]
}

/// The whole demo namespace, server-realistically: the MANAGED selector's argv answers
/// the three managed registrations (a label selector cannot return the unlabelled raw
/// app), the unfiltered argv answers everything, and the exact-object GETs answer each
/// object by name — with the managed bundles' child reads (inner CR and pod list)
/// answered too, so a drill-in runs to its end. One mini-cluster for the scope tests.
fn demo_kube() -> FakeKube {
    let managed_body = serde_json::to_string(&json!({
        "items": [
            registration("web-prod", "apps", true),
            registration("api-prod", "apps", true),
            registration("ops-prod", "ops", true),
        ]
    }))
    .unwrap();
    let all_body = serde_json::to_string(&json!({ "items": items() })).unwrap();
    let empty = r#"{"items": []}"#.to_string();
    let mut kube = FakeKube::new()
        .on_list(&REGISTRATIONS_MANAGED, FakeReply::Out(managed_body))
        .on_list(&REGISTRATIONS_ALL, FakeReply::Out(all_body));
    for name in ["web-prod", "api-prod", "ops-prod", "helm-web"] {
        let project = if name == "ops-prod" { "ops" } else { "apps" };
        kube = kube.on_get(
            &named_get(name),
            FakeReply::Out(
                serde_json::to_string(&registration(name, project, name != "helm-web")).unwrap(),
            ),
        );
    }
    // The managed bundles' child reads: the inner CR is absent (a plain answer the
    // facts survive), the pod list is an honest empty, and the WI-1160 Services and
    // claims lists are honest empties too. (Single-workload drills are the Detail
    // plan — the overview's bulk lists never run here, WI-1161.)
    for name in ["web-prod", "api-prod", "ops-prod"] {
        let namespace = format!("{name}-ns");
        kube = kube
            .on_get(
                &KubeGet {
                    resource: "application.apprafter.io",
                    name: Some(name),
                    scope: KubeScope::Namespace(&namespace),
                },
                FakeReply::Out(String::new()),
            )
            .on_list(
                &crate::kube::KubeList {
                    resource: "pods",
                    selector: &format!("app.kubernetes.io/name={name}"),
                    scope: KubeScope::Namespace(&namespace),
                },
                FakeReply::Out(empty.clone()),
            )
            .on_list(
                &crate::kube::KubeList {
                    resource: "services",
                    selector: &format!("app.kubernetes.io/name={name}"),
                    scope: KubeScope::Namespace(&namespace),
                },
                FakeReply::Out(empty.clone()),
            )
            .on_list(
                &crate::kube::KubeList {
                    resource: "resourceclaim.apprafter.io",
                    selector: "",
                    scope: KubeScope::Namespace(&namespace),
                },
                FakeReply::Out(empty.clone()),
            );
    }
    kube
}

/// The rows' names, in the order the scope's read answered them.
fn names(rows: &[AppListRow]) -> Vec<Option<String>> {
    rows.iter().map(|r| r.name.clone()).collect()
}

/// The exact-object read's GET, and the argv it builds — the shape the drill-in tests
/// assert against (the primary half's one read).
fn named_get(name: &str) -> KubeGet<'_> {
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
        ARGOCD_NAMESPACE,
        "-o",
        "json",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

#[test]
fn the_default_scope_is_the_default_app_list_visibility() {
    let scope = AppListScope::default();
    assert_eq!(scope.project, DEFAULT_PROJECT);
    assert_eq!(scope.project, "apps");
    assert!(!scope.all_projects);
    assert!(!scope.all_managed);
    assert!(scope.is_default(), "the default IS the default");
    // Every one of the three selectors moved is a different visibility, never the
    // default — the fact a client keeps its write controls honest with.
    assert!(!AppListScope::new("ops", false, false).is_default());
    assert!(!AppListScope::new("apps", true, false).is_default());
    assert!(!AppListScope::new("apps", false, true).is_default());
}

#[test]
fn the_scope_is_canonical_one_spelling_per_visibility() {
    // The project is trimmed.
    assert_eq!(
        AppListScope::new(" apps ", false, false),
        AppListScope::default()
    );
    // A blank project is no visibility of its own: the default the CLI's flag carries.
    assert_eq!(AppListScope::new("", false, false), AppListScope::default());
    assert_eq!(AppListScope::new("   ", false, true).project, "apps");
    // While all_projects drops the filter, the project it ignores is pinned, so two
    // spellings of one visibility are one scope — one coalescing identity, never two.
    assert_eq!(
        AppListScope::new("ops", true, false),
        AppListScope::new("apps", true, false)
    );
    assert_eq!(
        AppListScope::new("ops", true, false).project,
        DEFAULT_PROJECT
    );
    // The selectors that DO differ stay different scopes.
    assert_ne!(
        AppListScope::new("ops", false, false),
        AppListScope::default()
    );
    assert_ne!(
        AppListScope::new("apps", false, true),
        AppListScope::new("apps", false, false)
    );
}

#[test]
fn the_scope_read_asks_exactly_the_list_its_selectors_name() {
    // The default: the managed list, filtered to `apps` — the CLI's own default read.
    let kube = demo_kube();
    let rows = AppListScope::default()
        .read(&kube, &CancellationToken::new())
        .expect("the default read");
    assert_eq!(
        names(&rows),
        [Some("web-prod".into()), Some("api-prod".into())]
    );
    assert_eq!(
        kube.calls(),
        vec![REGISTRATIONS_MANAGED.args()],
        "the managed list only"
    );

    // A custom project: still the managed list, filtered to THAT project.
    let kube = demo_kube();
    let rows = AppListScope::new("ops", false, false)
        .read(&kube, &CancellationToken::new())
        .expect("the custom-project read");
    assert_eq!(names(&rows), [Some("ops-prod".into())]);

    // All-projects: still managed-only, no rows dropped.
    let kube = demo_kube();
    let rows = AppListScope::new("ops", true, false)
        .read(&kube, &CancellationToken::new())
        .expect("the all-projects read");
    assert_eq!(
        names(&rows),
        [
            Some("web-prod".into()),
            Some("api-prod".into()),
            Some("ops-prod".into())
        ]
    );
    assert_eq!(kube.calls(), vec![REGISTRATIONS_MANAGED.args()]);

    // Include unmanaged: the label filter is gone, so the raw app arrives — the raw
    // app's own verdict is its registration's, not a bundle fold.
    let kube = demo_kube();
    let rows = AppListScope::new("apps", false, true)
        .read(&kube, &CancellationToken::new())
        .expect("the include-unmanaged read");
    assert_eq!(
        names(&rows),
        [
            Some("web-prod".into()),
            Some("api-prod".into()),
            Some("helm-web".into())
        ]
    );
    assert_eq!(rows[2].health, Health::Registration { status: None });
    assert_eq!(kube.calls(), vec![REGISTRATIONS_ALL.args()]);

    // Everything at once: every registration in the namespace, unfiltered.
    let kube = demo_kube();
    let rows = AppListScope::new("", true, true)
        .read(&kube, &CancellationToken::new())
        .expect("the widest read");
    assert_eq!(rows.len(), 4, "every demo registration");
    assert_eq!(kube.calls(), vec![REGISTRATIONS_ALL.args()]);
    kube.assert_all_answered();
}

#[test]
fn the_scope_status_read_carries_the_same_project_filters() {
    let get = named_get("ops-prod");
    let mut ops = registration("ops-prod", "ops", true);
    // The visibility and sibling-scope facts are the point; with the bundle's
    // resources stripped the drill-in stops at NotSynced and issues no child read.
    ops["status"].as_object_mut().unwrap().remove("resources");

    // Outside the default project, the default scope's drill-in is the honest
    // no-match: the exact GET ran, the visibility check refused, no sibling list.
    let kube = FakeKube::new().on_get(&get, FakeReply::Out(serde_json::to_string(&ops).unwrap()));
    let answer = AppListScope::default()
        .registration_status(&kube, "ops-prod", None, &CancellationToken::new())
        .expect("the default-scope read");
    assert_eq!(answer, NamedRegistration::Missing);
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("ops-prod")],
        "no sibling read for a refused primary"
    );

    // The SAME registration under all-projects is found: same filters as the list
    // that showed it. It is MANAGED but in another AppProject — readable in full,
    // while its operation eligibility stays FALSE: the default writes verify the
    // default project, and a wider read scope never widens them.
    let kube = FakeKube::new()
        .on_get(&get, FakeReply::Out(serde_json::to_string(&ops).unwrap()))
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(r#"{"items": []}"#.to_string()),
        );
    let answer = AppListScope::new("ops", true, false)
        .registration_status(&kube, "ops-prod", None, &CancellationToken::new())
        .expect("the all-projects read");
    let NamedRegistration::Found { status } = answer else {
        panic!("the registration is visible under its own scope")
    };
    let RegistrationStatus {
        row,
        operations_eligible,
        ..
    } = &*status;
    assert_eq!(row.name.as_deref(), Some("ops-prod"));
    assert!(
        !operations_eligible,
        "another project's row reads fine but is not operation-eligible"
    );
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("ops-prod"), REGISTRATIONS_MANAGED.args()],
    );
    kube.assert_all_answered();
}

#[test]
fn a_visible_unmanaged_row_reads_its_own_read_only_details() {
    // `all_managed` widens the LIST and the drill-in with it: a raw app the list
    // answered is NOT a Missing — its exact GET answers its own details, the managed
    // demand dropped by the very scope that surfaced it. It carries no application
    // label, so it has no sibling scope and NO sibling list is issued; and it is not
    // operation-eligible: no managed label, no default visibility, read-only.
    let kube = demo_kube();
    let answer = AppListScope::new("apps", false, true)
        .registration_status(&kube, "helm-web", None, &CancellationToken::new())
        .expect("the unmanaged drill-in");
    let NamedRegistration::Found { status } = answer else {
        panic!("a visible unmanaged row reads its own details")
    };
    let RegistrationStatus {
        row,
        application,
        operations_eligible,
        siblings,
        ..
    } = &*status;
    assert_eq!(row.name.as_deref(), Some("helm-web"));
    assert_eq!(row.health, Health::Registration { status: None });
    assert_eq!(*application, None, "a raw app carries no application label");
    assert!(
        !operations_eligible,
        "read-only: outside the default visibility"
    );
    assert_eq!(
        *siblings,
        super::SiblingFacts::Unlabelled,
        "no sibling list for an unlabelled primary"
    );
    assert_eq!(
        kube.calls(),
        vec![named_get_argv("helm-web")],
        "the exact GET only — no sibling scope exists"
    );
    kube.assert_all_answered();
}

#[test]
fn the_default_scope_stays_strict_and_actionable() {
    // The strict read is unchanged: under the default scope a managed `apps`
    // registration drills in with operation eligibility TRUE — the eligibility is the
    // read object's fact, computed the same whatever scope asked.
    let kube = demo_kube();
    let answer = AppListScope::default()
        .registration_status(&kube, "web-prod", None, &CancellationToken::new())
        .expect("the default drill-in");
    let NamedRegistration::Found { status } = answer else {
        panic!("the managed apps row drills in")
    };
    assert!(
        status.operations_eligible,
        "the previously actionable row is still actionable"
    );

    // …and the same row is actionable when the list is browsed WIDER: eligibility
    // follows the registration, never the scope that surfaced it.
    let kube = demo_kube();
    let answer = AppListScope::new("apps", false, true)
        .registration_status(&kube, "web-prod", None, &CancellationToken::new())
        .expect("the wider-scope drill-in");
    let NamedRegistration::Found { status } = answer else {
        panic!("the managed apps row drills in under the wider scope too")
    };
    assert!(status.operations_eligible);
    kube.assert_all_answered();
}

#[test]
fn the_unlabelled_demand_stays_on_without_the_flag() {
    // Without `all_managed` the label demand is exactly as strict as before: an
    // unmanaged object answers no drill-in, and a name the cluster has never answered
    // is still the honest Missing.
    let kube = demo_kube();
    let answer = AppListScope::default()
        .registration_status(&kube, "helm-web", None, &CancellationToken::new())
        .expect("the strict drill-in");
    assert_eq!(answer, NamedRegistration::Missing);
    assert_eq!(kube.calls(), vec![named_get_argv("helm-web")]);
}

#[test]
fn a_sibling_row_keeps_its_own_argo_health_beside_the_child_rollup() {
    // WI-1161: the per-environment facts name the REGISTRATION's own verdict
    // (`status.health.status`) beside the workload fold — two facts that can disagree.
    // The sibling here is mid-rollout: its children fold `Progressing` while the parent
    // Argo CD has not re-checked and still reads `Healthy`. The row carries BOTH, the
    // own verdict derived from the SAME listed object — no extra GET, no wider read.
    let mut staging = registration("api-staging", "apps", true);
    staging["metadata"]["labels"]["apprafter.io/application"] = json!("api");
    staging["metadata"]["labels"]["apprafter.io/environment"] = json!("staging");
    staging["status"]["health"]["status"] = json!("Healthy");
    staging["status"]["resources"][0]["health"]["status"] = json!("Progressing");
    let mut primary = registration("api-prod", "apps", true);
    primary["metadata"]["labels"]["apprafter.io/application"] = json!("api");
    // The sibling scope is the point: with the primary's resources stripped the drill-in
    // stops at NotSynced and issues no child read.
    primary["status"]
        .as_object_mut()
        .unwrap()
        .remove("resources");
    let body = serde_json::to_string(&json!({ "items": [primary.clone(), staging] })).unwrap();
    let kube = FakeKube::new()
        .on_get(
            &named_get("api-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(&REGISTRATIONS_MANAGED, FakeReply::Out(body));
    let answer = AppListScope::default()
        .registration_status(&kube, "api-prod", None, &CancellationToken::new())
        .expect("the sibling read");
    let NamedRegistration::Found { status } = answer else {
        panic!("the primary is visible")
    };
    let super::SiblingFacts::Listed { rows } = &status.siblings else {
        panic!("the sibling scope answered: {:?}", status.siblings)
    };
    let [sibling] = rows.as_slice() else {
        panic!("one sibling: {rows:?}")
    };
    assert_eq!(sibling.name.as_deref(), Some("api-staging"));
    assert_eq!(
        sibling.argo_health,
        Some("Healthy".into()),
        "the sibling's OWN Argo verdict, not the roll-up arm"
    );
    assert_eq!(
        sibling.health,
        Health::Bundle {
            fold: super::BundleHealth {
                worst: "Progressing".into(),
                worst_count: 1,
                total: 1,
                pinned: 0,
            }
        },
        "the child roll-up stays its own typed fact beside it"
    );
    kube.assert_all_answered();
}

#[test]
fn sibling_reads_follow_the_scopes_own_list_and_filters() {
    // The sibling scope is the LIST's scope, not a fixed one: with `all_managed`, a
    // raw sibling carrying the same application label is listed beside the managed
    // primary — under the strict scope it is invisible to the sibling list.
    let mut raw_sibling = registration("helm-web", "apps", false);
    raw_sibling["metadata"]["labels"] =
        json!({ "apprafter.io/application": "web", "apprafter.io/environment": "raw" });
    let mut primary = registration("web-prod", "apps", true);
    // The sibling scope is the point; with the bundle's resources stripped the
    // drill-in stops at NotSynced and issues no child read.
    primary["status"]
        .as_object_mut()
        .unwrap()
        .remove("resources");
    let body =
        serde_json::to_string(&json!({ "items": [primary.clone(), raw_sibling.clone()] })).unwrap();

    // The wider scope: the sibling list is REGISTRATIONS_ALL filtered to `apps`, so
    // the labelled raw sibling arrives beside the primary.
    let kube = FakeKube::new()
        .on_get(
            &named_get("web-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(&REGISTRATIONS_ALL, FakeReply::Out(body.clone()));
    let answer = AppListScope::new("apps", false, true)
        .registration_status(&kube, "web-prod", None, &CancellationToken::new())
        .expect("the wider-scope sibling read");
    let NamedRegistration::Found { status } = answer else {
        panic!("the primary is visible")
    };
    let super::SiblingFacts::Listed { rows } = &status.siblings else {
        panic!("the sibling scope answered: {:?}", status.siblings)
    };
    assert_eq!(
        names(rows),
        [Some("helm-web".into())],
        "the sibling list keeps the scope's own filters"
    );

    // The strict scope: the SAME cluster answers, but the sibling list is the managed
    // one — and a label selector cannot surface the unlabelled sibling in it.
    let kube = FakeKube::new()
        .on_get(
            &named_get("web-prod"),
            FakeReply::Out(serde_json::to_string(&primary).unwrap()),
        )
        .on_list(
            &REGISTRATIONS_MANAGED,
            FakeReply::Out(serde_json::to_string(&json!({ "items": [primary.clone()] })).unwrap()),
        );
    let answer = AppListScope::default()
        .registration_status(&kube, "web-prod", None, &CancellationToken::new())
        .expect("the strict sibling read");
    let NamedRegistration::Found { status } = answer else {
        panic!("the primary is visible")
    };
    let super::SiblingFacts::Listed { rows } = &status.siblings else {
        panic!("the sibling scope answered: {:?}", status.siblings)
    };
    assert!(
        rows.is_empty(),
        "the managed sibling list cannot surface an unmanaged sibling"
    );
    kube.assert_all_answered();
}
