// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `app rollback` / `app unpin`'s shared target selection and write
//! documents (D.6, WI-1109, ADR 0059) — the pure half of the rollback verb,
//! beside the other app projections so the CLI and Desktop classify a
//! rollback target and build a pin from ONE copy, never a second one.
//!
//! What moved here from `platform-cli`'s `commands::app` (unchanged in
//! meaning): the target classification ([`RollbackTarget`],
//! [`classify_rollback_target`]), the previous-revision pick
//! ([`pick_previous_revision`]), the pin reference composition
//! ([`compose_pin_reference`]) and the three write documents — the pin
//! SSA body ([`pin_manifest`]), the Git-revision merge patch
//! ([`rollback_patch_body`]) and the git-ownership guard
//! ([`pin_appears_git_managed`]). What deliberately did NOT move: the
//! driver's targeting, confirmation prompts, success lines and the
//! workload-scope vetting — those stay the CLI's (the roll-up's rule B5).
//! Nothing here prints, spawns, or issues a Kubernetes write: no new IO,
//! and no second kubectl transport.
//!
//! # The refusals carry the CLI's exact strings
//!
//! [`classify_rollback_target`], [`pick_previous_revision`] and
//! [`compose_pin_reference`] raise `CoreError::Cli(CliError::Other(…))`
//! holding the CLI's refusal WORDS byte-for-byte, because the recorded
//! CLI sessions pin those bytes and a re-typed copy is a second source of
//! truth that drifts. The CLI's `into_cli_error` adapter unwraps
//! `CoreError::Cli` unchanged, so every golden stays byte-stable (the
//! WI-1061/GOTCHA-885 rule: move the code, keep the bytes). The rule B5
//! exception is deliberate and narrow: these strings are part of the one
//! behaviour being shared, not a client's rendering of a typed fact.

use serde_json::{json, Value};

use crate::error::{CoreError, CoreResult};
use cli_core::CliError;

/// The read-only prepare (WI-1112): this target selection and pin
/// composition connected to a real [`crate::kube::Kube`] read on ONE named
/// target — the exact visible registration at the fixed apps visibility,
/// the caller's CLI-equivalent target request (`previous` vs explicit
/// `--to`, optional explicit workload) resolved against the cluster's OWN
/// answers, the pin's ownership judged from ACTUAL managed fields, and the
/// bounded ready plan (the whole Git revision, or one workload's image
/// pin) a Desktop words its own way. Only reads; the public door is
/// [`crate::cluster::ClusterAccess::app_rollback_prepare`].
pub mod prepare;

/// The confirmed execute (WI-1114): the JOIN of the accepted prepare
/// ([`prepare`]) and the Rollback write transport
/// ([`crate::kube::rollback`]) — the ONE conditional `targetRevision` patch
/// or the ONE pin server-side apply a confirmed plan may send, after the
/// reviewed rollback freshly re-verified. The public door is
/// [`crate::cluster::ClusterAccess::app_rollback_execute`].
pub mod execute;

/// What `apprafter app rollback` was asked to roll back to (ADR 0059).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackTarget {
    /// An image digest — pin the AppRafter CR to `repo@sha256:…`.
    Digest(String),
    /// A Git revision — patch the Argo CD Application's `targetRevision`.
    GitRevision(String),
}

/// Decide whether `--to` names an image digest or a Git revision, and what a
/// bare `rollback` means (ADR 0059).
///
/// `sha256:<64 lowercase hex>` is a digest; anything else is a Git revision.
/// A value that carries a colon but is not a well-formed digest is REJECTED
/// rather than passed through, because Git refnames forbid `:` — letting it
/// fall through would only defer the same failure to Argo CD, with a worse
/// message and a reconcile cycle in between.
///
/// With no `--to`, the retained digest wins when the CR has one. For a
/// tag-following application a `targetRevision` rollback provably does not
/// roll the workload back — that is the whole of D9 — so preferring Git there
/// would be preferring the known-wrong answer. The presence of
/// `status.image.previous` is exactly the evidence that the digest has moved.
///
/// Pure: `cr` is the AppRafter Application CR, `argo` the Argo CD one.
pub fn classify_rollback_target(
    to: Option<&str>,
    cr: Option<&Value>,
    argo: &Value,
) -> CoreResult<RollbackTarget> {
    if let Some(raw) = to {
        let raw = raw.trim();
        if let Some(hex) = raw.strip_prefix("sha256:") {
            if !is_canonical_sha256_hex(hex) {
                return Err(CoreError::Cli(CliError::Other(format!(
                    "`--to {raw}` is not a canonical digest — expected \
                     `sha256:` followed by 64 lowercase hex characters."
                ))));
            }
            return Ok(RollbackTarget::Digest(raw.to_string()));
        }
        if raw.contains(':') {
            return Err(CoreError::Cli(CliError::Other(format!(
                "`--to {raw}` is neither an image digest nor a Git revision. \
                 Image digests are `sha256:<64 hex>`; Git refnames cannot \
                 contain `:`."
            ))));
        }
        return Ok(RollbackTarget::GitRevision(raw.to_string()));
    }

    if let Some(prev) = cr
        .and_then(|c| c.pointer("/status/image/previous/resolved"))
        .and_then(Value::as_str)
    {
        return Ok(RollbackTarget::Digest(prev.to_string()));
    }
    Ok(RollbackTarget::GitRevision(
        pick_previous_revision(argo)?.to_string(),
    ))
}

