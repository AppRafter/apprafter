// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Offline tests for the shared rollback target selection and write
//! documents (WI-1109). Pure — no cluster, no clock: the pin timestamp is
//! the caller's, so the bodies below fix it to a constant.

use serde_json::{json, Value};

use super::{
    classify_rollback_target, compose_pin_reference, pick_previous_revision,
    pin_appears_git_managed, pin_manifest, rollback_patch_body, RollbackTarget,
};
use crate::error::CoreError;
use cli_core::CliError;

const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The CLI's `Other` refusal as a plain string, so every assertion below
/// pins the EXACT bytes the recorded sessions replay (WI-1109's parity
/// rule: the adapter must unwrap `CoreError::Cli` unchanged).
fn other_message(err: CoreError) -> String {
    match err {
        CoreError::Cli(CliError::Other(m)) => m,
        other => panic!("expected a wrapped `CliError::Other`, got {other:?}"),
    }
}

fn cr_with_previous(prev: &str) -> Value {
    json!({ "status": { "image": {
        "resolved": "ghcr.io/acme/web:latest",
        "previous": { "resolved": prev, "tag": "ghcr.io/acme/web:latest" }
    }}})
}

fn argo_with_history() -> Value {
    json!({ "status": { "history": [
        { "revision": "aaaaaaa" },
        { "revision": "bbbbbbb" },
        { "revision": "ccccccc" }
    ]}})
}

// ---- classify_rollback_target: explicit `--to` ----

#[test]
fn a_canonical_sha256_target_is_an_image_digest() {
    let to = format!("sha256:{HEX}");
    assert_eq!(
        classify_rollback_target(Some(&to), None, &json!({})).unwrap(),
        RollbackTarget::Digest(to.clone())
    );
}

#[test]
fn a_branch_name_and_a_tag_are_git_revisions() {
    assert_eq!(
        classify_rollback_target(Some("main"), None, &json!({})).unwrap(),
        RollbackTarget::GitRevision("main".into())
    );
    assert_eq!(
        classify_rollback_target(Some("v1.2.3"), None, &json!({})).unwrap(),
        RollbackTarget::GitRevision("v1.2.3".into())
    );
}

// ---- classify_rollback_target: the malformed-digest refusals ----

#[test]
fn a_colon_bearing_value_that_is_not_a_digest_is_rejected_not_passed_through() {
    // Git refnames forbid `:`, so falling through would only defer the
    // same failure to Argo CD — with a worse message and a reconcile
    // cycle in between.
    let err = other_message(
        classify_rollback_target(Some("sha256:deadbeef"), None, &json!({})).unwrap_err(),
    );
    assert_eq!(
        err,
        "`--to sha256:deadbeef` is not a canonical digest — expected `sha256:` followed by \
         64 lowercase hex characters."
    );
    let err =
        other_message(classify_rollback_target(Some("weird:thing"), None, &json!({})).unwrap_err());
    assert_eq!(
        err,
        "`--to weird:thing` is neither an image digest nor a Git revision. Image digests are \
         `sha256:<64 hex>`; Git refnames cannot contain `:`."
    );
}

#[test]
fn an_uppercase_digest_is_rejected() {
    // OCI digests are canonically lowercase. Accepting an uppercase
    // variant here would produce a pin the operator's own validator
    // then rejects — a failure two components away from the typo.
    let to = format!("sha256:{}", HEX.to_uppercase());
    assert!(classify_rollback_target(Some(&to), None, &json!({})).is_err());
}

// ---- classify_rollback_target: bare (no `--to`) ----

#[test]
fn bare_rollback_prefers_the_retained_digest_over_the_git_revision() {
    // For a tag-following app the git path provably does not roll the
    // workload back — that is the defect. Preferring it would be
    // preferring the known-wrong answer.
    let cr = cr_with_previous("ghcr.io/acme/web@sha256:aaa");
    assert_eq!(
        classify_rollback_target(None, Some(&cr), &argo_with_history()).unwrap(),
        RollbackTarget::Digest("ghcr.io/acme/web@sha256:aaa".into())
    );
}

