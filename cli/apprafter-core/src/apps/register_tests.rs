// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Focused offline tests for the shared registration proposal (WI-1072): the manifest
//! render's exact shape for a base and an env deploy, the naming/path helpers, and the
//! bounded review's wire shape — no cluster, no subprocess, no resource mutation.

use serde_json::{json, Value};

use super::register::{
    argo_application_name, normalise_argocd_source_path, registration_review,
    render_application_manifest, RegistrationProposal, APP_ENV_VAR, ARGOCD_CASCADE_FINALIZER,
    SOURCE_ANNOTATION,
};

fn base_proposal() -> RegistrationProposal {
    RegistrationProposal {
        logical_name: "web".to_string(),
        argo_app_name: "web".to_string(),
        repo_url: "https://github.com/foo/bar".to_string(),
        target_revision: "main".to_string(),
        path: "/".to_string(),
        project: "apps".to_string(),
        destination_namespace: "apprafter".to_string(),
        env: None,
        origin: "cli".to_string(),
    }
}

fn env_proposal() -> RegistrationProposal {
    RegistrationProposal {
        logical_name: "web".to_string(),
        argo_app_name: "web-dev".to_string(),
        repo_url: "https://x/r.git".to_string(),
        target_revision: "main".to_string(),
        path: "/".to_string(),
        project: "apps".to_string(),
        destination_namespace: "web-dev".to_string(),
        env: Some("dev".to_string()),
        origin: "cli".to_string(),
    }
}

#[test]
fn the_base_manifest_is_the_exact_object_the_cli_has_always_applied() {
    // Whole-object equality, not pointer probes: any extra key, dropped key, renamed
    // key or changed value is a CLI-visible change and must fail here.
    let m = render_application_manifest(&base_proposal());
    assert_eq!(
        m,
        json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": "web",
                "namespace": "argocd",
                "labels": {
                    "apprafter.io/managed-by": "apprafter",
                    "apprafter.io/application": "web",
                },
                "annotations": {
                    "apprafter.io/source": "cli",
                },
                "finalizers": [ARGOCD_CASCADE_FINALIZER],
            },
            "spec": {
                "project": "apps",
                "source": {
                    "repoURL": "https://github.com/foo/bar",
                    "path": ".",
                    "targetRevision": "main",
                },
                "destination": {
                    "server": "https://kubernetes.default.svc",
                    "namespace": "apprafter",
                },
                "syncPolicy": {
                    "automated": { "prune": true, "selfHeal": true },
                    "syncOptions": ["CreateNamespace=true", "ServerSideApply=true"],
                },
            },
        })
    );
    // The base-only omissions the CMP contract depends on.
    assert!(m
        .pointer("/metadata/labels/apprafter.io~1environment")
        .is_none());
    assert!(m.pointer("/spec/source/plugin").is_none());
}

#[test]
fn the_env_manifest_carries_the_environment_label_and_the_cmp_env_exactly() {
    let m = render_application_manifest(&env_proposal());
    assert_eq!(m.pointer("/metadata/name"), Some(&json!("web-dev")));
    assert_eq!(
        m.pointer("/metadata/labels/apprafter.io~1application"),
        Some(&json!("web"))
    );
    assert_eq!(
        m.pointer("/metadata/labels/apprafter.io~1environment"),
        Some(&json!("dev"))
    );
    assert_eq!(
        m.pointer("/spec/source/plugin/env"),
        Some(&json!([{ "name": APP_ENV_VAR, "value": "dev" }]))
    );
    // Everything else is identical to the base shape.
    assert_eq!(m.pointer("/spec/project"), Some(&json!("apps")));
    assert_eq!(
        m.pointer("/spec/destination/namespace"),
        Some(&json!("web-dev"))
    );
    assert_eq!(
        m.pointer("/metadata/finalizers"),
        Some(&json!([ARGOCD_CASCADE_FINALIZER]))
    );
    assert_eq!(
        m.pointer("/metadata/annotations/apprafter.io~1source"),
        Some(&json!("cli"))
    );
}

#[test]
fn the_annotation_comes_from_the_proposals_origin_not_a_hardcoded_cli() {
    let mut p = base_proposal();
    p.origin = "desktop".to_string();
    let m = render_application_manifest(&p);
    assert_eq!(
        m.pointer("/metadata/annotations")
            .and_then(|a| a.get(SOURCE_ANNOTATION)),
        Some(&json!("desktop"))
    );
}

#[test]
fn path_normalisation_is_the_same_table_the_cli_has_already_shipped() {
    assert_eq!(normalise_argocd_source_path("/"), ".");
    assert_eq!(normalise_argocd_source_path(""), ".");
    assert_eq!(normalise_argocd_source_path("   "), ".");
    assert_eq!(normalise_argocd_source_path("/landing/web"), "landing/web");
    assert_eq!(normalise_argocd_source_path("landing/web"), "landing/web");
    assert_eq!(normalise_argocd_source_path("."), ".");
    assert_eq!(normalise_argocd_source_path("./apps/x"), "./apps/x");
    assert_eq!(normalise_argocd_source_path("apps/x"), "apps/x");
}

#[test]
fn argo_application_name_is_logical_plus_env_or_logical_alone() {
    assert_eq!(argo_application_name("web", Some("dev")), "web-dev");
    assert_eq!(argo_application_name("web", None), "web");
}

