// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`super::remove`]'s tests: the shared selection and the destructive
//! review (WI-1094), table-tested without a cluster — every fact there is
//! JSON the caller's own pre-flight read could have answered with — and
//! (WI-1096) the read-only prepare over [`FakeKube`], in the module below.

use serde_json::{json, Value};

use super::remove::{
    destructive_review, select_exact, select_logical_group, RemoveReview, RemoveScope,
    RemoveSelection,
};
use crate::op::{ChangeAction, PlanClass};

/// One env-suffixed registration: `name` is the Argo CD `metadata.name`,
/// `application` the logical-app label, `env` the environment label, and
/// `workloads` the AppRafter CRs `status.resources[]` tracks in `shop` —
/// the exact JSON the CLI's selector read answers with.
fn env_registration(name: &str, application: &str, env: Option<&str>, workloads: &[&str]) -> Value {
    let mut labels = json!({ "apprafter.io/application": application });
    if let Some(e) = env {
        labels["apprafter.io/environment"] = json!(e);
    }
    let resources: Vec<Value> = workloads
        .iter()
        .map(|w| {
            json!({ "group": "apprafter.io", "kind": "Application",
                    "version": "v1alpha1", "name": w, "namespace": "shop" })
        })
        .collect();
    json!({
        "metadata": { "name": name, "labels": labels },
        "spec": {
            "destination": { "namespace": "shop" },
            "source": { "repoURL": "https://github.com/acme/shop" },
        },
        "status": { "resources": resources },
    })
}

/// A pre-2.9 registration: no `apprafter.io/application` label at all, so no
/// group selector can reach it — it is addressed by its own name only.
fn unlabelled(name: &str, workloads: &[&str]) -> Value {
    let resources: Vec<Value> = workloads
        .iter()
        .map(|w| {
            json!({ "group": "apprafter.io", "kind": "Application",
                    "version": "v1alpha1", "name": w, "namespace": "shop" })
        })
        .collect();
    json!({
        "metadata": { "name": name },
        "status": { "resources": resources },
    })
}

/// A group of two per-environment deployments of the logical app `web`, as
/// the whole fact list a caller might hold (e.g. the drill-in's sibling read).
fn web_group() -> Vec<Value> {
    vec![
        env_registration("web-dev", "web", Some("dev"), &["web"]),
        env_registration("web-prod", "web", Some("prod"), &["web"]),
    ]
}

/// The selector answer `remove` (no `--env`) hands the selection: the label
/// `apprafter.io/application={name}` built from the EXACT typed string, read
/// over the facts. This is the caller contract `select_logical_group` sits
/// behind — the function never re-checks the label, because the CLI's argv
/// builds the selector from the same string it passes.
fn selector_answer(name: &str, facts: &[Value]) -> Vec<Value> {
    facts
        .iter()
        .filter(|app| {
            app.pointer("/metadata/labels/apprafter.io~1application")
                .and_then(Value::as_str)
                == Some(name)
        })
        .cloned()
        .collect()
}

// -------------------------------------------------------------------------------------------
// The exact (`--env`) scope: one derivation, never a group, never an inference.
// -------------------------------------------------------------------------------------------

#[test]
fn an_exact_selection_names_the_derived_env_registration() {
    // ADR 0044: `<logical>-<env>` is the metadata.name `app add` registered
    // under — the shared derivation, so remove names the object exactly as
    // add created it.
    assert_eq!(
        select_exact("web", "prod"),
        RemoveSelection::Single("web-prod".into())
    );
    // A base-only registration (no env) was created under the bare logical
    // name — but an exact --env selection still derives the env spelling;
    // the caller's pre-flight read is what confirms which exists.
    assert_eq!(
        select_exact("web", "stage"),
        RemoveSelection::Single("web-stage".into())
    );
}

// -------------------------------------------------------------------------------------------
// The logical-group (no `--env`) scope: label match, bare fallback, batch.
// -------------------------------------------------------------------------------------------

#[test]
fn a_single_labelled_match_targets_its_own_registration_name() {
    // INVARIANT: the object's own metadata.name may be `<name>-<env>`.
    // Deleting `<name>` would target an Application that does not exist.
    let facts = vec![env_registration("web-prod", "web", Some("prod"), &["web"])];
    assert_eq!(
        select_logical_group("web", &facts),
        RemoveSelection::Single("web-prod".into())
    );
}

#[test]
fn several_labelled_matches_select_the_whole_group_in_cluster_order() {
    assert_eq!(
        select_logical_group("web", &web_group()),
        RemoveSelection::Batch(vec!["web-dev".into(), "web-prod".into()])
    );
}

#[test]
fn an_empty_group_falls_back_to_the_bare_logical_name() {
    // INVARIANT: a pre-2.9 app carries no `apprafter.io/application` label,
    // so "the selector matched nothing" must not be read as "there is
    // nothing to delete" — the bare logical name is the delete target.
    assert_eq!(
        select_logical_group("web", &[]),
        RemoveSelection::Single("web".into())
    );
    // One entry that carries no name at all is the same arm: nothing the
    // selector answered with can be named, and no other string may be
    // invented.
    let nameless = vec![json!({ "metadata": {} })];
    assert_eq!(
        select_logical_group("web", &nameless),
        RemoveSelection::Single("web".into())
    );
}

#[test]
fn a_nameless_group_entry_is_skipped_rather_than_deleted_blind() {
    // In a batch the selector answered with more than one object, so the
    // NAMED ones are deletable and the nameless one is skipped — never
    // deleted blind.
    let facts = vec![
        env_registration("web-dev", "web", Some("dev"), &["web"]),
        json!({ "metadata": {} }),
    ];
    assert_eq!(
        select_logical_group("web", &facts),
        RemoveSelection::Batch(vec!["web-dev".into()])
    );
}

#[test]
fn removing_web_prod_does_not_inherit_the_web_group() {
    // No hyphen inference. `remove web-prod` (no `--env`) reads the selector
    // `apprafter.io/application=web-prod` — built from the EXACT typed
    // string — which answers nothing, because both registrations carry the
    // `web` label. The bare fallback targets the typed string ALONE: the
    // whole `web` group is never adopted from a string that named one
    // registration.
    let grouped = selector_answer("web-prod", &web_group());
    assert!(grouped.is_empty());
    assert_eq!(
        select_logical_group("web-prod", &grouped),
        RemoveSelection::Single("web-prod".into())
    );
}

#[test]
fn a_workload_name_never_selects_the_registration_that_deploys_it() {
    // ADR 0062 §Addressing. `remove api` reads the selector
    // `apprafter.io/application=api`, which answers nothing — `shop-reg`
    // carries the `shop` label, and `api` is only a workload it deploys. The
    // bare fallback keeps the caller's own string, and `shop-reg` is never
    // adopted: a workload name alone never authorizes deleting the
    // registration that deploys it.
    let facts = vec![env_registration(
        "shop-reg",
        "shop",
        None,
        &["api", "web", "worker"],
    )];
    let grouped = selector_answer("api", &facts);
    assert!(grouped.is_empty());
    assert_eq!(
        select_logical_group("api", &grouped),
        RemoveSelection::Single("api".into())
    );
}

// -------------------------------------------------------------------------------------------
// The review: the destructive preview's shape.
// -------------------------------------------------------------------------------------------

fn planned(review: RemoveReview) -> crate::op::Plan<()> {
    let RemoveReview::Planned { plan } = review else {
        panic!("expected a plan, got {review:?}")
    };
    plan
}

#[test]
fn an_exact_review_is_destructive_and_lists_the_one_registration_and_its_workloads() {
    let facts = vec![env_registration(
        "web-prod",
        "web",
        Some("prod"),
        &["api", "web"],
    )];
    let plan = planned(destructive_review(
        "web-prod",
        &RemoveScope::ExactRegistration {
            registration: "web-prod".into(),
        },
        &facts,
        false,
    ));
    // Destructive class: the whole bundle it deploys goes with the object.
    assert_eq!(plan.class, PlanClass::Destructive);
    assert_eq!(plan.title, "Remove Argo CD Application 'web-prod'");
    // One row per reviewed registration + the cleanup consequence.
    assert_eq!(plan.changes.len(), 2);
    let row = &plan.changes[0];
    assert_eq!(
        (row.kind.as_str(), row.object.as_str(), row.action),
        ("ArgoApplication", "web-prod", ChangeAction::Delete)
    );
    let detail = row.detail.as_deref().unwrap();
    assert!(detail.contains("env: prod"), "{detail}");
    assert!(detail.contains("api (namespace: shop)"), "{detail}");
    assert!(detail.contains("web (namespace: shop)"), "{detail}");
}

#[test]
fn a_group_review_lists_every_env_and_every_workload_not_a_count() {
    // The full reviewed set: two registrations, two environments, three
    // workloads — each row names its own, in the order the facts list them,
    // with the cleanup consequence last.
    let mut facts = web_group();
    facts[1] = env_registration("web-prod", "web", Some("prod"), &["api", "worker"]);
    let plan = planned(destructive_review(
        "web",
        &RemoveScope::LogicalGroup {
            application: "web".into(),
        },
        &facts,
        false,
    ));
    assert_eq!(plan.title, "Remove application 'web' (2 registrations)");
    let objects: Vec<&str> = plan.changes.iter().map(|c| c.object.as_str()).collect();
    // The last row is the cleanup consequence, object = the logical name the
    // caller selected.
    assert_eq!(objects, ["web-dev", "web-prod", "web"]);
    let dev = plan.changes[0].detail.as_deref().unwrap();
    assert!(
        dev.contains("env: dev") && dev.contains("workloads: web"),
        "{dev}"
    );
    let prod = plan.changes[1].detail.as_deref().unwrap();
    assert!(prod.contains("env: prod"), "{prod}");
    assert!(prod.contains("api") && prod.contains("worker"), "{prod}");
}

#[test]
fn an_unsynced_registration_reviews_an_explicit_unknown_never_a_zero() {
    // `status.resources` is absent until Argo CD's first sync: UNMEASURED,
    // which on a destructive preview must say so — a zero would read as
    // "nothing at risk" for an application that is merely new.
    let mut app = env_registration("web-prod", "web", Some("prod"), &["web"]);
    app.as_object_mut().unwrap().remove("status");
    let plan = planned(destructive_review(
        "web-prod",
        &RemoveScope::ExactRegistration {
            registration: "web-prod".into(),
        },
        &[app],
        false,
    ));
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(detail.contains("workloads unknown"), "{detail}");
    assert!(!detail.contains("tracks no workloads"), "{detail}");
}

#[test]
fn a_synced_registration_with_no_workloads_says_so_positively() {
    // A synced registration that tracks nothing: a real look found nothing —
    // a different sentence from "we could not look", never collapsed into it.
    let plan = planned(destructive_review(
        "web-prod",
        &RemoveScope::ExactRegistration {
            registration: "web-prod".into(),
        },
        &[env_registration("web-prod", "web", None, &[])],
        false,
    ));
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(detail.contains("tracks no workloads"), "{detail}");
    assert!(!detail.contains("unknown"), "{detail}");
}