#[test]
fn bare_rollback_falls_back_to_the_previous_git_revision_when_no_digest_was_retained() {
    let cr = json!({ "status": { "image": { "tag": "ghcr.io/acme/web:latest" }}});
    assert_eq!(
        classify_rollback_target(None, Some(&cr), &argo_with_history()).unwrap(),
        RollbackTarget::GitRevision("bbbbbbb".into())
    );
    // No CR at all — the Argo CD object alone still names the previous
    // revision.
    assert_eq!(
        classify_rollback_target(None, None, &argo_with_history()).unwrap(),
        RollbackTarget::GitRevision("bbbbbbb".into())
    );
}

// ---- pick_previous_revision: no prior history ----

#[test]
fn pick_previous_revision_returns_second_to_last() {
    // Argo CD's status.history is chronological — oldest
    // first, newest last. Previous = second-to-last.
    let app = json!({
        "status": {
            "history": [
                {"id": 1, "revision": "abc123"},
                {"id": 2, "revision": "def456"},
                {"id": 3, "revision": "ghi789"}
            ]
        }
    });
    assert_eq!(pick_previous_revision(&app).unwrap(), "def456");
}

#[test]
fn pick_previous_revision_refuses_without_prior_history() {
    // Fresh app — one or zero history entries, or none recorded — has no
    // "previous" to roll back to. The operator must pass --to explicitly.
    let one = json!({ "status": { "history": [ {"id": 1, "revision": "abc"} ] } });
    let zero = json!({ "status": { "history": [] } });
    let missing = json!({ "status": {} });
    assert!(pick_previous_revision(&one).is_err());
    assert!(pick_previous_revision(&zero).is_err());
    assert!(pick_previous_revision(&missing).is_err());
    // And the empty-history refusal is the exact bytes the CLI replays.
    let err = other_message(pick_previous_revision(&missing).unwrap_err());
    assert_eq!(
        err,
        "Application status.history is empty — no previous revision to roll back to. \
         Pass `--to <rev>` explicitly."
    );
    let err = other_message(pick_previous_revision(&one).unwrap_err());
    assert_eq!(
        err,
        "Application status.history contains 1 entry — not enough to roll back to a \
         previous revision. Pass `--to <rev>` explicitly."
    );
}

#[test]
fn pick_previous_revision_refuses_a_history_entry_without_a_revision() {
    let corrupt = json!({ "status": { "history": [
        { "id": 1 }, { "revision": "bbbbbbb" }
    ]}});
    let err = other_message(pick_previous_revision(&corrupt).unwrap_err());
    assert_eq!(
        err,
        "Previous status.history entry does not carry a `revision` field — corrupt CR?"
    );
}

// ---- compose_pin_reference ----

#[test]
fn a_bare_digest_gains_the_repository_the_app_already_recorded() {
    let cr = cr_with_previous("ghcr.io/acme/web@sha256:aaa");
    let composed = compose_pin_reference(&format!("sha256:{HEX}"), &cr).unwrap();
    assert_eq!(composed, format!("ghcr.io/acme/web@sha256:{HEX}"));
}

#[test]
fn a_registry_port_is_not_mistaken_for_a_tag() {
    // `localhost:5000/web:latest` — the `:` in the host must not be
    // read as the tag separator, or the composed pin would name the
    // repository `localhost`.
    let cr = json!({ "status": { "image": { "tag": "localhost:5000/web:latest" }}});
    let composed = compose_pin_reference(&format!("sha256:{HEX}"), &cr).unwrap();
    assert_eq!(composed, format!("localhost:5000/web@sha256:{HEX}"));
}

#[test]
fn a_repository_is_never_guessed() {
    // A guessed repository is how a pin ends up pointing at somebody
    // else's image, so an app with no recorded image is an error rather
    // than a default.
    let err =
        other_message(compose_pin_reference(&format!("sha256:{HEX}"), &json!({})).unwrap_err());
    assert_eq!(
        err,
        format!(
            "cannot tell which repository `sha256:{HEX}` belongs to — the application has \
             recorded no resolved image yet. Pass the full reference \
             (`--to <repo>@sha256:{HEX}`)."
        )
    );
}

#[test]
fn a_full_reference_passes_through_untouched() {
    let full = format!("ghcr.io/acme/web@sha256:{HEX}");
    assert_eq!(compose_pin_reference(&full, &json!({})).unwrap(), full);
}

// ---- pin_manifest: the exact key set and encoded values ----