#[test]
fn the_review_names_the_registration_and_every_bounded_fact() {
    let p = RegistrationProposal {
        repo_url: "https://github.com/foo/bar".to_string(),
        argo_app_name: "web-dev".to_string(),
        env: Some("dev".to_string()),
        path: "/apps/web".to_string(),
        target_revision: "v2".to_string(),
        destination_namespace: "tenant-x".to_string(),
        ..base_proposal()
    };
    let plan = registration_review(&p);
    assert_eq!(plan.class, crate::op::PlanClass::Bounded);
    assert!(plan.title.contains("web-dev"), "title: {}", plan.title);
    let v = serde_json::to_value(&plan).unwrap();
    let detail = |i: usize| v["changes"][i]["detail"].as_str().unwrap().to_string();
    assert_eq!(v["changes"][0]["action"], "create");
    assert_eq!(v["changes"][0]["object"], "web-dev");
    assert!(detail(1).contains("web"), "logical name row: {}", detail(1));
    assert!(
        detail(2).contains("github.com/foo/bar"),
        "repo row: {}",
        detail(2)
    );
    assert!(detail(3).contains("v2"), "revision row: {}", detail(3));
    assert!(detail(4).contains("apps/web"), "path row: {}", detail(4));
    assert!(detail(5).contains("apps"), "project row: {}", detail(5));
    assert!(
        detail(6).contains("tenant-x"),
        "namespace row: {}",
        detail(6)
    );
    assert!(detail(7).contains("dev"), "environment row: {}", detail(7));
}

#[test]
fn a_base_reviews_review_says_there_is_no_environment() {
    let v = serde_json::to_value(&registration_review(&base_proposal())).unwrap();
    let last = v["changes"].as_array().unwrap().last().unwrap();
    assert_eq!(last["action"], "keep");
    let detail = last["detail"].as_str().unwrap();
    assert!(detail.contains("none"), "base env row: {detail}");
}

#[test]
fn the_wire_review_never_carries_userinfo_query_fragment_or_a_payload() {
    let mut p = base_proposal();
    // Every shape a credential can hide behind in a repo URL.
    p.repo_url = "https://user:sekret@host.example/repo?token=a@b#frag".to_string();
    let v = serde_json::to_value(&registration_review(&p)).unwrap();
    let wire = serde_json::to_string(&v).unwrap();
    assert!(
        !wire.contains("sekret"),
        "wire review leaked userinfo: {wire}"
    );
    assert!(
        !wire.contains("token="),
        "wire review leaked a query: {wire}"
    );
    assert!(
        !wire.contains("frag"),
        "wire review leaked a fragment: {wire}"
    );
    assert!(v.get("payload").is_none(), "payload on the wire: {v}");
    // What the review DOES name: the display fact, exactly as `app list` shows it.
    let repo_row = v["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|c| c["detail"].as_str().filter(|d| d.starts_with("repository")))
        .expect("a repository row");
    assert_eq!(repo_row, "repository: host.example/repo");
    // The rendered manifest still carries the raw repoURL — Argo CD clones through
    // it — and the manifest is applied, never serialised across IPC.
    let m = render_application_manifest(&p);
    assert_eq!(m.pointer("/spec/source/repoURL"), Some(&json!(p.repo_url)));
}

#[test]
fn review_and_manifest_are_two_projections_of_one_input() {
    // The property that motivated the shared input: no second construction. Any drift
    // between what would be applied and what was reviewed is now impossible by
    // construction; this pins the derivation for a base and an env proposal.
    for p in [base_proposal(), env_proposal()] {
        let plan = registration_review(&p);
        assert_eq!(
            plan.title,
            format!("Register Argo CD Application '{}'", p.argo_app_name)
        );
        let normalised = normalise_argocd_source_path(&p.path);
        let path_row = serde_json::to_value(&plan).unwrap()["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|c| c["detail"].as_str().filter(|d| d.starts_with("path")))
            .expect("a path row")
            .to_string();
        assert!(path_row.contains(&normalised), "{path_row} vs {normalised}");
        assert_eq!(
            render_application_manifest(&p).pointer("/spec/source/path"),
            Some(&Value::String(normalised)),
        );
    }
}

#[test]
fn debug_output_redacts_the_raw_repo_url_in_normal_and_pretty_form() {
    // NOTE-3109 regression: a proposal is typed private input a Desktop twin
    // will hold and log. Synthetic private components — a login pair in the
    // authority, a token in the query, a marker in the fragment — assembled at
    // runtime, none of which may survive into ANY Debug formatting.
    let (login, secret, token_value, fragment) = ("ci-bot", "s3cr3t-pw", "t0k3n-val", "end");
    let mut p = base_proposal();
    p.repo_url =
        format!("https://{login}:{secret}@host.example/repo?token={token_value}#{fragment}");
    for formatted in [format!("{p:?}"), format!("{p:#?}")] {
        for private in [login, secret, token_value, fragment, "://"] {
            assert!(
                !formatted.contains(private),
                "Debug exposed {private:?}: {formatted}"
            );
        }
        // What IS allowed to show: the display fact — which remote, no login,
        // the same reduction the review and the REPO cell take.
        assert!(
            formatted.contains("host.example/repo"),
            "Debug lost the display fact: {formatted}"
        );
        // The redaction did not eat the struct: the other fields still format,
        // under both the normal and the pretty formatter.
        assert!(formatted.contains("RegistrationProposal"), "{formatted}");
        assert!(formatted.contains("web"), "{formatted}");
        assert!(formatted.contains("main"), "{formatted}");
        assert!(formatted.contains("apps"), "{formatted}");
    }
    // The redaction is Debug-only. The semantics are intact: the rendered
    // manifest still carries the raw repoURL (Argo CD clones through it), and
    // the review's repository row still shows the display fact.
    assert_eq!(
        render_application_manifest(&p).pointer("/spec/source/repoURL"),
        Some(&json!(p.repo_url))
    );
    let review = serde_json::to_string(&registration_review(&p)).unwrap();
    assert!(review.contains("host.example/repo"), "{review}");
    for private in [login, secret, token_value] {
        assert!(!review.contains(private), "review exposed {private:?}");
    }
}