#[test]
fn a_null_or_non_array_resources_field_is_unknown_not_measured_empty() {
    // Only a GENUINE array is a measurement — a real look, possibly one
    // that found nothing. `status.resources` that is absent, null, or not
    // an array is UNMEASURED: the preview says the inventory is not known
    // and does not guess why (unsynced? malformed? — it cannot know), and
    // never lets a malformed answer read as "tracks no workloads".
    let scope = RemoveScope::ExactRegistration {
        registration: "web-prod".into(),
    };
    let detail_for = |resources: Value| {
        let mut app = env_registration("web-prod", "web", Some("prod"), &[]);
        app["status"]["resources"] = resources;
        let plan = planned(destructive_review("web-prod", &scope, &[app], false));
        plan.changes[0].detail.clone().unwrap()
    };
    for shape in [json!(null), json!("pending"), json!({ "a": 1 }), json!(42)] {
        let detail = detail_for(shape);
        assert!(detail.contains("workloads unknown"), "{detail}");
        assert!(
            !detail.contains("tracks no workloads"),
            "malformed resources measured as empty: {detail}"
        );
        // No guessed why: the wording must not claim a cause it cannot
        // know.
        assert!(!detail.contains("has not synced"), "{detail}");
    }
    // The genuine empty array stays the positively-stated measurement.
    let detail = detail_for(json!([]));
    assert!(detail.contains("tracks no workloads"), "{detail}");
    assert!(!detail.contains("unknown"), "{detail}");
}

#[test]
fn a_workload_without_a_resolvable_namespace_is_listed_without_one() {
    // `apprafter_app_refs` reports an unresolvable namespace as absent rather
    // than dropping the entry: it is still a workload about to be destroyed,
    // so it is named — never under a guessed namespace.
    let mut app = env_registration("web-prod", "web", Some("prod"), &["web"]);
    for r in app["status"]["resources"].as_array_mut().unwrap() {
        r.as_object_mut().unwrap().remove("namespace");
    }
    app["spec"]["destination"]["namespace"] = json!(null);
    let plan = planned(destructive_review(
        "web-prod",
        &RemoveScope::ExactRegistration {
            registration: "web-prod".into(),
        },
        &[app],
        false,
    ));
    let detail = plan.changes[0].detail.as_deref().unwrap();
    assert!(detail.contains("workloads: web"), "{detail}");
    assert!(!detail.contains("namespace"), "{detail}");
}

#[test]
fn keep_data_and_a_plain_remove_state_opposite_cleanup_outcomes() {
    // INVARIANT (the CLI's, carried into the review): keep-data strips the
    // cascade finalizer, so the synced resources are RETAINED; a plain
    // remove REQUESTS Argo CD's ordinary cascading cleanup of them. The
    // rows say opposite things about survival.
    let facts = vec![env_registration("web-prod", "web", Some("prod"), &["web"])];
    let scope = RemoveScope::ExactRegistration {
        registration: "web-prod".into(),
    };
    let kept = planned(destructive_review("web-prod", &scope, &facts, true));
    let cleanup = kept.changes.last().unwrap();
    assert_eq!(
        (
            cleanup.kind.as_str(),
            cleanup.object.as_str(),
            cleanup.action
        ),
        ("SyncedResources", "web-prod", ChangeAction::Keep)
    );
    let detail = cleanup.detail.as_deref().unwrap();
    assert!(detail.contains("retained"), "{detail}");
    assert!(!detail.contains("cascading cleanup"), "{detail}");

    let cascaded = planned(destructive_review("web-prod", &scope, &facts, false));
    let cleanup = cascaded.changes.last().unwrap();
    assert_eq!(
        (
            cleanup.kind.as_str(),
            cleanup.object.as_str(),
            cleanup.action
        ),
        ("SyncedResources", "web-prod", ChangeAction::Delete)
    );
    let detail = cleanup.detail.as_deref().unwrap();
    assert!(detail.contains("cascading cleanup"), "{detail}");
    assert!(!detail.contains("retained"), "{detail}");
}

#[test]
fn a_plain_remove_requests_the_cascade_and_never_reports_the_workloads_gone() {
    // The cleanup row runs BEFORE anything is deleted: the plain arm may
    // only say the removal REQUESTS Argo CD's ordinary cascading cleanup —
    // it must not assert the workloads are already or necessarily gone,
    // and the keep-data arm asserts resources, not workload fate.
    let facts = vec![env_registration("web-prod", "web", Some("prod"), &["web"])];
    let scope = RemoveScope::ExactRegistration {
        registration: "web-prod".into(),
    };
    let cascaded = planned(destructive_review("web-prod", &scope, &facts, false));
    let detail = cascaded.changes.last().unwrap().detail.as_deref().unwrap();
    assert!(detail.contains("requests"), "{detail}");
    for gone in [
        "are deleted",
        "are gone",
        "go with",
        "the workloads",
        "workloads among them",
        "prunes",
    ] {
        assert!(!detail.contains(gone), "{gone:?} in {detail}");
    }

    let kept = planned(destructive_review("web-prod", &scope, &facts, true));
    let detail = kept.changes.last().unwrap().detail.as_deref().unwrap();
    for claimed in ["are deleted", "are gone", "go with", "workloads among them"] {
        assert!(!detail.contains(claimed), "{claimed:?} in {detail}");
    }
}

#[test]
fn neither_cleanup_outcome_promises_anything_about_pvcs() {
    // What a cascade does beyond the synced resources is a cluster fact this
    // review has no evidence of: no arm may promise "all deleted" or "all
    // retained" about PVCs.
    let facts = vec![env_registration("web-prod", "web", Some("prod"), &["web"])];
    let scope = RemoveScope::ExactRegistration {
        registration: "web-prod".into(),
    };
    for keep_data in [true, false] {
        let plan = planned(destructive_review("web-prod", &scope, &facts, keep_data));
        let s = serde_json::to_string(&plan).unwrap().to_lowercase();
        assert!(!s.contains("pvc"), "keep_data={keep_data}: {s}");
        assert!(
            !s.contains("persistentvolume"),
            "keep_data={keep_data}: {s}"
        );
    }
}

#[test]
fn the_group_scope_falls_back_to_the_unlabelled_registration_named_exactly() {
    // The pre-2.9 fallback in the review, as in the selection: the label
    // matches nothing, one registration is named exactly `web`, and the
    // review answers with that ONE object — not "nothing to delete".
    let plan = planned(destructive_review(
        "web",
        &RemoveScope::LogicalGroup {
            application: "web".into(),
        },
        &[unlabelled("web", &["web"])],
        false,
    ));
    assert_eq!(plan.title, "Remove application 'web' (1 registration)");
    assert_eq!(plan.changes[0].object, "web");
}

#[test]
fn a_same_named_object_of_another_group_is_never_the_fallback_target() {
    // `web` names an object, but that object carries the logical label of
    // ANOTHER group. The label selector for `web` matched nothing, yet the
    // fallback accepts only an ACTUALLY UNLABELLED registration — a
    // labelled object of another group is neither a `web` member nor a
    // pre-2.9 legacy registration, so nothing is authorized by the string.
    let facts = vec![env_registration("web", "other", Some("prod"), &["web"])];
    let review = destructive_review(
        "web",
        &RemoveScope::LogicalGroup {
            application: "web".into(),
        },
        &facts,
        false,
    );
    assert!(
        matches!(review, RemoveReview::NoTarget { .. }),
        "{review:?}"
    );
}

#[test]
fn matched_but_nameless_rows_never_push_the_review_onto_another_object() {
    // The label DID match — but every matching row is malformed (no
    // `metadata.name`). Falling back to the unlabelled registration that
    // merely shares the name would review, and so invite deleting, an
    // object the scope never answered: the named set stays empty and the
    // caller sees NoTarget.
    let facts = vec![
        json!({ "metadata": { "labels": { "apprafter.io/application": "web" } } }),
        unlabelled("web", &["web"]),
    ];
    let review = destructive_review(
        "web",
        &RemoveScope::LogicalGroup {
            application: "web".into(),
        },
        &facts,
        false,
    );
    assert!(
        matches!(review, RemoveReview::NoTarget { .. }),
        "{review:?}"
    );

    // The same guard with the same-named object labelled into another
    // group: a malformed `web` row must not adopt it either.
    let facts = vec![
        json!({ "metadata": { "labels": { "apprafter.io/application": "web" } } }),
        env_registration("web", "other", Some("prod"), &["web"]),
    ];
    let review = destructive_review(
        "web",
        &RemoveScope::LogicalGroup {
            application: "web".into(),
        },
        &facts,
        false,
    );
    assert!(
        matches!(review, RemoveReview::NoTarget { .. }),
        "{review:?}"
    );
}

#[test]
fn an_exact_scope_no_fact_answers_is_no_target() {
    // `api` names no registration: no plan exists to confirm, and the miss
    // carries the selected string and the scope back so the caller words it.
    let facts = vec![env_registration("shop-reg", "shop", None, &["api"])];
    let scope = RemoveScope::ExactRegistration {
        registration: "api".into(),
    };
    assert_eq!(
        destructive_review("api", &scope, &facts, false),
        RemoveReview::NoTarget {
            selected: "api".into(),
            scope: scope.clone(),
        }
    );
}

#[test]
fn a_workload_name_never_reaches_its_registrations_review() {
    // ADR 0062 §Addressing, at the review: `api` names only a WORKLOAD of
    // `shop-reg`. The group scope's label matches nothing and the bare
    // fallback finds no registration NAMED `api` either — the review is
    // NoTarget, never a plan to delete `shop-reg`, the registration the
    // caller never named.
    let facts = vec![env_registration("shop-reg", "shop", None, &["api", "web"])];
    let review = destructive_review(
        "api",
        &RemoveScope::LogicalGroup {
            application: "api".into(),
        },
        &facts,
        false,
    );
    assert!(
        matches!(review, RemoveReview::NoTarget { .. }),
        "{review:?}"
    );
}

#[test]
fn the_review_serialises_the_plan_and_no_cluster_fact() {
    // IPC boundary: the class, the title, the rows — nothing else. The
    // fixture deliberately carries a repoURL and a full status block to
    // prove neither crosses.
    let facts = vec![env_registration("web-prod", "web", Some("prod"), &["web"])];
    let review = destructive_review(
        "web-prod",
        &RemoveScope::ExactRegistration {
            registration: "web-prod".into(),
        },
        &facts,
        false,
    );
    let v = serde_json::to_value(&review).unwrap();
    let s = v.to_string();
    assert_eq!(v["review"], "planned");
    assert_eq!(v["plan"]["class"], "destructive");
    assert_eq!(v["plan"]["title"], "Remove Argo CD Application 'web-prod'");
    // No execution payload crosses: this slice has nothing to execute.
    assert!(v["plan"].get("payload").is_none());
    assert!(!s.contains("repoURL"), "{s}");
    assert!(!s.contains("github.com"), "{s}");
    // No raw registration JSON rides along — the key, not the word: the
    // cleanup row's detail legitimately says "synced resources".
    assert!(!s.contains("\"resources\""), "{s}");
    assert!(!s.contains("selfHeal"), "{s}");
    assert!(!s.contains("destination"), "{s}");
}

#[test]
fn a_no_target_serialises_its_miss_without_a_plan() {
    let review = RemoveReview::NoTarget {
        selected: "api".into(),
        scope: RemoveScope::LogicalGroup {
            application: "api".into(),
        },
    };
    let v = serde_json::to_value(&review).unwrap();
    assert_eq!(v["review"], "no_target");
    assert_eq!(v["selected"], "api");
    assert_eq!(
        v["scope"],
        json!({ "scope": "logical_group", "application": "api" })
    );
    assert!(v.get("plan").is_none());
}

// -------------------------------------------------------------------------------------------
// The read-only prepare (WI-1096): the shared review connected to a real
// read seam, over [`FakeKube`]. Every read is pinned by its argv; the
// payload is asserted field by field; the wire is asserted to carry the
// review and nothing else.
// -------------------------------------------------------------------------------------------

mod prepare_wi1096 {
    use serde_json::{json, Value};

