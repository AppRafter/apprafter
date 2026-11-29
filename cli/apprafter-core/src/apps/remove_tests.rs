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
            .on(label_list_argv("web"), list_of(vec![dev, prod]));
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
            .on(label_list_argv("web"), list_of(vec![dev, prod]))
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
            .on(label_list_argv("web"), list_of(vec![dev, prod]));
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
