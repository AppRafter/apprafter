// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`super::remove`]'s tests (WI-1094): the shared selection and the
//! destructive review, table-tested without a cluster — every fact here is
//! JSON the caller's own pre-flight read could have answered with. The
//! module has no cluster seam at all: no test here can issue a write.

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