    use super::super::remove::prepare::{
        prepare_removal, ClaimInventory, DataConsequence, MissingIdentity, NoRemovePlan,
        RemovePrepared, RemoveScopeChoice, WorkloadInventory,
    };
    use super::super::remove::RemoveScope;
    use crate::cancel::CancellationToken;
    use crate::error::CoreError;
    use crate::kube::{FakeKube, FakeReply, KubeGet, KubeList, KubeScope};
    use crate::op::{ChangeAction, PlanClass};
    use crate::target_ref::TargetRef;

    /// A target that exists in a scratch store at resolution time — exactly
    /// how a desktop tab binds its target. The name is deliberately distinct
    /// from every fixture string below, so a wire that leaked the target
    /// could be caught by substring.
    fn target_ref(name: &str) -> TargetRef {
        let dir = tempfile::tempdir().unwrap();
        let ctx =
            crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
        let t = cli_core::target::Target {
            name: name.to_string(),
            config: cli_core::target::TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: cli_core::target::TargetCredentials::default(),
        };
        cli_core::save_target(&ctx.store(), &t).unwrap();
        TargetRef::named(&ctx, name).unwrap()
    }

    /// One visible managed registration the exact GET (or the collection
    /// list) answers with: held identity complete (uid, resourceVersion,
    /// the cascade finalizer), managed and labelled, project `acme`, one
    /// destination namespace, and — for each workload — one
    /// `status.resources[]` entry. `namespace` moves the bundle; extra
    /// declared data kinds ride in `declared`.
    fn held_registration(
        name: &str,
        application: &str,
        env: Option<&str>,
        project: &str,
        workloads: &[(&str, &str)],
        declared: &[(&str, &str)],
    ) -> Value {
        let mut labels = json!({
            "apprafter.io/managed-by": "apprafter",
            "apprafter.io/application": application,
        });
        if let Some(e) = env {
            labels["apprafter.io/environment"] = json!(e);
        }
        let resources: Vec<Value> = workloads
            .iter()
            .map(|(w, ns)| {
                json!({ "group": "apprafter.io", "kind": "Application",
                        "version": "v1alpha1", "name": w, "namespace": ns })
            })
            .chain(declared.iter().map(|(kind, dname)| {
                json!({ "group": "apprafter.io", "kind": kind,
                        "version": "v1alpha1", "name": dname, "namespace": "shop" })
            }))
            .collect();
        json!({
            "metadata": {
                "name": name,
                "uid": format!("uid-{name}"),
                "resourceVersion": format!("rv-{name}"),
                "labels": labels,
                "finalizers": ["resources-finalizer.argocd.argoproj.io/background"],
            },
            "spec": {
                "project": project,
                "destination": { "namespace": "shop" },
                "source": { "repoURL": "https://github.com/acme/shop" },
            },
            "status": { "resources": resources },
        })
    }

    /// A ResourceClaim the operator generated: ownerReferences name the
    /// workload Application CRs that own it, with the FULL owner identity —
    /// the `apprafter.io` apiVersion group, the kind, the name. `api_version`
    /// is a parameter so a test can plant a lookalike owner of another
    /// group.
    fn claim(name: &str, api_version: &str, owners: &[&str]) -> Value {
        json!({
            "metadata": {
                "name": name,
                "namespace": "shop",
                "ownerReferences": owners
                    .iter()
                    .map(|o| json!({ "apiVersion": api_version, "kind": "Application", "name": o }))
                    .collect::<Vec<_>>(),
            },
        })
    }

    /// The EXACT visible read the prepare must make first: the selected
    /// row's own name in Argo CD's namespace.
    fn exact_get_argv(name: &str) -> Vec<String> {
        KubeGet {
            resource: "application.argoproj.io",
            name: Some(name),
            scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
        }
        .args()
    }

    /// The group read the prepare must make: ONE label-selector list built
    /// from the EXACT validated logical label — the CLI's own group read
    /// shape. Argv equality pins both the label (never a hyphen split of the
    /// selected string) and the namespace.
    fn label_list_argv(label: &str) -> Vec<String> {
        KubeList {
            resource: "application.argoproj.io",
            selector: &format!("apprafter.io/application={label}"),
            scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
        }
        .args()
    }

    /// The claim list of one bundle namespace.
    fn claim_list_argv(namespace: &str) -> Vec<String> {
        KubeList {
            resource: "resourceclaim.apprafter.io",
            selector: "",
            scope: KubeScope::Namespace(namespace),
        }
        .args()
    }

    fn not_found(name: &str) -> FakeReply {
        FakeReply::Fail {
            exit: 1,
            stderr: format!(
                "Error from server (NotFound): applications.argoproj.io \"{name}\" not found"
            ),
        }
    }

    fn list_of(items: Vec<Value>) -> FakeReply {
        FakeReply::Out(json!({ "items": items }).to_string())
    }

    fn ready(
        outcome: RemovePrepared,
    ) -> crate::op::Plan<super::super::remove::prepare::RemovePlanPayload> {
        match outcome {
            RemovePrepared::Ready { plan } => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        }
    }

    fn refused(outcome: RemovePrepared) -> NoRemovePlan {
        match outcome {
            RemovePrepared::Refused { why } => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// The exact, single-registration cascade prepare over a fake that
    /// answers only the exact GET — the argv order and count pinned.
    fn exact_cluster(name: &str, app: Value) -> FakeKube {
        FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some(name),
                scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
            },
            FakeReply::Out(app.to_string()),
        )
    }