/// `true` for exactly 64 lowercase hex characters.
///
/// Case matters: OCI digests are canonically lowercase, and an uppercase
/// variant would be a different string to every registry and to the
/// operator's own validator, so accepting it here would produce a pin the
/// operator then rejects.
fn is_canonical_sha256_hex(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Turn whatever the user typed into the full `repo@sha256:…` the operator's
/// repository-identity guard expects (ADR 0059).
///
/// A bare `sha256:…` carries no repository, and the annotation must, so the
/// repository is recovered from a reference the CR itself already recorded —
/// `status.image.previous.resolved`, then `status.image.resolved`, then
/// `status.image.tag`. If the digest matches none of them we error rather
/// than guess: a guessed repository is how a pin ends up pointing at somebody
/// else's image.
pub fn compose_pin_reference(digest: &str, cr: &Value) -> CoreResult<String> {
    if digest.contains('@') || !digest.starts_with("sha256:") {
        // Already a full reference (or something we should not touch).
        return Ok(digest.to_string());
    }
    let image = cr.pointer("/status/image");
    let candidates = [
        image
            .and_then(|i| i.pointer("/previous/resolved"))
            .and_then(Value::as_str),
        image
            .and_then(|i| i.get("resolved"))
            .and_then(Value::as_str),
        image.and_then(|i| i.get("tag")).and_then(Value::as_str),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(repo) = reference_repository(c) {
            return Ok(format!("{repo}@{digest}"));
        }
    }
    Err(CoreError::Cli(CliError::Other(format!(
        "cannot tell which repository `{digest}` belongs to — the application \
         has recorded no resolved image yet. Pass the full reference \
         (`--to <repo>@{digest}`)."
    ))))
}

/// The `repo` part of `repo@sha256:…` or `repo:tag`.
fn reference_repository(reference: &str) -> Option<&str> {
    if let Some((repo, _)) = reference.split_once('@') {
        return Some(repo);
    }
    // `:` is only a tag separator when it comes after the last `/` — a
    // registry host may carry a port (`localhost:5000/x`).
    let last_slash = reference.rfind('/').map_or(0, |i| i + 1);
    match reference[last_slash..].rfind(':') {
        Some(i) => Some(&reference[..last_slash + i]),
        None => Some(reference),
    }
}

/// The SSA body that places (or, with `pin: None`, removes) the pin.
///
/// Carries NOTHING but the two annotations, which is what makes un-pinning
/// work: server-side apply prunes the keys this manager owns and no longer
/// lists. A body that also named a spec field would make `unpin` delete that
/// field too — the 2.10 egress defect at a new address.
pub fn pin_manifest(name: &str, namespace: &str, pin: Option<(&str, &str)>) -> serde_json::Value {
    let mut annotations = serde_json::Map::new();
    if let Some((reference, at)) = pin {
        annotations.insert("apprafter.io/image-pin".into(), json!(reference));
        annotations.insert("apprafter.io/image-pinned-at".into(), json!(at));
    }
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "annotations": Value::Object(annotations),
        },
    })
}

/// `true` when an Argo-CD-shaped field manager already owns the pin
/// annotation on this CR (ADR 0059).
///
/// If the user's own manifest declares the annotation then Git owns it, the
/// next sync reverts our write, and reporting success would be a lie. Refuse
/// instead. Same shape as `platform::egress_field_appears_git_managed`, and
/// for the same reason.
pub fn pin_appears_git_managed(cr: &Value) -> bool {
    let Some(entries) = cr
        .pointer("/metadata/managedFields")
        .and_then(Value::as_array)
    else {
        return false;
    };
    entries.iter().any(|e| {
        let manager = e.get("manager").and_then(Value::as_str).unwrap_or("");
        let is_argo = manager.contains("argocd")
            || manager.contains("argo-cd")
            || manager.contains("application-controller");
        is_argo
            && e.pointer("/fieldsV1/f:metadata/f:annotations/f:apprafter.io~1image-pin")
                .is_some()
    })
}

/// The Git-revision rollback patch body.
///
/// Built with `json!` rather than `format!`: the old hand-spliced string
/// produced malformed JSON for any revision containing a quote or a
/// backslash, and a patch body is not a place to discover that.
pub fn rollback_patch_body(revision: &str) -> String {
    json!({ "spec": { "source": { "targetRevision": revision } } }).to_string()
}

/// Pick the "previous" revision from `status.history`. History
/// is ordered chronologically (oldest first, newest last) with
/// monotonically increasing `id`. The previous entry is the
/// second-to-last; roll back to it.
///
/// Returns a string with a lifetime tied to `app` through the
/// `Value` borrow.
pub fn pick_previous_revision(app: &Value) -> CoreResult<&str> {
    let history = app
        .pointer("/status/history")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            CoreError::Cli(CliError::Other(
                "Application status.history is empty — no previous revision to roll back to. \
                 Pass `--to <rev>` explicitly."
                    .into(),
            ))
        })?;
    if history.len() < 2 {
        return Err(CoreError::Cli(CliError::Other(format!(
            "Application status.history contains {} entry — not enough to roll back to a \
             previous revision. Pass `--to <rev>` explicitly.",
            history.len()
        ))));
    }
    history[history.len() - 2]
        .get("revision")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CoreError::Cli(CliError::Other(
                "Previous status.history entry does not carry a `revision` field — corrupt CR?"
                    .into(),
            ))
        })
}

#[cfg(test)]
mod tests;