#[test]
fn the_pin_body_carries_nothing_but_the_two_annotations() {
    // Load-bearing: un-pinning re-applies this body with the keys
    // omitted, and SSA prunes whatever the manager owns and no longer
    // lists. A body naming a spec field would make `unpin` delete that
    // field too — the 2.10 egress defect at a new address.
    let body = pin_manifest(
        "web",
        "demo",
        Some(("repo@sha256:aaa", "2026-08-31T10:00:00Z")),
    );
    assert_eq!(
        body.get("apiVersion").and_then(Value::as_str),
        Some("apprafter.io/v1alpha1")
    );
    assert_eq!(
        body.get("kind").and_then(Value::as_str),
        Some("Application")
    );
    let meta = body.get("metadata").unwrap().as_object().unwrap();
    let mut keys: Vec<&str> = meta.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["annotations", "name", "namespace"]);
    assert!(body.get("spec").is_none());
    let anns = body
        .pointer("/metadata/annotations")
        .unwrap()
        .as_object()
        .unwrap();
    assert_eq!(anns.len(), 2);
    assert_eq!(
        anns.get("apprafter.io/image-pin").and_then(Value::as_str),
        Some("repo@sha256:aaa")
    );
    assert_eq!(
        anns.get("apprafter.io/image-pinned-at")
            .and_then(Value::as_str),
        Some("2026-08-31T10:00:00Z")
    );
}

#[test]
fn the_unpin_body_is_the_same_body_with_the_keys_omitted() {
    let body = pin_manifest("web", "demo", None);
    let anns = body
        .pointer("/metadata/annotations")
        .unwrap()
        .as_object()
        .unwrap();
    // The empty map itself is load-bearing: SSA prunes the two keys this
    // manager owns only when the apply still names the annotation map.
    assert_eq!(anns.len(), 0);
    assert_eq!(
        body.pointer("/metadata/name").and_then(Value::as_str),
        Some("web")
    );
    assert_eq!(
        body.pointer("/metadata/namespace").and_then(Value::as_str),
        Some("demo")
    );
    assert!(body.get("spec").is_none());
}

// ---- pin_appears_git_managed ----

#[test]
fn a_manifest_declared_pin_is_detected_as_git_owned() {
    let cr = json!({ "metadata": { "managedFields": [
        { "manager": "argocd-application-controller",
          "fieldsV1": { "f:metadata": { "f:annotations": { "f:apprafter.io/image-pin": {} }}}}
    ]}});
    assert!(pin_appears_git_managed(&cr));
}

#[test]
fn our_own_pin_write_is_not_mistaken_for_a_git_owner() {
    let cr = json!({ "metadata": { "managedFields": [
        { "manager": "apprafter-cli-pin",
          "fieldsV1": { "f:metadata": { "f:annotations": { "f:apprafter.io/image-pin": {} }}}}
    ]}});
    assert!(!pin_appears_git_managed(&cr));
    assert!(!pin_appears_git_managed(&json!({})));
}

#[test]
fn argo_owning_a_different_annotation_is_not_a_git_owned_pin() {
    // Argo stamps its own tracking annotation on every managed object.
    // Treating that as ownership of OUR key would refuse every pin.
    let cr = json!({ "metadata": { "managedFields": [
        { "manager": "argocd-application-controller",
          "fieldsV1": { "f:metadata": { "f:annotations": {
              "f:argocd.argoproj.io/tracking-id": {} }}}}
    ]}});
    assert!(!pin_appears_git_managed(&cr));
}

// ---- rollback_patch_body: the quoted-revision merge patch ----

#[test]
fn the_rollback_patch_is_only_the_target_revision() {
    let body = rollback_patch_body("bbbbbbb");
    let parsed: Value = serde_json::from_str(&body).expect("valid JSON");
    // The git target patches JUST spec.source.targetRevision on the
    // registration — nothing else rides along.
    assert_eq!(parsed.as_object().unwrap().len(), 1);
    assert_eq!(
        parsed
            .pointer("/spec/source/targetRevision")
            .and_then(Value::as_str),
        Some("bbbbbbb")
    );
}

#[test]
fn the_rollback_patch_body_survives_a_quote_in_the_revision() {
    // The old hand-spliced `format!` produced malformed JSON here, and
    // a patch body is not a place to discover that.
    let body = rollback_patch_body(r#"we"ird"#);
    let parsed: Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(
        parsed
            .pointer("/spec/source/targetRevision")
            .and_then(Value::as_str),
        Some(r#"we"ird"#)
    );
}