    /// The exact happy path: ONE read (the exact visible GET), a destructive
    /// plan whose rows are the WI-1094 review's plus the one cascade data
    /// row, and a payload that binds the target, the scope and the whole
    /// held identity. Only reads: the create seam saw nothing.
    #[test]
    fn an_exact_remove_prepares_from_the_actual_object_and_holds_its_identity() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        kube.assert_all_answered();
        // ONE read: the exact visible GET. No collection list, no claim
        // list — a single-workload cascade spends no enumeration, exactly
        // where the CLI spends none.
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
        assert!(kube.creates().is_empty(), "a prepare wrote something");
        let plan = ready(outcome);
        assert_eq!(plan.class, PlanClass::Destructive);
        assert_eq!(plan.title, "Remove Argo CD Application 'web-prod'");
        // The rows: the registration, its cascade data row, the cleanup
        // consequence last.
        assert_eq!(plan.changes.len(), 3);
        let kinds: Vec<&str> = plan.changes.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, ["ArgoApplication", "DataAtRisk", "SyncedResources"]);
        assert_eq!(plan.changes[0].object, "web-prod");
        assert_eq!(plan.changes[0].action, ChangeAction::Delete);
        let data = plan.changes[1].detail.as_deref().unwrap();
        assert!(
            data.contains("the operator-owned claims were not enumerated"),
            "{data}"
        );
        assert_eq!(plan.changes[2].action, ChangeAction::Delete);
        // The payload: exact target, scope, choice, and the whole identity.
        assert_eq!(plan.payload.target.name(), "cluster-x");
        assert_eq!(
            plan.payload.scope,
            RemoveScope::ExactRegistration {
                registration: "web-prod".into()
            }
        );
        assert!(!plan.payload.keep_data);
        assert_eq!(plan.payload.registrations.len(), 1);
        let reg = &plan.payload.registrations[0];
        assert_eq!(reg.identity.name, "web-prod");
        assert_eq!(reg.identity.uid, "uid-web-prod");
        assert_eq!(reg.identity.resource_version, "rv-web-prod");
        assert_eq!(
            reg.identity.finalizers,
            ["resources-finalizer.argocd.argoproj.io/background"]
        );
        assert_eq!(reg.env.as_deref(), Some("prod"));
        let WorkloadInventory::Measured(refs) = &reg.workloads else {
            panic!("a measured bundle read as unknown: {reg:?}")
        };
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].name, "web");
        assert_eq!(refs[0].namespace.as_deref(), Some("shop"));
        match &reg.data {
            DataConsequence::Cascade { declared, claims } => {
                assert!(declared.is_empty());
                assert!(claims.is_none(), "a single-workload bundle was enumerated");
            }
            other => panic!("a cascade read as {other:?}"),
        }
    }

    /// The payload binds the access's own target — two prepares on two
    /// targets hold two different targets, and neither leaks into a wire
    /// (the fixture strings never contain a target name).
    #[test]
    fn the_payload_binds_the_exact_target_the_reads_ran_on() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        for target in ["cluster-x", "cluster-y"] {
            let kube = exact_cluster("web-prod", app.clone());
            let plan = ready(
                prepare_removal(
                    &kube,
                    &target_ref(target),
                    "web-prod",
                    RemoveScopeChoice::ThisRegistration,
                    true,
                    &CancellationToken::new(),
                )
                .expect("the prepare read failed"),
            );
            assert_eq!(plan.payload.target.name(), target);
        }
    }

    /// keep-data: retention starts NO data enumeration — nothing a claim
    /// list could return affects a consequence that says "retained" — and
    /// the plan names no data at all.
    #[test]
    fn keep_data_starts_no_enumeration_and_names_no_data() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop"), ("api", "shop"), ("worker", "stock")],
            &[("SharedVolume", "media")],
        );
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                true,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
        // No DataAtRisk row, and the cleanup consequence flipped to Keep.
        let kinds: Vec<&str> = plan.changes.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, ["ArgoApplication", "SyncedResources"]);
        assert_eq!(plan.changes[1].action, ChangeAction::Keep);
        for reg in &plan.payload.registrations {
            assert_eq!(reg.data, DataConsequence::Retained);
        }
    }

    /// A measured multi-workload cascade enumerates the bundle's OWN claims,
    /// in the bundle's OWN resolved namespaces — one list per namespace,
    /// nothing in a namespace the bundle does not touch, and a neighbour's
    /// claim never adopted by an owner-less match.
    #[test]
    fn a_multi_workload_cascade_enumerates_claims_in_the_bundles_own_namespaces_only() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop"), ("api", "stock")],
            &[("SharedVolume", "media")],
        );
        let kube = exact_cluster("web-prod", app)
            .on_list(
                &KubeList {
                    resource: "resourceclaim.apprafter.io",
                    selector: "",
                    scope: KubeScope::Namespace("shop"),
                },
                list_of(vec![
                    claim("shop-db", "apprafter.io/v1alpha1", &["web"]),
                    claim("neighbour-db", "apprafter.io/v1alpha1", &["other-bundle"]),
                    // An Argo CD owner of the same kind and name is NOT this
                    // bundle's workload: the apiVersion group must match.
                    claim("argo-owned", "argoproj.io/v1alpha1", &["web"]),
                    // `api` is the bundle's STOCK workload: its name owns
                    // nothing in shop, where another bundle's api may live.
                    claim("ghost-db", "apprafter.io/v1alpha1", &["api"]),
                ]),
            )
            // The second bundle namespace answers with a claim owned by the
            // SHOP workload's name: a name never crosses namespaces.
            .on_list(
                &KubeList {
                    resource: "resourceclaim.apprafter.io",
                    selector: "",
                    scope: KubeScope::Namespace("stock"),
                },
                list_of(vec![claim("stock-web", "apprafter.io/v1alpha1", &["web"])]),
            );
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        // One list per resolved bundle namespace, and nothing else.
        assert_eq!(
            kube.calls(),
            [
                exact_get_argv("web-prod"),
                claim_list_argv("shop"),
                claim_list_argv("stock"),
            ]
        );
        let reg = &plan.payload.registrations[0];
        let DataConsequence::Cascade {
            claims: Some(claims),
            ..
        } = &reg.data
        else {
            panic!("a multi-workload cascade was not enumerated: {reg:?}")
        };
        let ClaimInventory::Known(items) = claims else {
            panic!("the enumeration read as unavailable: {claims:?}")
        };
        // The bundle's own claim only: not the neighbour's, not the
        // argoproj-owned lookalike, not a same-named workload's claim from
        // the other namespace of the bundle itself.
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].name, "shop-db");
        assert_eq!(items[0].namespace.as_deref(), Some("shop"));
        // The row names the declared kind and the owned claim, and none of
        // the excluded ones.
        let data = plan.changes[1].detail.as_deref().unwrap();
        assert!(data.contains("SharedVolume media"), "{data}");
        assert!(data.contains("ResourceClaim shop-db"), "{data}");
        for excluded in ["neighbour-db", "argo-owned", "ghost-db", "stock-web"] {
            assert!(!data.contains(excluded), "{excluded} in {data}");
        }
    }

    /// An unavailable enumeration says "could not check" — never an empty
    /// "nothing at risk" — and the KNOWN declared facts stay alongside it.
    #[test]
    fn an_unavailable_enumeration_says_could_not_check_and_keeps_the_known_facts() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop"), ("api", "shop")],
            &[("SharedVolume", "media")],
        );
        let kube = exact_cluster("web-prod", app).on_list(
            &KubeList {
                resource: "resourceclaim.apprafter.io",
                selector: "",
                scope: KubeScope::Namespace("shop"),
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): resourceclaim.apprafter.io is forbidden"
                    .into(),
            },
        );
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        let reg = &plan.payload.registrations[0];
        let DataConsequence::Cascade {
            declared,
            claims: Some(claims),
            ..
        } = &reg.data
        else {
            panic!("a multi-workload cascade was not enumerated: {reg:?}")
        };
        // The declared fact survived the failed read.
        assert_eq!(declared.len(), 1);
        let ClaimInventory::Unavailable { probe } = claims else {
            panic!("a failed enumeration read as known: {claims:?}")
        };
        assert_eq!(probe, "kubectl get resourceclaim.apprafter.io -n shop");
        let data = plan.changes[1].detail.as_deref().unwrap();
        assert!(data.contains("SharedVolume media"), "{data}");
        assert!(data.contains("could NOT be read"), "{data}");
        assert!(
            data.contains("kubectl get resourceclaim.apprafter.io -n shop"),
            "{data}"
        );
    }

    /// A workload whose namespace cannot be resolved ends the enumeration
    /// honestly: an enumeration that silently skipped one workload is
    /// indistinguishable from a complete one, so none is claimed — the probe
    /// names the namespace placeholder, and no namespace was read.
    #[test]
    fn an_unplaceable_workload_enumerates_nothing_and_says_so() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop"), ("api", "shop")],
            &[],
        );
        app["spec"]["destination"]["namespace"] = json!(null);
        for r in app["status"]["resources"].as_array_mut().unwrap() {
            r.as_object_mut().unwrap().remove("namespace");
        }
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
        let reg = &plan.payload.registrations[0];
        let DataConsequence::Cascade {
            claims: Some(claims),
            ..
        } = &reg.data
        else {
            panic!("expected the honest unavailable: {reg:?}")
        };
        let ClaimInventory::Unavailable { probe } = claims else {
            panic!("an unplaceable bundle read as known: {claims:?}")
        };
        assert_eq!(
            probe,
            "kubectl get resourceclaim.apprafter.io -n <namespace>"
        );
    }

    /// Only a GENUINE `status.resources` array is a measurement: an
    /// unmeasured bundle reads UNKNOWN, never a zero, and — with no measured
    /// workload — spends no enumeration either.
    #[test]
    fn an_unmeasured_inventory_is_unknown_and_enumerates_nothing() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app.as_object_mut().unwrap().remove("status");
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
        let reg = &plan.payload.registrations[0];
        assert_eq!(reg.workloads, WorkloadInventory::Unknown);
        let detail = plan.changes[0].detail.as_deref().unwrap();
        assert!(detail.contains("workloads unknown"), "{detail}");
    }

    /// A measured-empty inventory is a positive measurement, and its cascade
    /// data row says exactly what was (not) found — never "nothing at risk"
    /// by implication of an unmade enumeration.
    #[test]
    fn a_measured_empty_inventory_is_a_positive_measurement() {
        let mut app = held_registration("web-prod", "web", Some("prod"), "apps", &[], &[]);
        app["status"]["resources"] = json!([]);
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        let reg = &plan.payload.registrations[0];
        let WorkloadInventory::Measured(refs) = &reg.workloads else {
            panic!("a real empty look read as unknown: {reg:?}")
        };
        assert!(refs.is_empty());
        let detail = plan.changes[0].detail.as_deref().unwrap();
        assert!(detail.contains("tracks no workloads"), "{detail}");
    }

    /// A member missing its UID — or carrying an empty one — cannot sit in a
    /// plan that claims to cover it: the prepare refuses whole. The same for
    /// the resourceVersion, the precondition's freshness fact.
    #[test]
    fn a_registration_missing_uid_or_resource_version_prepares_nothing() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"].as_object_mut().unwrap().remove("uid");
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: Some("web-prod".into()),
                missing: MissingIdentity::Uid,
            }
        );
        assert!(kube.creates().is_empty());

        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"]["resourceVersion"] = json!("");
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: Some("web-prod".into()),
                missing: MissingIdentity::ResourceVersion,
            }
        );
    }

    /// `metadata.finalizers` ABSENT is legitimately empty — a
    /// finalizer-stripped registration deletes without any cascade — and is
    /// held as `[]`, never refused.
    #[test]
    fn an_absent_finalizers_field_is_legitimately_empty() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("finalizers");
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        assert_eq!(
            plan.payload.registrations[0].identity.finalizers,
            [] as [String; 0]
        );
    }

    /// A finalizers answer that is not holdable refuses without a plan: a
    /// non-array (null among them) and an array with mixed element types are
    /// malformed — the executor must compare the held finalizers against the
    /// live object exactly, and a mixed bag is not a fact.
    #[test]
    fn a_malformed_finalizers_answer_prepares_nothing() {
        // A string where the array belongs.
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"]["finalizers"] = json!("resources-finalizer.argocd.argoproj.io/background");
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: Some("web-prod".into()),
                missing: MissingIdentity::Finalizers,
            }
        );

        // A genuine array with a mixed element type: no fact, no plan.
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"]["finalizers"] =
            json!(["resources-finalizer.argocd.argoproj.io/background", true]);
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: Some("web-prod".into()),
                missing: MissingIdentity::Finalizers,
            }
        );
    }

    /// A member whose name is BLANK is as unusable as a missing one: the row
    /// can never be addressed, so it refuses the whole group.
    #[test]
    fn a_blank_member_name_prepares_nothing() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone()).on(
            label_list_argv("web"),
            list_of(vec![
                // Managed, visible, labelled — but no usable name.
                json!({
                    "metadata": {
                        "name": "",
                        "uid": "uid-x",
                        "resourceVersion": "rv-x",
                        "labels": {
                            "apprafter.io/managed-by": "apprafter",
                            "apprafter.io/application": "web",
                        },
                    },
                    "spec": { "project": "apps" },
                }),
                prod,
            ]),
        );
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: None,
                missing: MissingIdentity::Name,
            }
        );
    }

    /// The label answer is a SET: the same registration answered twice makes
    /// the set ambiguous, and a plan over it would double-count a member.
    #[test]
    fn a_duplicate_member_prepares_nothing() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let dev = held_registration(
            "web-dev",
            "web",
            Some("dev"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone()).on(
            label_list_argv("web"),
            list_of(vec![dev.clone(), dev, prod.clone(), prod]),
        );
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::DuplicateMember {
                name: "web-dev".into(),
            }
        );
    }

    /// One unholdable member refuses the WHOLE group: skipping it would
    /// silently omit a member of the set the confirmation claims to cover.
    #[test]
    fn a_group_with_one_unholdable_member_prepares_nothing() {
        let dev = {
            let mut a = held_registration(
                "web-dev",
                "web",
                Some("dev"),
                "apps",
                &[("web", "shop")],
                &[],
            );
            a["metadata"]
                .as_object_mut()
                .unwrap()
                .remove("resourceVersion");
            a
        };
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![dev, prod.clone()]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: Some("web-dev".into()),
                missing: MissingIdentity::ResourceVersion,
            }
        );
    }

    /// A nameless member of the collection's answer refuses the whole group
    /// too — it is never deleted blind and never skipped into a "complete"
    /// reviewed set.
    #[test]
    fn a_nameless_group_member_refuses_the_whole_group() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone()).on(
            label_list_argv("web"),
            list_of(vec![
                // A member of the label's answer that carries the managed
                // label and the fixed visibility (so it passes the scope
                // validation) but no NAME: it can never be addressed, and it
                // is never skipped into a "complete" reviewed set.
                json!({
                    "metadata": { "labels": {
                        "apprafter.io/managed-by": "apprafter",
                        "apprafter.io/application": "web",
                    } },
                    "spec": { "project": "apps" },
                }),
                prod,
            ]),
        );
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnholdableIdentity {
                name: None,
                missing: MissingIdentity::Name,
            }
        );
    }

    /// The group comes from the ACTUAL logical label: `web-prod`'s label is
    /// `web`, so the group is `web` — never a `web-prod` group a hyphen split
    /// would invent, and a same-prefix registration labelled `web-prod` is
    /// never adopted.
    #[test]
    fn a_group_is_derived_from_the_label_never_a_hyphen_split() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let dev = held_registration(
            "web-dev",
            "web",
            Some("dev"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        // The decoy: a MANAGED registration whose label IS the selected
        // string — reachable only by a hyphen split, never by the label. It
        // answers the label selector a split WOULD have built
        // (`apprafter.io/application=web-prod`); the prepare must never
        // query it.
        let decoy = held_registration(
            "web-prod-tools",
            "web-prod",
            None,
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![dev, prod.clone()]))
            .on(label_list_argv("web-prod"), list_of(vec![decoy]));
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::LogicalGroup,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        kube.assert_all_answered();
        assert_eq!(
            kube.calls(),
            [exact_get_argv("web-prod"), label_list_argv("web")]
        );
        assert_eq!(
            plan.payload.scope,
            RemoveScope::LogicalGroup {
                application: "web".into()
            }
        );
        assert_eq!(plan.title, "Remove application 'web' (2 registrations)");
        // The reviewed set: the label's two members, each held whole, in
        // cluster list order — the decoy is nowhere.
        let names: Vec<&str> = plan
            .payload
            .registrations
            .iter()
            .map(|r| r.identity.name.as_str())
            .collect();
        assert_eq!(names, ["web-dev", "web-prod"]);
        assert_eq!(plan.payload.registrations[0].identity.uid, "uid-web-dev");
        assert_eq!(plan.payload.registrations[1].identity.uid, "uid-web-prod");
        // The cleanup consequence's object is the caller-selected string —
        // the selected row's own name, per the WI-1094 contract — while the
        // title names the derived group.
        let objects: Vec<&str> = plan.changes.iter().map(|c| c.object.as_str()).collect();
        assert_eq!(
            objects,
            ["web-dev", "web-dev", "web-prod", "web-prod", "web-prod"]
        );
    }

    /// A label-less (pre-2.9) registration has no derivable group: the
    /// explicit group choice refuses BEFORE any second read — the `web`
    /// group a hyphen split or a same-prefix label would suggest is never
    /// adopted.
    #[test]
    fn a_group_on_a_label_less_registration_is_refused_not_inferred() {
        let mut prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        prod["metadata"]["labels"]
            .as_object_mut()
            .unwrap()
            .remove("apprafter.io/application");
        let kube = exact_cluster("web-prod", prod);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnaddressableGroup {
                selected: "web-prod".into(),
            }
        );
        // No collection list was issued: the group was refused on the label
        // alone.
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
    }

    /// A same-label member OUTSIDE the reviewed scope — here one in another
    /// AppProject — refuses the WHOLE group: a whole-group remove can neither
    /// silently drop it nor reach across the scope to delete it, and the
    /// refusal discloses no identity of the out-of-scope object.
    #[test]
    fn a_cross_scope_group_refuses_whole_without_disclosing_the_member() {
        let dev = held_registration(
            "web-dev",
            "web",
            Some("dev"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "other",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-dev", dev.clone())
            .on(label_list_argv("web"), list_of(vec![dev.clone(), prod]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-dev",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        // No plan exists on any path, and no identity of the out-of-scope
        // member is disclosed: its name and its held facts appear nowhere in
        // the serialised refusal.
        let v = serde_json::to_value(&outcome).unwrap().to_string();
        assert_eq!(
            refused(outcome),
            NoRemovePlan::CrossScopeGroup {
                application: "web".into(),
            }
        );
        assert!(!v.contains("web-prod"), "{v}");
        assert!(!v.contains("uid-web-prod"), "{v}");
    }

    /// A same-label member that is UNMANAGED is exactly as out of scope: the
    /// group refuses whole, disclosing nothing about it — and never includes
    /// a system/unmanaged registration in a destructive plan.
    #[test]
    fn an_unmanaged_same_label_member_refuses_the_group_whole() {
        let dev = held_registration(
            "web-dev",
            "web",
            Some("dev"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let mut foreign = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        foreign["metadata"]["labels"]
            .as_object_mut()
            .unwrap()
            .remove("apprafter.io/managed-by");
        let kube = exact_cluster("web-dev", dev.clone())
            .on(label_list_argv("web"), list_of(vec![dev.clone(), foreign]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-dev",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        let v = serde_json::to_value(&outcome).unwrap().to_string();
        assert_eq!(
            refused(outcome),
            NoRemovePlan::CrossScopeGroup {
                application: "web".into(),
            }
        );
        assert!(!v.contains("web-prod"), "{v}");
    }

    /// The label list must agree with the exact GET on the selected member's
    /// IDENTITY, not its name alone: the same name standing there under
    /// another UID — or another resourceVersion — is a replaced or rewritten
    /// object, and only a fresh review may cover it.
    #[test]
    fn a_changed_uid_or_resource_version_in_the_group_list_is_disagreement() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        // Same name, ANOTHER uid: the exact GET's object was replaced.
        let mut replaced = prod.clone();
        replaced["metadata"]["uid"] = json!("uid-replaced");
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![replaced]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::GroupDisagrees {
                application: "web".into(),
                selected: "web-prod".into(),
            }
        );

        // Same name, same uid, ANOTHER resourceVersion: the object moved
        // under the review.
        let mut rewritten = prod;
        rewritten["metadata"]["resourceVersion"] = json!("rv-9999");
        let kube = exact_cluster(
            "web-prod",
            held_registration(
                "web-prod",
                "web",
                Some("prod"),
                "apps",
                &[("web", "shop")],
                &[],
            ),
        )
        .on(label_list_argv("web"), list_of(vec![rewritten]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::GroupDisagrees {
                application: "web".into(),
                selected: "web-prod".into(),
            }
        );
    }

    /// A collection answer that does not contain the row the exact read just
    /// answered disagrees with it: a plan here would silently omit the
    /// selected member, so nothing is prepared.
    #[test]
    fn a_disagreeing_collection_answer_refuses_rather_than_omits_the_selected_row() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod).on(label_list_argv("web"), list_of(vec![]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::GroupDisagrees {
                application: "web".into(),
                selected: "web-prod".into(),
            }
        );
    }

    /// Unknown, foreign and lookalike names prepare nothing: absent, unmanaged
    /// and differently-named answers are one `Missing`, and a blank selection
    /// is refused before the cluster is asked at all.
    #[test]
    fn an_unknown_foreign_or_blank_selection_prepares_nothing() {
        // Absent.
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("api"),
                scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
            },
            not_found("api"),
        );
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "api",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::Missing {
                selected: "api".into(),
            }
        );

        // Foreign: the object there carries no managed label — not a row of
        // the visible collection, never reviewed.
        let foreign = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let mut foreign = foreign;
        foreign["metadata"]["labels"]
            .as_object_mut()
            .unwrap()
            .remove("apprafter.io/managed-by");
        let kube = exact_cluster("web-prod", foreign);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::Missing {
                selected: "web-prod".into(),
            }
        );

        // Lookalike: the object under the exact name answers with ANOTHER
        // object's identity — one `Missing`, no facts ride along.
        let other = held_registration("shop-reg", "shop", None, "apps", &[("web", "shop")], &[]);
        let kube = exact_cluster("web-prod", other);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::Missing {
                selected: "web-prod".into(),
            }
        );

        // Blank: refused before anything is asked.
        let kube = FakeKube::new();
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "   ",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::InvalidName { name: "".into() }
        );
        assert!(kube.calls().is_empty());
        kube.assert_all_answered();
    }

    /// A cancel that landed before the prepare is the typed error, and asks
    /// nothing.
    #[test]
    fn a_cancel_before_the_prepare_asks_nothing() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", app);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &cancel,
        );
        assert!(matches!(outcome, Err(CoreError::Cancelled)), "{outcome:?}");
        assert!(kube.calls().is_empty());
        assert!(kube.creates().is_empty());
    }

    /// The wire shows the review and never the payload: no uid,
    /// resourceVersion, finalizer, ownerReference, raw status or repo URL
    /// crosses, and no payload key exists — the held identities stay
    /// Rust-side for the executor alone.
    #[test]
    fn the_wire_shows_the_review_and_never_the_payload() {
        let app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop"), ("api", "shop")],
            &[("SharedVolume", "media")],
        );
        let kube = exact_cluster("web-prod", app).on_list(
            &KubeList {
                resource: "resourceclaim.apprafter.io",
                selector: "",
                scope: KubeScope::Namespace("shop"),
            },
            list_of(vec![claim("shop-db", "apprafter.io/v1alpha1", &["web"])]),
        );
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        let v = serde_json::to_value(&outcome).unwrap();
        let s = v.to_string();
        assert_eq!(v["prepare"], "ready");
        assert_eq!(v["plan"]["class"], "destructive");
        // Nothing secret-bearing, raw or identity-bearing crosses.
        for leaked in [
            "uid-web-prod",
            "rv-web-prod",
            "resourceVersion",
            "finalizers",
            "resources-finalizer",
            "ownerReferences",
            "repoURL",
            "github.com",
            "\"resources\"",
            "\"status\"",
        ] {
            assert!(!s.contains(leaked), "{leaked} crossed the wire: {s}");
        }
        assert!(v["plan"].get("payload").is_none());
        // The displayed data row is the words, not the objects: the declared
        // kind and the probe-less known facts only.
        let data = v["plan"]["changes"][1]["detail"].as_str().unwrap();
        assert!(data.contains("SharedVolume media"), "{data}");
    }

    /// A refusal serialises its miss — the typed why, nothing else.
    #[test]
    fn a_refusal_serialises_its_miss() {
        let why = NoRemovePlan::Missing {
            selected: "api".into(),
        };
        let v = serde_json::to_value(RemovePrepared::Refused { why }).unwrap();
        assert_eq!(v["prepare"], "refused");
        assert_eq!(v["why"], json!({ "why": "missing", "selected": "api" }));
    }

    /// The derived logical label is held to the selector-value rule BEFORE
    /// the group is listed: a label the selector cannot carry refuses the
    /// group without a second read — never a malformed or silently-
    /// unmatching selector.
    #[test]
    fn an_unselectorable_label_is_refused_before_the_list() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        // A comma is legal in a k8s ANNOTATION and fatal in a selector: the
        // exact GET answers it, the group list must never be built from it.
        app["metadata"]["labels"]["apprafter.io/application"] = json!("web,x");
        let kube = exact_cluster("web-prod", app);
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::UnaddressableGroup {
                selected: "web-prod".into(),
            }
        );
        // Only the exact GET ran: no selector was ever built.
        assert_eq!(kube.calls(), [exact_get_argv("web-prod")]);
    }

    /// A member of the label answer that does not carry the derived label
    /// EXACTLY (the selector's own semantics re-checked on each returned
    /// object) is out of scope: the whole group refuses, disclosing no
    /// identity of the mismatched object, and no plan exists — a mismatched
    /// member can never sit in the private deletion set while the visible
    /// rows stay clean.
    #[test]
    fn a_mismatched_label_member_refuses_the_whole_group_without_disclosure() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        // Managed, visible — but labelled into ANOTHER group. A fabricated
        // or drifted selector answer can carry it; the prepare must not.
        let stray = held_registration("web-old", "web-old", None, "apps", &[("web", "shop")], &[]);
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![prod.clone(), stray]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        // No plan on any path, then no disclosure of the foreign identity.
        let v = serde_json::to_value(&outcome).unwrap().to_string();
        assert!(!v.contains("web-old"), "{v}");
        assert!(!v.contains("uid-web-old"), "{v}");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::CrossScopeGroup {
                application: "web".into(),
            }
        );
    }

    /// The degenerate shape: the member CARRYING THE SELECTED NAME arrives
    /// in the list answer with NO logical label at all. The visible review's
    /// own rule would drop it (label filter empty; the pre-2.9 fallback
    /// keyed on name == label misses too) while the held set would keep it —
    /// exactly the review/payload divergence the lattice refuses: the whole
    /// group refuses, no plan, no held-fact disclosure.
    #[test]
    fn an_unlabelled_list_member_refuses_the_whole_group() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let mut unlabelled = prod.clone();
        unlabelled["metadata"]["labels"]
            .as_object_mut()
            .unwrap()
            .remove("apprafter.io/application");
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![prod, unlabelled]));
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::LogicalGroup,
            false,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        let v = serde_json::to_value(&outcome).unwrap().to_string();
        assert_eq!(
            refused(outcome),
            NoRemovePlan::CrossScopeGroup {
                application: "web".into(),
            }
        );
        assert!(!v.contains("uid-web-prod"), "held facts leaked: {v}");
    }

    /// The visible rows and the held set can never disagree silently: the
    /// plan's registration rows name EXACTLY the payload's held identities,
    /// in order, with the cleanup consequence last.
    #[test]
    fn the_visible_rows_name_exactly_the_held_registrations() {
        let prod = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let dev = held_registration(
            "web-dev",
            "web",
            Some("dev"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        let kube = exact_cluster("web-prod", prod.clone())
            .on(label_list_argv("web"), list_of(vec![dev, prod.clone()]));
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::LogicalGroup,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        let held: Vec<&str> = plan
            .payload
            .registrations
            .iter()
            .map(|r| r.identity.name.as_str())
            .collect();
        let visible: Vec<&str> = plan
            .changes
            .iter()
            .filter(|c| c.kind == "ArgoApplication")
            .map(|c| c.object.as_str())
            .collect();
        assert_eq!(visible, held);
        assert_eq!(held, ["web-dev", "web-prod"]);
        // The cleanup consequence stays last.
        assert_eq!(plan.changes.last().unwrap().kind, "SyncedResources");
    }

    /// keep-data clears EVERY finalizer, so a reviewed registration carrying
    /// a finalizer that is not Argo CD's cascade one refuses the keep-data
    /// prepare — naming the member and the nonstandard finalizers, never
    /// implying only an Argo finalizer changes. A plain remove deletes WITH
    /// the finalizers in place and prepares fine.
    #[test]
    fn keep_data_refuses_to_clear_nonstandard_finalizers() {
        let mut app = held_registration(
            "web-prod",
            "web",
            Some("prod"),
            "apps",
            &[("web", "shop")],
            &[],
        );
        app["metadata"]["finalizers"] = json!([
            "resources-finalizer.argocd.argoproj.io/background",
            "example.com/protect",
            "resources-finalizer.argocd.argoproj.io/export-complete",
        ]);
        // keep-data: refused, naming the member and the foreign finalizer.
        let kube = exact_cluster("web-prod", app.clone());
        let outcome = prepare_removal(
            &kube,
            &target_ref("cluster-x"),
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
            &CancellationToken::new(),
        )
        .expect("the prepare read failed");
        // The refusal names the nonstandard finalizer (the operator's own
        // object), so the next step is explicit.
        let v = serde_json::to_value(&outcome).unwrap().to_string();
        assert!(v.contains("example.com/protect"), "{v}");
        assert_eq!(
            refused(outcome),
            NoRemovePlan::ForeignFinalizer {
                registration: "web-prod".into(),
                finalizers: vec![
                    "example.com/protect".into(),
                    "resources-finalizer.argocd.argoproj.io/export-complete".into(),
                ],
            }
        );

        // A plain remove strips nothing and prepares from the same facts.
        let kube = exact_cluster("web-prod", app);
        let plan = ready(
            prepare_removal(
                &kube,
                &target_ref("cluster-x"),
                "web-prod",
                RemoveScopeChoice::ThisRegistration,
                false,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed"),
        );
        assert_eq!(
            plan.payload.registrations[0].identity.finalizers,
            [
                "resources-finalizer.argocd.argoproj.io/background",
                "example.com/protect",
                "resources-finalizer.argocd.argoproj.io/export-complete"
            ]
        );
    }
}

// -------------------------------------------------------------------------------------------
// The confirmed execute (WI-1097): the accepted prepare's ready plan over a
// recording substitute of the [`KubeRemove`] seam — the fresh re-verification
// before any write, the held (displayed) order, the patch receipt's own fresh
// identity, and the stop that names what was attempted and what was not.
// -------------------------------------------------------------------------------------------

mod execute_wi1097 {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::{json, Value};

    use super::super::remove::execute::{
        execute_removal, DeleteFact, FinalizersFact, NoRemoveExecution, RemovalReceipt,
        RemoveApplied,
    };
    use super::super::remove::prepare::{
        prepare_removal, RemovePlanPayload, RemovePrepared, RemoveScopeChoice,
    };
    use crate::cancel::CancellationToken;
    use crate::error::{CoreError, CoreResult};
    use crate::kube::remove::{KubeDeleted, KubeFinalizersPatched, KubeRemove};
    use crate::kube::{FakeKube, FakeReply, Kube, KubeErrorKind, KubeGet, KubeList, KubeScope};
    use crate::op::Plan;
    use crate::target_ref::TargetRef;

    /// A target that exists in a scratch store at resolution time — exactly
    /// how a desktop tab binds its target. Two distinct names let a case
    /// carry a plan across accesses.
    fn target_ref(name: &str) -> TargetRef {
        let dir = tempfile::tempdir().unwrap();
        let ctx =
            crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
        let t = cli_core::target::Target {
            name: name.to_string(),
            config: cli_core::target::TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: cli_core::target::TargetCredentials::default(),
        };
        cli_core::save_target(&ctx.store(), &t).unwrap();
        TargetRef::named(&ctx, name).unwrap()
    }

    /// One visible managed registration: held identity complete (uid,
    /// resourceVersion, the cascade finalizer), managed and labelled, project
    /// `apps`, one destination namespace, one workload per entry.
    fn registration(name: &str, application: &str, env: Option<&str>, workloads: &[&str]) -> Value {
        let mut labels = json!({
            "apprafter.io/managed-by": "apprafter",
            "apprafter.io/application": application,
        });
        if let Some(e) = env {
            labels["apprafter.io/environment"] = json!(e);
        }
        let resources: Vec<Value> = workloads
            .iter()
            .map(|w| {
                json!({ "group": "apprafter.io", "kind": "Application",
                        "version": "v1alpha1", "name": w, "namespace": "shop" })
            })
            .collect();
        json!({
            "metadata": {
                "name": name,
                "uid": format!("uid-{name}"),
                "resourceVersion": format!("rv-{name}"),
                "labels": labels,
                "finalizers": ["resources-finalizer.argocd.argoproj.io/background"],
            },
            "spec": {
                "project": "apps",
                "destination": { "namespace": "shop" },
                "source": { "repoURL": "https://github.com/acme/shop" },
            },
            "status": { "resources": resources },
        })
    }

    /// The same registration, finalizer-free — the reviewed EMPTY array the
    /// keep-data path must delete on directly, without a patch.
    fn unfinalized(mut app: Value) -> Value {
        app["metadata"]["finalizers"] = json!([]);
        app
    }

    fn label_list_argv(label: &str) -> Vec<String> {
        KubeList {
            resource: "application.argoproj.io",
            selector: &format!("apprafter.io/application={label}"),
            scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
        }
        .args()
    }

    fn list_of(items: Vec<Value>) -> FakeReply {
        FakeReply::Out(json!({ "items": items }).to_string())
    }

    /// One recorded conditional delete: the FULL identity the executor asked
    /// for — a case asserts the receipt's fresh resourceVersion against it,
    /// never a reused reviewed one.
    #[derive(Debug, Clone)]
    struct DeleteCall {
        name: String,
        uid: String,
        resource_version: String,
    }

    /// One recorded conditional finalizer patch: the exact reviewed array the
    /// executor asked to clear.
    #[derive(Debug, Clone)]
    struct PatchCall {
        name: String,
        uid: String,
        resource_version: String,
        finalizers: Vec<String>,
    }

    /// The recording substitute of the [`KubeRemove`] seam — the ONE narrow
    /// DI seam this slice keeps, never a parallel manager: the READS go to a
    /// real [`FakeKube`], so a re-verification answers exactly the argv the
    /// prepare builds; every WRITE is recorded with its full requested
    /// identity before the queued verdict answers, and an unscripted write
    /// PANICS — an unexpected write must fail the case loudly, never silently.
    /// The journal keeps one ordered trace of every read and write, so a case
    /// proves the fresh reads ran before the first write. A plan is prepared
    /// on one rig and executed on another: two instances ARE the world moving
    /// between the review and the confirm.
    struct RemoveRig {
        reads: FakeKube,
        journal: Mutex<Vec<String>>,
        deletes: Mutex<Vec<DeleteCall>>,
        patches: Mutex<Vec<PatchCall>>,
        delete_verdicts: Mutex<VecDeque<CoreResult<KubeDeleted>>>,
        patch_verdicts: Mutex<VecDeque<CoreResult<KubeFinalizersPatched>>>,
        /// The token to cancel during this registration's delete — the
        /// deterministic mid-run cancel (no timing, no polling, GOTCHA-332).
        trip_cancel_on: Mutex<Option<(String, CancellationToken)>>,
    }

    impl RemoveRig {
        fn new(reads: FakeKube) -> Self {
            Self {
                reads,
                journal: Mutex::new(Vec::new()),
                deletes: Mutex::new(Vec::new()),
                patches: Mutex::new(Vec::new()),
                delete_verdicts: Mutex::new(VecDeque::new()),
                patch_verdicts: Mutex::new(VecDeque::new()),
                trip_cancel_on: Mutex::new(None),
            }
        }

        fn queue_delete(&self, verdict: CoreResult<KubeDeleted>) {
            self.delete_verdicts.lock().unwrap().push_back(verdict);
        }

        fn queue_patch(&self, verdict: CoreResult<KubeFinalizersPatched>) {
            self.patch_verdicts.lock().unwrap().push_back(verdict);
        }

        fn note(&self, entry: String) {
            self.journal.lock().unwrap().push(entry);
        }

        fn trace(&self) -> Vec<String> {
            self.journal.lock().unwrap().clone()
        }

        fn delete_calls(&self) -> Vec<DeleteCall> {
            self.deletes.lock().unwrap().clone()
        }

        fn patch_calls(&self) -> Vec<PatchCall> {
            self.patches.lock().unwrap().clone()
        }

        /// The confirmed plan, prepared FOR REAL over this rig's own reads —
        /// never hand-built, so the payload is exactly what a caller holds.
        fn prepared(
            &self,
            target: &TargetRef,
            selected: &str,
            choice: RemoveScopeChoice,
            keep_data: bool,
        ) -> Plan<RemovePlanPayload> {
            match prepare_removal(
                self,
                target,
                selected,
                choice,
                keep_data,
                &CancellationToken::new(),
            )
            .expect("the prepare read failed")
            {
                RemovePrepared::Ready { plan } => plan,
                other => panic!("expected a ready plan, got {other:?}"),
            }
        }

        fn executed(
            &self,
            target: &TargetRef,
            plan: Plan<RemovePlanPayload>,
            cancel: &CancellationToken,
        ) -> CoreResult<RemoveApplied> {
            execute_removal(self, target, plan, cancel)
        }
    }

    impl Kube for RemoveRig {
        fn server_version(
            &self,
            cancel: &CancellationToken,
        ) -> CoreResult<crate::kube::KubeVersion> {
            let v = self.reads.server_version(cancel);
            self.note("read".into());
            v
        }

        fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
            let v = self.reads.get(q, cancel);
            self.note("read".into());
            v
        }

        fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
            let v = self.reads.list(q, cancel);
            self.note("read".into());
            v
        }

        fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
            let v = self.reads.raw(path, cancel);
            self.note("read".into());
            v
        }
    }

    impl KubeRemove for RemoveRig {
        fn delete_application(
            &self,
            name: &str,
            uid: &str,
            resource_version: &str,
            _cancel: &CancellationToken,
        ) -> CoreResult<KubeDeleted> {
            self.deletes.lock().unwrap().push(DeleteCall {
                name: name.to_string(),
                uid: uid.to_string(),
                resource_version: resource_version.to_string(),
            });
            self.note(format!("delete {name} {uid} {resource_version}"));
            if let Some((trip, token)) = self.trip_cancel_on.lock().unwrap().clone() {
                if trip == name {
                    token.cancel();
                }
            }
            self.delete_verdicts
                .lock()
                .unwrap()
                .pop_front()
                .expect("a delete was dispatched with no scripted verdict")
        }

        fn remove_finalizers(
            &self,
            name: &str,
            uid: &str,
            resource_version: &str,
            finalizers: &[String],
            _cancel: &CancellationToken,
        ) -> CoreResult<KubeFinalizersPatched> {
            self.patches.lock().unwrap().push(PatchCall {
                name: name.to_string(),
                uid: uid.to_string(),
                resource_version: resource_version.to_string(),
                finalizers: finalizers.to_vec(),
            });
            self.note(format!("patch {name}"));
            self.patch_verdicts
                .lock()
                .unwrap()
                .pop_front()
                .expect("a patch was dispatched with no scripted verdict")
        }
    }

    fn applied(outcome: CoreResult<RemoveApplied>) -> RemoveApplied {
        outcome.expect("the execute failed")
    }

    fn refused(outcome: RemoveApplied) -> NoRemoveExecution {
        match outcome {
            RemoveApplied::Refused { why } => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn receipts(outcome: &RemoveApplied) -> Vec<RemovalReceipt> {
        match outcome {
            RemoveApplied::Applied { receipts } | RemoveApplied::Stopped { receipts, .. } => {
                receipts.clone()
            }
            other => panic!("expected receipts, got {other:?}"),
        }
    }

    /// The exact scope's one-read world: the GET of the named registration.
    fn exact_world(app: Value) -> RemoveRig {
        let name = app
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        RemoveRig::new(FakeKube::new().on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some(&name),
                scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
            },
            FakeReply::Out(app.to_string()),
        ))
    }

    /// The group world: the exact GET of the selected row plus ONE label
    /// list — both pinned by argv — with `members` as the list answer.
    fn group_world(members: Vec<Value>, selected: &Value) -> RemoveRig {
        let name = selected
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        let label = selected
            .pointer("/metadata/labels/apprafter.io~1application")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        RemoveRig::new(
            FakeKube::new()
                .on_get(
                    &KubeGet {
                        resource: "application.argoproj.io",
                        name: Some(&name),
                        scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
                    },
                    FakeReply::Out(selected.to_string()),
                )
                .on(label_list_argv(&label), list_of(members)),
        )
    }

    /// The freshly-moved world the executed plan is re-verified against.
    fn reanswer_exact(app: &Value) -> RemoveRig {
        exact_world(app.clone())
    }

    /// The namespace-wide ResourceClaim list the prepare spends on a MEASURED
    /// multi-workload cascade bundle.
    fn claim_list_argv(namespace: &str) -> Vec<String> {
        KubeList {
            resource: "resourceclaim.apprafter.io",
            selector: "",
            scope: KubeScope::Namespace(namespace),
        }
        .args()
    }

    /// One bundle-owned ResourceClaim the enumeration answers: owned, by FULL
    /// identity, by the named workload Applications.
    fn claim(name: &str, owners: &[&str]) -> Value {
        json!({
            "metadata": {
                "name": name,
                "namespace": "shop",
                "ownerReferences": owners
                    .iter()
                    .map(|o| json!({
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": o,
                    }))
                    .collect::<Vec<_>>(),
            },
        })
    }

    /// The exact scope's world WITH the owned-claim enumeration a measured
    /// multi-workload cascade spends — `claims` as the list answer, in the
    /// order a case wants this world to list them.
    fn claimed_world(app: Value, claims: Vec<Value>) -> RemoveRig {
        let name = app
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        RemoveRig::new(
            FakeKube::new()
                .on_get(
                    &KubeGet {
                        resource: "application.argoproj.io",
                        name: Some(&name),
                        scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
                    },
                    FakeReply::Out(app.to_string()),
                )
                .on(claim_list_argv("shop"), list_of(claims)),
        )
    }

    fn receipt(
        target: &str,
        registration: &str,
        finalizers: Option<FinalizersFact>,
        delete: DeleteFact,
    ) -> RemovalReceipt {
        RemovalReceipt {
            registration: registration.to_string(),
            target: target.to_string(),
            namespace: crate::rollup::ARGOCD_NAMESPACE.to_string(),
            finalizers,
            delete,
        }
    }

    // ---------------------------------------------------------------------------------------
    // Refusals before any write.
    // ---------------------------------------------------------------------------------------

    /// A plan prepared on one access and handed to another is refused before
    /// any read: one access never writes on another target's cluster, and a
    /// refused execute asks nothing.
    #[test]
    fn a_plan_from_another_target_is_refused_before_any_read_or_write() {
        let app = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(app.clone());
        let home = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &home,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        let elsewhere = target_ref("cluster-y");
        let rig = exact_world(app);
        let outcome = rig
            .executed(&elsewhere, plan, &CancellationToken::new())
            .expect("a refusal is never an error");
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::WrongTarget {
                expected: "cluster-y".into(),
                carried: "cluster-x".into(),
            }
        );
        assert!(
            rig.trace().is_empty(),
            "a wrong-target execute read: {:?}",
            rig.trace()
        );
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// A cancel that landed before the execute is the typed error, and
    /// nothing was read and nothing was written (B84's shape at this door).
    #[test]
    fn a_precancelled_execute_reads_and_writes_nothing() {
        let app = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(app.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        let rig = exact_world(app);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let got = rig.executed(&target, plan, &cancel);
        assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
        assert!(rig.trace().is_empty(), "{:?}", rig.trace());
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// A changed resourceVersion is a replaced member: the fresh prepare
    /// answers a DIFFERENT object under the same name, the execute refuses
    /// naming that member, and no write ever ran — a stale identity is never
    /// executed; the caller prepares anew.
    #[test]
    fn a_replaced_member_refuses_before_any_write() {
        let app = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(app.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        // The world moved: same name, ANOTHER resourceVersion.
        let mut replaced = app.clone();
        replaced["metadata"]["resourceVersion"] = json!("rv-web-prod-9999");
        let rig = reanswer_exact(&replaced);
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert_eq!(
            rig.trace(),
            ["read"],
            "the re-verification's exact GET only: {:?}",
            rig.trace()
        );
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// Changed finalizers or changed displayed workloads are changed members
    /// too: the review displayed those facts, and the fresh answers must
    /// match them exactly — or nothing is executed against the stale review.
    #[test]
    fn a_member_with_changed_finalizers_or_workloads_refuses_before_any_write() {
        let target = target_ref("cluster-x");

        // The reviewed finalizers moved: a patch would clear a DIFFERENT array
        // than the one the confirmation was about.
        let app = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(app.clone());
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        let mut refinalized = app;
        refinalized["metadata"]["finalizers"] = json!(["resources-finalizer.argocd.argoproj.io"]);
        let rig = reanswer_exact(&refinalized);
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert!(rig.patch_calls().is_empty());
        assert!(rig.delete_calls().is_empty());

        // The displayed workload inventory moved: the data risk the user
        // confirmed is no longer the cluster's answer.
        let app = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(app.clone());
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        let mut regrown = app;
        regrown["status"]["resources"][0]["name"] = json!("web2");
        let rig = reanswer_exact(&regrown);
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert!(rig.patch_calls().is_empty());
        assert!(rig.delete_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// A registration ADDED to the reviewed group is never adopted: the held
    /// plan covers its members alone, an added member makes the set stale,
    /// and the execute refuses having written nothing.
    #[test]
    fn an_added_group_member_refuses_the_execute() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let dev = registration("web-dev", "web", Some("dev"), &["web"]);
        let stage = registration("web-stage", "web", Some("stage"), &["web"]);
        let home_rig = group_world(vec![dev.clone(), prod.clone()], &prod);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(&target, "web-prod", RemoveScopeChoice::LogicalGroup, false);
        // The world moved: a THIRD in-scope member appeared under the label.
        let rig = group_world(vec![dev, prod.clone(), stage], &prod);
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert_eq!(
            rig.trace(),
            ["read", "read"],
            "re-verification reads only: {:?}",
            rig.trace()
        );
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// The owned-claim enumeration is a SEPARATE namespace-wide list whose
    /// order the cluster may vary between the review and the confirm: a
    /// REORDER-ONLY answer (the same claims, same owners, another sequence)
    /// is still the reviewed set — the execute proceeds, the displayed data
    /// risk unchanged, the one conditional delete on the reviewed identity.
    #[test]
    fn a_reorder_only_claim_answer_stays_the_reviewed_set() {
        // A measured multi-workload bundle under cascade: the enumeration IS
        // spent at both prepare and re-verification.
        let app = registration("web-prod", "web", Some("prod"), &["web", "api"]);
        let home_rig = claimed_world(
            app.clone(),
            vec![claim("claim-a", &["web"]), claim("claim-b", &["api"])],
        );
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        // The world moved: the SAME two claims, listed in another order.
        let rig = claimed_world(
            app,
            vec![claim("claim-b", &["api"]), claim("claim-a", &["web"])],
        );
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                None,
                DeleteFact::Requested
            )]
        );
        // The re-verification's two reads (GET + claim list), then the one
        // conditional delete — no patch, nothing unconditional.
        assert_eq!(
            rig.trace(),
            ["read", "read", "delete web-prod uid-web-prod rv-web-prod"]
        );
        assert!(rig.patch_calls().is_empty());
        assert_eq!(rig.delete_calls().len(), 1);
        rig.reads.assert_all_answered();
    }

    /// A NEWLY-ADDED claim is a materially different blast radius, not an
    /// ordering artifact: the displayed data risk changed, the execute
    /// refuses naming the member, and nothing was written.
    #[test]
    fn a_newly_added_claim_refuses_the_execute() {
        let app = registration("web-prod", "web", Some("prod"), &["web", "api"]);
        let home_rig = claimed_world(app.clone(), vec![claim("claim-a", &["web"])]);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        // The world moved: a SECOND owned claim appeared in the answer.
        let rig = claimed_world(
            app,
            vec![claim("claim-a", &["web"]), claim("claim-b", &["api"])],
        );
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert_eq!(rig.trace(), ["read", "read"], "{:?}", rig.trace());
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// The measured/unknown distinction never collapses: a review that saw a
    /// KNOWN enumeration beside a fresh answer that could NOT enumerate is a
    /// materially different displayed row — refused, zero writes.
    #[test]
    fn a_known_claim_answer_beside_an_unavailable_one_refuses() {
        let app = registration("web-prod", "web", Some("prod"), &["web", "api"]);
        let home_rig = claimed_world(app.clone(), vec![claim("claim-a", &["web"])]);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            false,
        );
        // The fresh list could not be read: "could not check" is not "known".
        let name = "web-prod";
        let rig = RemoveRig::new(
            FakeKube::new()
                .on_get(
                    &KubeGet {
                        resource: "application.argoproj.io",
                        name: Some(name),
                        scope: KubeScope::Namespace(crate::rollup::ARGOCD_NAMESPACE),
                    },
                    FakeReply::Out(app.to_string()),
                )
                .on(
                    claim_list_argv("shop"),
                    FakeReply::Fail {
                        exit: 1,
                        stderr:
                            "Error from server (Forbidden): resourceclaim.apprafter.io is forbidden"
                                .into(),
                    },
                ),
        );
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            refused(outcome),
            NoRemoveExecution::NoLongerAsReviewed {
                registration: "web-prod".into(),
            }
        );
        assert!(rig.delete_calls().is_empty());
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    // ---------------------------------------------------------------------------------------
    // The applied set: held members, held order, conditional deletes only.
    // ---------------------------------------------------------------------------------------

    /// A reordered but otherwise identical group IS still the reviewed set:
    /// the fresh list may answer [prod, dev] where the review held [dev,
    /// prod], the execute proceeds over the HELD members — in the HELD
    /// (displayed) order — and each member's removal is the ONE conditional
    /// delete on its reviewed identity, no patch, nothing unconditional. The
    /// receipts tell the two definitive ends apart: an accepted request, and
    /// a confirmed disappearance.
    #[test]
    fn a_reordered_identical_group_executes_in_the_held_order_with_conditional_deletes_only() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let dev = registration("web-dev", "web", Some("dev"), &["web"]);
        let home_rig = group_world(vec![dev.clone(), prod.clone()], &prod);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(&target, "web-prod", RemoveScopeChoice::LogicalGroup, false);
        // The world lists the same members in another order — nothing else.
        let rig = group_world(vec![prod.clone(), dev.clone()], &prod);
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        rig.queue_delete(Ok(KubeDeleted::AlreadyGone));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            rig.trace(),
            [
                "read",
                "read", // the re-verification: exact GET, label list
                "delete web-dev uid-web-dev rv-web-dev",
                "delete web-prod uid-web-prod rv-web-prod",
            ],
            "held order, never the fresh list order: {:?}",
            rig.trace()
        );
        assert!(rig.patch_calls().is_empty(), "a plain remove patched");
        assert_eq!(
            receipts(&outcome),
            [
                receipt("cluster-x", "web-dev", None, DeleteFact::Requested),
                receipt("cluster-x", "web-prod", None, DeleteFact::AlreadyGone),
            ]
        );
        rig.reads.assert_all_answered();
    }

    /// keep-data clears the EXACT reviewed finalizers and chains the delete
    /// onto the patch receipt's OWN fresh resourceVersion — never the
    /// reviewed one again, never an unconditional delete.
    #[test]
    fn keep_data_chains_the_delete_onto_the_patch_receipts_fresh_identity() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(prod.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_patch(Ok(KubeFinalizersPatched::Patched {
            uid: "uid-web-prod".into(),
            resource_version: "rv-web-prod-next".into(),
        }));
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        // The patch carried the EXACT reviewed finalizers…
        let patches = rig.patch_calls();
        assert_eq!(patches.len(), 1, "{patches:?}");
        assert_eq!(patches[0].name, "web-prod");
        assert_eq!(patches[0].uid, "uid-web-prod");
        assert_eq!(patches[0].resource_version, "rv-web-prod");
        assert_eq!(
            patches[0].finalizers,
            ["resources-finalizer.argocd.argoproj.io/background"]
        );
        // …and the delete carried the RECEIPT's fresh resourceVersion.
        let deletes = rig.delete_calls();
        assert_eq!(deletes.len(), 1, "{deletes:?}");
        assert_eq!(deletes[0].name, "web-prod");
        assert_eq!(deletes[0].uid, "uid-web-prod");
        assert_eq!(deletes[0].resource_version, "rv-web-prod-next");
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                Some(FinalizersFact::Acknowledged),
                DeleteFact::Requested,
            )]
        );
        rig.reads.assert_all_answered();
    }

    /// A reviewed EMPTY finalizer array starts no patch: the reviewed
    /// identity IS the delete's precondition, used directly.
    #[test]
    fn keep_data_with_no_finalizers_deletes_directly_on_the_reviewed_identity() {
        let prod = unfinalized(registration("web-prod", "web", Some("prod"), &["web"]));
        let home_rig = exact_world(prod.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert!(rig.patch_calls().is_empty(), "an empty array was patched");
        let deletes = rig.delete_calls();
        assert_eq!(deletes.len(), 1, "{deletes:?}");
        assert_eq!(deletes[0].resource_version, "rv-web-prod");
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                None,
                DeleteFact::Requested
            )]
        );
        rig.reads.assert_all_answered();
    }

    /// The patch's definitive 404 IS the confirmed disappearance: no second
    /// request is spent proving what the server already proved.
    #[test]
    fn an_already_gone_patch_is_the_confirmed_disappearance_without_a_delete() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(prod.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_patch(Ok(KubeFinalizersPatched::AlreadyGone));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert!(rig.delete_calls().is_empty(), "a second delete was sent");
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                Some(FinalizersFact::AlreadyGone),
                DeleteFact::AlreadyGone,
            )]
        );
        rig.reads.assert_all_answered();
    }

    // ---------------------------------------------------------------------------------------
    // The stop: accurate names, no resend, no chained delete, the partial change.
    // ---------------------------------------------------------------------------------------

    /// The second member's definitive conflict stops the run: the first
    /// member's acceptance and the stopping member's verdict are accurately
    /// named in order, and the untouched remainder is named as never
    /// attempted — with exactly two deletes dispatched, never a third.
    #[test]
    fn a_second_member_failure_names_the_first_and_the_untouched_remainder() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let dev = registration("web-dev", "web", Some("dev"), &["web"]);
        let stage = registration("web-stage", "web", Some("stage"), &["web"]);
        let home_rig = group_world(vec![dev.clone(), stage.clone(), prod.clone()], &prod);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(&target, "web-prod", RemoveScopeChoice::LogicalGroup, false);
        let rig = group_world(vec![dev, stage, prod.clone()], &prod);
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        rig.queue_delete(Ok(KubeDeleted::Conflict));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        match outcome {
            RemoveApplied::Stopped {
                receipts,
                not_attempted,
            } => {
                assert_eq!(
                    receipts,
                    [
                        receipt("cluster-x", "web-dev", None, DeleteFact::Requested),
                        receipt("cluster-x", "web-stage", None, DeleteFact::Conflict),
                    ]
                );
                assert_eq!(not_attempted, ["web-prod"]);
            }
            other => panic!("expected a stop, got {other:?}"),
        }
        assert_eq!(rig.delete_calls().len(), 2, "a third delete was sent");
        assert!(rig.patch_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// A lost delete response is never resent: one dispatched request, an
    /// honest Unknown, and the rest of the set never attempted.
    #[test]
    fn a_lost_delete_response_is_unknown_and_never_resent() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let dev = registration("web-dev", "web", Some("dev"), &["web"]);
        let home_rig = group_world(vec![dev.clone(), prod.clone()], &prod);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(&target, "web-prod", RemoveScopeChoice::LogicalGroup, false);
        let rig = group_world(vec![dev, prod.clone()], &prod);
        rig.queue_delete(Ok(KubeDeleted::Unknown));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        match outcome {
            RemoveApplied::Stopped {
                receipts,
                not_attempted,
            } => {
                assert_eq!(
                    receipts,
                    [receipt("cluster-x", "web-dev", None, DeleteFact::Unknown)]
                );
                assert_eq!(not_attempted, ["web-prod"]);
            }
            other => panic!("expected a stop, got {other:?}"),
        }
        assert_eq!(rig.delete_calls().len(), 1, "the delete was resent");
        rig.reads.assert_all_answered();
    }

    /// An unreadable patch receipt is never resent and chains NO delete: the
    /// patch may have landed, so no honest precondition exists, the change is
    /// uncertain, and the run stops. The definitive nothing-changed conflict
    /// stays its own distinct fact beside it.
    #[test]
    fn an_unreadable_patch_receipt_is_not_resent_and_chains_no_delete() {
        let target = target_ref("cluster-x");

        // IdentityUnknown: exit 0 without a provable receipt.
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(prod.clone());
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_patch(Ok(KubeFinalizersPatched::IdentityUnknown));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(rig.patch_calls().len(), 1, "the patch was resent");
        assert!(rig.delete_calls().is_empty(), "a delete was chained anyway");
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                Some(FinalizersFact::Uncertain),
                DeleteFact::NotAttempted,
            )]
        );
        rig.reads.assert_all_answered();

        // The definitive conflict is NOT uncertain: nothing changed, said so.
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(prod.clone());
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_patch(Ok(KubeFinalizersPatched::Conflict));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        assert_eq!(
            receipts(&outcome),
            [receipt(
                "cluster-x",
                "web-prod",
                Some(FinalizersFact::NotDone),
                DeleteFact::NotAttempted,
            )]
        );
        assert!(rig.delete_calls().is_empty());
        rig.reads.assert_all_answered();
    }

    /// A confirmed retention patch beside a denied delete is the PARTIAL
    /// change it is: the acknowledgment stays on the receipt next to the
    /// refusal — never collapsed into "nothing happened".
    #[test]
    fn a_confirmed_patch_plus_a_denied_delete_stays_a_partial_change() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let home_rig = exact_world(prod.clone());
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(
            &target,
            "web-prod",
            RemoveScopeChoice::ThisRegistration,
            true,
        );
        let rig = exact_world(prod);
        rig.queue_patch(Ok(KubeFinalizersPatched::Patched {
            uid: "uid-web-prod".into(),
            resource_version: "rv-web-prod-next".into(),
        }));
        rig.queue_delete(Ok(KubeDeleted::Refused {
            kind: KubeErrorKind::Forbidden,
        }));
        let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
        match outcome {
            RemoveApplied::Stopped { receipts, .. } => {
                assert_eq!(
                    receipts,
                    [receipt(
                        "cluster-x",
                        "web-prod",
                        Some(FinalizersFact::Acknowledged),
                        DeleteFact::Refused {
                            kind: KubeErrorKind::Forbidden,
                        },
                    )]
                );
            }
            other => panic!("expected a stop, got {other:?}"),
        }
        assert_eq!(rig.patch_calls().len(), 1);
        assert_eq!(rig.delete_calls().len(), 1);
        rig.reads.assert_all_answered();
    }

    /// A cancel that lands mid-run stops the set: the completed member's
    /// receipt stands, the rest are named as never attempted, and no further
    /// write is dispatched.
    #[test]
    fn a_mid_run_cancel_preserves_the_receipts_and_names_the_rest() {
        let prod = registration("web-prod", "web", Some("prod"), &["web"]);
        let dev = registration("web-dev", "web", Some("dev"), &["web"]);
        let stage = registration("web-stage", "web", Some("stage"), &["web"]);
        let home_rig = group_world(vec![dev.clone(), stage.clone(), prod.clone()], &prod);
        let target = target_ref("cluster-x");
        let plan = home_rig.prepared(&target, "web-prod", RemoveScopeChoice::LogicalGroup, false);
        let rig = group_world(vec![dev, stage, prod.clone()], &prod);
        let cancel = CancellationToken::new();
        *rig.trip_cancel_on.lock().unwrap() = Some(("web-dev".into(), cancel.clone()));
        rig.queue_delete(Ok(KubeDeleted::Deleted));
        let outcome = applied(rig.executed(&target, plan, &cancel));
        match outcome {
            RemoveApplied::Stopped {
                receipts,
                not_attempted,
            } => {
                assert_eq!(
                    receipts,
                    [receipt("cluster-x", "web-dev", None, DeleteFact::Requested)]
                );
                assert_eq!(not_attempted, ["web-stage", "web-prod"]);
            }
            other => panic!("expected a stop, got {other:?}"),
        }
        assert_eq!(rig.delete_calls().len(), 1, "a write ran after the cancel");
        rig.reads.assert_all_answered();
    }

    // ---------------------------------------------------------------------------------------
    // The wire: receipts carry names and classified facts only.
    // ---------------------------------------------------------------------------------------

    /// The receipts serialise names, classified facts and counts — no held
    /// identity (uid, resourceVersion, the finalizer STRING), no URL, and no
    /// claim about PVCs anywhere in the shape.
    #[test]
    fn a_receipt_serialises_names_and_facts_only() {
        let outcome = RemoveApplied::Stopped {
            receipts: vec![
                receipt(
                    "cluster-x",
                    "web-dev",
                    Some(FinalizersFact::Acknowledged),
                    DeleteFact::Requested,
                ),
                receipt(
                    "cluster-x",
                    "web-prod",
                    None,
                    DeleteFact::Refused {
                        kind: KubeErrorKind::Forbidden,
                    },
                ),
            ],
            not_attempted: vec!["web-stage".into()],
        };
        let s = serde_json::to_string(&outcome).unwrap();
        for leaked in [
            "uid-web",
            "rv-web",
            "resourceVersion",
            "resources-finalizer",
            "background",
            "https://",
            "github.com",
            "pvc",
            "PersistentVolumeClaim",
        ] {
            assert!(!s.contains(leaked), "{leaked} crossed the wire: {s}");
        }
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["removed"], "stopped");
        assert_eq!(v["receipts"][0]["registration"], "web-dev");
        // The run's own scope rides the receipt (WI-1168): the target and the
        // one fixed namespace, so the words can say which write, where.
        assert_eq!(v["receipts"][0]["target"], "cluster-x");
        assert_eq!(v["receipts"][0]["namespace"], "argocd");
        assert_eq!(v["receipts"][0]["finalizers"]["change"], "acknowledged");
        assert_eq!(v["receipts"][0]["delete"]["outcome"], "requested");
        assert_eq!(v["receipts"][1]["delete"]["outcome"], "refused");
        assert_eq!(v["receipts"][1]["delete"]["kind"], "forbidden");
        assert_eq!(v["notAttempted"][0], "web-stage");
    }
}
