// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The identity-conditional Remove transport (WI-1095), beside [`KubeCreate`]'s
//! create-only write — and deliberately NOT a general Kubernetes editor: two entry
//! points, ONE fixed endpoint, no caller-supplied URL, resource, patch or body, no
//! retry, and typed verdicts that never quote the child's stderr or an object body.
//! Both writes are inverted behind the crate-internal [`KubeRemove`] seam (WI-1097),
//! the one narrow dependency the confirmed remove executor drives.
//!
//! The only object this seam can touch is the reviewed AppProject registration
//! Application in Argo CD's own namespace ([`ARGOCD_NAMESPACE`]), named by a validated
//! Kubernetes object name (the reads' RFC 1123 subdomain rule, checked BEFORE anything
//! is built or spawned) together with the NONEMPTY `uid` and `resourceVersion` the
//! reviewed object carried. The identity check is the server's, not ours:
//!
//! * [`KubectlKube::delete_application`] sends ONE conditional DELETE —
//!   `delete --raw <the fixed endpoint>` with a v1 `DeleteOptions` body (WI-1093's
//!   loopback-verified wire shape: kubectl streams the file's bytes as the request's own
//!   body) whose `preconditions` carry BOTH the uid and the resourceVersion. The
//!   apiserver answers 409 when the object under that name no longer carries this exact
//!   identity, so a replacement parked under the same name is never hit, and a 404 is a
//!   confirmed disappearance. Every ambiguous end ([`KubeDeleted::Unknown`]) means the
//!   request MAY have landed: never retried, never claimed as a non-delete.
//! * [`KubectlKube::remove_finalizers`] sends ONE conditional keep-data JSON Patch —
//!   `patch --type=json --patch-file <owner-only tempfile>`, whose first three ops
//!   `test` the reviewed uid, the reviewed resourceVersion and the EXACT reviewed
//!   finalizers array before the one `replace` clears it. A JSON patch is applied
//!   atomically: a failed test changes nothing, and the transport reads the NEXT
//!   identity for a later conditional delete from the server's OWN response — never
//!   from the reviewed values, never inferred. The response proves that identity only
//!   when it IS the reviewed object (an argoproj.io/v1alpha1 Application with the exact
//!   reviewed name, Argo CD's namespace and uid, a NEW nonblank opaque resourceVersion
//!   distinct from the reviewed one, and finalizers either absent or genuinely empty);
//!   otherwise [`KubeFinalizersPatched::IdentityUnknown`] says so truthfully: a
//!   follow-up delete then has no honest preconditions and is not attempted.
//!
//! A refusal verdict is read ONLY from the Kubernetes failure reason kubectl itself
//! names in its Status line — `Error from server (<Reason>): …`, plus the client's own
//! 401 rendering (`error: You must be logged in to the server (Unauthorized)`).
//! Free-form text anywhere else in the stderr — a not-found phrase inside a 5xx, a
//! conflict or test-failure sentence in a generic 422 — proves nothing and is never
//! classified. Identity values are used byte-exact: nothing is trimmed or normalised
//! into a different reviewed identity, and a value that could not be the reviewed one
//! is refused before anything is built or spawned.
//!
//! Both writes reuse the reads' complete child configuration — the Tools-resolved
//! kubectl, `--kubeconfig <the materialised copy>` (never the ambient one), `KUBECONFIG`,
//! stdin null, the mandatory no-cache marker as the LAST argv mutation (ADR 0072), the
//! child-only umask — bounded by the request timeout plus a grace, and the body travels
//! by owner-only tempfile (never on the argv, never through IPC), removed when the call
//! returns, ambiguous ends included. A cancel that already landed is the typed
//! [`CoreError::Cancelled`] before anything is built or spawned — nothing ran, nothing
//! was written. No raw child stderr, response body or object value ever rides on any
//! verdict.

use std::io;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::{child_umask, io_error, Finished, Kube, KubeErrorKind, KubectlKube, KUBECTL_GRACE};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::rollup::ARGOCD_NAMESPACE;
use crate::tools::ToolId;

#[cfg(test)]
mod tests;

/// The reviewed object's API group-version and kind (WI-1095): the fixed endpoint's
/// path, and the only kind of document a patch answer may prove a next identity from —
/// a lookalike JSON object is no proof.
const APPLICATION_GROUP_VERSION: &str = "argoproj.io/v1alpha1";
const APPLICATION_KIND: &str = "Application";

/// What one conditional delete answered (WI-1095). The one question a Remove may answer
/// is whether the apiserver accepted the delete of THIS identity — and only the
/// server's own verdict decides: `Deleted` is its acceptance (kubectl's exit 0),
/// `AlreadyGone` is its definitive 404 (confirmed disappearance), `Conflict` its
/// definitive 409 (the preconditions refused: the object under that name does not carry
/// the reviewed uid and resourceVersion), and a 401 or a 403 is [`KubeDeleted::Refused`]
/// BEFORE any delete. Everything else — a nonzero end with empty or unrecognised
/// stderr, a reset or EOF after the request was dispatched, a timeout, a signal, a 5xx —
/// is [`KubeDeleted::Unknown`]: a delete may already have happened, so neither "deleted"
/// nor "not deleted" may be claimed and nothing may retry. No raw child stderr or
/// response body ever rides on any arm — the refusals carry the classified kind alone.
/// `Err` (never a variant here) covers only what PROVABLY happened before dispatch: a
/// cancel that already landed, a blank or unsafe identity, a refused tempfile or marker,
/// a spawn that failed before exec (ENOENT).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum KubeDeleted {
    /// kubectl exited 0: the apiserver accepted this exact identity's delete (the
    /// object carrying the reviewed uid AND resourceVersion now terminates).
    /// Confirmed absence is a different arm — [`KubeDeleted::AlreadyGone`].
    Deleted,
    /// The apiserver's definitive 404 — kubectl's own explicit `NotFound` Status
    /// reason: confirmed disappearance — nothing under that name answers, so there is
    /// nothing left to delete.
    AlreadyGone,
    /// The apiserver's definitive 409 — kubectl's own explicit `Conflict` Status
    /// reason: the preconditions refused, the object under that name does not carry
    /// the reviewed identity (it has been replaced or rewritten). NOTHING was deleted,
    /// and the reviewed object is not what a retry would hit: the registration must be
    /// re-reviewed, never re-deleted blind.
    Conflict,
    /// The apiserver refused BEFORE any delete (a 401 or a 403): the classified kind
    /// alone — no server text, no body.
    Refused { kind: KubeErrorKind },
    /// No definitive server verdict: the child ended or was stopped after (or before a
    /// provable) dispatch with anything else. Whether the delete landed is NOT known.
    /// Truthfully ambiguous, never retried.
    Unknown,
}

/// What one conditional keep-data finalizer patch answered (WI-1095). A confirmed patch
/// (`Patched`) carries the NEXT identity read from the server's OWN response — the only
/// pair a later conditional delete may use; [`KubeFinalizersPatched::IdentityUnknown`]
/// is the truthful answer when the response does not prove one for the reviewed object
/// (never a guessed resourceVersion, never the reviewed values re-used as if fresh). A
/// failed precondition test is the apiserver's definitive refusal of the WHOLE patch —
/// applied atomically, so NOTHING was changed ([`KubeFinalizersPatched::Conflict`]) —
/// and a 404 is the object already gone. Everything else after dispatch is
/// [`KubeFinalizersPatched::Unknown`]: the patch may have landed, nothing may retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum KubeFinalizersPatched {
    /// kubectl exited 0 AND the server's own response proved the next identity: the uid
    /// and resourceVersion IT returned (the resourceVersion the patch itself minted —
    /// not the reviewed one).
    Patched {
        /// The object's uid, as the server answered it (still the reviewed one).
        uid: String,
        /// The resourceVersion AFTER the patch, as the server answered it.
        resource_version: String,
    },
    /// kubectl exited 0, but the response does not prove a next identity for the
    /// reviewed object — not a JSON object, not an argoproj.io/v1alpha1 Application,
    /// foreign or partial metadata (a name, namespace or uid that is not the reviewed
    /// one, or missing), no NEW nonblank opaque resourceVersion (blank, or the
    /// reviewed one again), or finalizers neither absent nor a genuinely empty array
    /// (retained, reintroduced, or malformed). The patch may have landed; an honest
    /// follow-up delete has NO preconditions from this answer, so none is attempted.
    IdentityUnknown,
    /// The apiserver's definitive 409 — kubectl's own explicit `Conflict` Status
    /// reason: the whole patch was refused on a failed `test` op, applied
    /// atomically-nowhere, so NOTHING was changed by this patch. A generic 422 or 5xx
    /// that merely carries test-failure words is NOT that proof and stays Unknown.
    Conflict,
    /// The apiserver's definitive 404 — kubectl's own explicit `NotFound` Status
    /// reason: the object is already gone.
    AlreadyGone,
    /// The apiserver refused BEFORE any change (a 401 or a 403): the classified kind
    /// alone.
    Refused { kind: KubeErrorKind },
    /// Dispatched, no definitive verdict: whether the patch landed is NOT known.
    /// Truthfully ambiguous, never retried.
    Unknown,
}

/// The Remove write seam (WI-1097): the ONLY two writes the confirmed remove
/// executor may ask — the same two identity-conditional requests
/// [`KubectlKube`] owns, inverted behind a trait so the orchestration can be
/// tested over a recording substitute without growing a second transport. The
/// only shipping implementation is [`KubectlKube`]; nothing here widens what
/// may be asked (arbitrary resources, bodies or retries stay impossible). It
/// extends [`Kube`] because the confirmed execute also READS: the reviewed
/// set is freshly re-verified through the same seam before the first write.
pub trait KubeRemove: Kube {
    /// The conditional delete — [`KubectlKube::delete_application`]'s contract,
    /// unchanged.
    fn delete_application(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDeleted>;

    /// The conditional keep-data finalizer removal —
    /// [`KubectlKube::remove_finalizers`]' contract, unchanged.
    fn remove_finalizers(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        finalizers: &[String],
        cancel: &CancellationToken,
    ) -> CoreResult<KubeFinalizersPatched>;
}

impl KubeRemove for KubectlKube {
    fn delete_application(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDeleted> {
        KubectlKube::delete_application(self, name, uid, resource_version, cancel)
    }

    fn remove_finalizers(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        finalizers: &[String],
        cancel: &CancellationToken,
    ) -> CoreResult<KubeFinalizersPatched> {
        KubectlKube::remove_finalizers(self, name, uid, resource_version, finalizers, cancel)
    }
}

impl KubectlKube {
    /// The conditional delete of ONE reviewed registration Application (WI-1095): ONE
    /// request — `delete --raw <the fixed Argo Application endpoint in Argo CD's
    /// namespace>` with the v1 `DeleteOptions` body by owner-only tempfile — no retry,
    /// no fallback to a name-only delete. The name is held to the Kubernetes object-name
    /// rules and the uid/resourceVersion must be nonempty, all BEFORE anything is built
    /// or spawned: a refused identity is a typed `Err` that proves nothing ran.
    /// `Ok` is the apiserver's verdict or the honest [`KubeDeleted::Unknown`].
    pub fn delete_application(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDeleted> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        let url = applications_url(name);
        let bytes = body_bytes(
            &delete_options(uid, resource_version),
            "the DeleteOptions body",
        )?;
        match self.run_conditional(&bytes, |body| delete_args(&url, body), cancel)? {
            Some(out) => Ok(deleted_of(&out)),
            None => Ok(KubeDeleted::Unknown),
        }
    }

    /// The conditional keep-data finalizer removal of ONE reviewed registration
    /// Application (WI-1095): ONE JSON Patch request — `patch application.argoproj.io
    /// <name> -n argocd --type=json --patch-file <owner-only tempfile> -o json` — whose
    /// test ops bind the patch to the reviewed uid, the reviewed resourceVersion and the
    /// EXACT reviewed finalizers before the one `replace` clears them. The reviewed
    /// finalizer list must be nonempty and carry no blank finalizer (a patch with
    /// nothing to remove is no removal) — refused as a typed `Err` before anything is
    /// built or spawned. The answer's `Patched` identity is read from the SERVER's own
    /// response, never inferred; no retry, no name-only write.
    pub fn remove_finalizers(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        finalizers: &[String],
        cancel: &CancellationToken,
    ) -> CoreResult<KubeFinalizersPatched> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        if finalizers.is_empty()
            || finalizers
                .iter()
                .any(|f| f.is_empty() || f.chars().any(char::is_whitespace))
        {
            return Err(refused_at_the_door(
                "the reviewed finalizer list is empty or carries a blank or whitespace-bearing finalizer",
            ));
        }
        let bytes = body_bytes(
            &finalizers_patch(uid, resource_version, finalizers),
            "the finalizers patch",
        )?;
        match self.run_conditional(&bytes, |patch| patch_args(name, patch), cancel)? {
            Some(out) => Ok(finalizers_patched_of(&out, name, uid, resource_version)),
            None => Ok(KubeFinalizersPatched::Unknown),
        }
    }

    /// One conditional write run over the pinned client: the body by owner-only
    /// tempfile, the SAME complete configuration every read and the create-only write
    /// get — the Tools-resolved kubectl, `--kubeconfig <the materialised copy>` (never
    /// the ambient one), `KUBECONFIG`, stdin null, the mandatory no-cache marker as the
    /// LAST argv mutation (ADR 0072), the child-only umask — bounded by the request
    /// timeout plus a grace. `Err` fires only where nothing has run (the entry cancel, a
    /// refused tempfile or marker, tool resolution, a spawn ENOENT — the create seam's
    /// own list); any other spawn failure may have surfaced while the child ran, so it
    /// is `Ok(None)`: dispatched-or-not unknown, `Unknown` at the verdicts, never a
    /// claimed non-write, never a retry. `Ok(Some)` is a finished child whose verdict
    /// the caller classifies.
    pub(super) fn run_conditional(
        &self,
        body: &[u8],
        args_for: impl FnOnce(&Path) -> Vec<String>,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Finished>> {
        cancel.check()?;
        // Owner-only from its first byte (WI-473), removed when dropped: the body is
        // handed to the pinned child by file path — private transfer, never on the
        // argv, never through IPC.
        let file = cli_core::owner_only::write_temp_file("apprafter-remove-", ".json", body)
            .map_err(io_error)?;
        let mut cmd = match self.configured_command(&args_for(file.path())) {
            Ok(cmd) => cmd,
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        if let Err(e) = self.no_cache_marker(&mut cmd) {
            drop(file);
            return Err(e);
        }
        child_umask(&mut cmd);
        let deadline = self.ctx.request_timeout() + KUBECTL_GRACE;
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            // Only ENOENT proves the exec itself failed — no child ever ran, no request
            // was dispatched (spawn ENOENT is tool_not_found for every tool, spec §3.1:
            // ask the resolver again so the error is the typed one it gives). ANY other
            // I/O error may have surfaced while the child ran: conservatively ambiguous.
            Err(e) => {
                drop(file);
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                    return Err(io_error(e));
                }
                return Ok(None);
            }
        };
        drop(file);
        // No status at all is a child killed mid-flight — the deadline's tree kill or
        // the cancel's. The child RAN, so the request may have been delivered:
        // `Unknown`, never a bare `Cancelled` (that would claim no write happened) and
        // never a retry.
        if out.status.is_none() {
            return Ok(None);
        }
        Ok(Some(Finished {
            success: out.status.is_some_and(|s| s.success()),
            exit: out.status.and_then(|s| s.code()),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }))
    }
}

/// The one endpoint this seam addresses (WI-1095): the reviewed registration's
/// Application object in Argo CD's own namespace — a fixed API path whose only variable
/// part is the object name, held to the object-name rules before the string is built.
/// No other group, version, resource or namespace can be reached through this seam.
fn applications_url(name: &str) -> String {
    format!("/apis/{APPLICATION_GROUP_VERSION}/namespaces/{ARGOCD_NAMESPACE}/applications/{name}")
}

/// A Kubernetes object name: an RFC 1123 subdomain — the exact rule the reads hold the
/// registration names to (`crate::apps`' `is_dns_subdomain`, kept private to that
/// layer's own callers), restated here so the transport needs nothing of the layer
/// above it. Dot-separated segments of at most 63 lowercase alphanumeric-or-hyphen
/// characters, each starting and ending alphanumeric, 253 characters in all: a name the
/// apiserver could never have given an object is refused before anything is built,
/// written or spawned — and can never reach an argv or a URL path.
fn is_dns_subdomain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|segment| {
            !segment.is_empty()
                && segment.len() <= 63
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-')
                && segment.starts_with(|b: char| b.is_ascii_alphanumeric())
                && segment.ends_with(|b: char| b.is_ascii_alphanumeric())
        })
}

/// The identity checks at the door (WI-1095): the name must be a Kubernetes object
/// name, and the uid and resourceVersion must be nonempty opaque tokens carrying no
/// whitespace. The values are used EXACTLY as given — never trimmed or normalised into
/// a different reviewed identity — so a value that could not be the reviewed one is
/// refused as a typed `Err` fired BEFORE anything is built, written or spawned, and
/// `Err` never means "the write may have landed".
fn reviewed_identity<'a>(
    name: &'a str,
    uid: &'a str,
    resource_version: &'a str,
) -> CoreResult<(&'a str, &'a str, &'a str)> {
    if !is_dns_subdomain(name) {
        return Err(refused_at_the_door(
            "the registration name is not a Kubernetes object name",
        ));
    }
    if uid.is_empty() || uid.chars().any(char::is_whitespace) {
        return Err(refused_at_the_door(
            "the reviewed uid is empty or carries whitespace",
        ));
    }
    if resource_version.is_empty() || resource_version.chars().any(char::is_whitespace) {
        return Err(refused_at_the_door(
            "the reviewed resourceVersion is empty or carries whitespace",
        ));
    }
    Ok((name, uid, resource_version))
}

/// The one pre-dispatch refusal shape (WI-1095): ours alone — a short sentence, no
/// server text — at a point that proves nothing was built, written or spawned.
fn refused_at_the_door(detail: &str) -> CoreError {
    CoreError::Kube {
        kind: KubeErrorKind::Other,
        detail: format!("remove refused before dispatch: {detail}"),
    }
}

/// A built body's exact bytes, pretty-serialised as the create-only write's tempfile
/// body is. A serialisation failure is impossible for the bodies this module builds —
/// and is still a typed `Err` fired before any tempfile or child, never a panic.
pub(super) fn body_bytes(body: &Value, what: &str) -> CoreResult<Vec<u8>> {
    serde_json::to_vec_pretty(body)
        .map_err(|e| refused_at_the_door(&format!("serialise {what}: {e}")))
}

/// The v1 `DeleteOptions` body the conditional delete sends: BOTH preconditions, the
/// uid and the resourceVersion the reviewed object carried — the apiserver re-checks
/// them against the object under that name and refuses with a 409 when either no longer
/// matches. Built here alone: no caller body, and no grace or propagation decisions
/// beyond Argo CD's own defaults.
pub(super) fn delete_options(uid: &str, resource_version: &str) -> Value {
    serde_json::json!({
        "apiVersion": "v1",
        "kind": "DeleteOptions",
        "preconditions": {
            "uid": uid,
            "resourceVersion": resource_version,
        }
    })
}

/// The ONE JSON Patch the keep-data finalizer removal sends: three `test` ops FIRST —
/// the reviewed uid, the reviewed resourceVersion, the EXACT reviewed finalizers array
/// — then the one `replace` that clears the array. The apiserver applies a JSON patch
/// atomically: if any test fails, nothing is changed, so the patch can only ever clear
/// the finalizers of the object that still carries the reviewed identity and the
/// reviewed finalizers. Built here alone; no caller-supplied patch.
fn finalizers_patch(uid: &str, resource_version: &str, finalizers: &[String]) -> Value {
    serde_json::json!([
        { "op": "test", "path": "/metadata/uid", "value": uid },
        { "op": "test", "path": "/metadata/resourceVersion", "value": resource_version },
        { "op": "test", "path": "/metadata/finalizers", "value": finalizers },
        { "op": "replace", "path": "/metadata/finalizers", "value": [] }
    ])
}

/// The conditional delete's argv after the client's flags: `delete --raw <the fixed
/// endpoint> -f <owner-only tempfile>` — the body travels by file path to the pinned
/// child (never on the argv, never through IPC), as the create-only write's manifest
/// does; kubectl streams the file's bytes as the DELETE's own body (WI-1093's
/// loopback-verified shape). The no-cache pair is appended later, LAST, by the marker
/// decoration.
pub(super) fn delete_args(url: &str, body: &Path) -> Vec<String> {
    vec![
        "delete".to_string(),
        "--raw".to_string(),
        url.to_string(),
        "-f".to_string(),
        body.display().to_string(),
    ]
}

/// The conditional finalizer removal's argv after the client's flags: `patch
/// application.argoproj.io <name> -n argocd --type=json --patch-file <owner-only
/// tempfile> -o json` — the patch travels by file path (never on the argv), the type is
/// pinned (JSON Patch is the only kind whose `test` ops bind a write to an identity),
/// and `-o json` makes kubectl print the server's OWN response object, whose
/// uid/resourceVersion are the only honest next identity. The no-cache pair is appended
/// later, LAST.
fn patch_args(name: &str, patch: &Path) -> Vec<String> {
    vec![
        "patch".to_string(),
        "application.argoproj.io".to_string(),
        name.to_string(),
        "-n".to_string(),
        ARGOCD_NAMESPACE.to_string(),
        "--type=json".to_string(),
        "--patch-file".to_string(),
        patch.display().to_string(),
        "-o".to_string(),
        "json".to_string(),
    ]
}

/// What a finished conditional delete answered (WI-1095), one classification for both
/// implementations. The rule is the Kubernetes failure reason kubectl ITSELF names in
/// its Status line — nothing else: exit 0 is the acceptance; an explicit `Conflict`
/// reason is the definitive precondition refusal; an explicit `NotFound` reason is
/// confirmed disappearance (even where the message carries no English "not found");
/// the standard 401/403 shapes are the classified kinds alone. EVERY OTHER end — a
/// generic 422 or 5xx reason, free-form text that merely says "not found" or
/// "conflict", an unrecognised or empty stderr, a reset or EOF after the request was
/// dispatched, a signal — is [`KubeDeleted::Unknown`]: kubectl exiting nonzero does
/// NOT prove no delete, because the connection may have died after the apiserver
/// accepted it. No raw stderr text ever leaves this function.
pub(super) fn deleted_of(out: &Finished) -> KubeDeleted {
    if out.success {
        return KubeDeleted::Deleted;
    }
    match status_reason(&out.stderr) {
        Some("Conflict") => KubeDeleted::Conflict,
        Some("NotFound") => KubeDeleted::AlreadyGone,
        Some("Forbidden") => KubeDeleted::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        Some("Unauthorized") => KubeDeleted::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        // A named-but-unrecognised reason, or no reason at all: not a verdict.
        _ => KubeDeleted::Unknown,
    }
}

/// What a finished conditional finalizer patch answered (WI-1095), one classification
/// for both implementations. Exit 0 is a confirmed patch ONLY when the response itself
/// proves the next identity of the reviewed object — otherwise the truth is
/// [`KubeFinalizersPatched::IdentityUnknown`]. The refusals the transport can prove are
/// the Status reasons kubectl ITSELF names: an explicit `Conflict` reason (the whole
/// patch refused on a failed `test` op, atomically — nothing changed), an explicit
/// `NotFound` reason, and the standard 401/403 shapes. A generic 422 or 5xx that
/// merely carries test-failure, not-found, conflict or auth words is NOT a verdict —
/// [`KubeFinalizersPatched::Unknown`] — and neither is any free-form stderr. No raw
/// stderr text or object body ever leaves this function — the `Patched` identity is
/// the response's own metadata pair, nothing else of it.
fn finalizers_patched_of(
    out: &Finished,
    reviewed_name: &str,
    reviewed_uid: &str,
    reviewed_resource_version: &str,
) -> KubeFinalizersPatched {
    if out.success {
        return match identity_of(
            &out.stdout,
            reviewed_name,
            reviewed_uid,
            reviewed_resource_version,
        ) {
            Some((uid, resource_version)) => KubeFinalizersPatched::Patched {
                uid,
                resource_version,
            },
            None => KubeFinalizersPatched::IdentityUnknown,
        };
    }
    match status_reason(&out.stderr) {
        Some("Conflict") => KubeFinalizersPatched::Conflict,
        Some("NotFound") => KubeFinalizersPatched::AlreadyGone,
        Some("Forbidden") => KubeFinalizersPatched::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        Some("Unauthorized") => KubeFinalizersPatched::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        _ => KubeFinalizersPatched::Unknown,
    }
}

/// The Kubernetes failure reason kubectl itself names, parsed from the Status line it
/// renders — `Error from server (<Reason>): …` — and from the client's own 401
/// rendering, `error: You must be logged in to the server (Unauthorized)`. The reason
/// token is the ONLY evidence a refusal verdict may use: free-form text elsewhere in
/// the stderr — a not-found phrase inside a 5xx, a conflict or test-failure sentence
/// in a generic 422 — proves nothing and is never classified. The prefixes are matched
/// exactly as kubectl prints them; the first line that names a nonempty reason wins.
/// `None` when kubectl named no reason.
pub(super) fn status_reason(stderr: &str) -> Option<&str> {
    const SERVER: &str = "Error from server (";
    const MUST_LOGIN: &str = "error: You must be logged in to the server (";
    for line in stderr.lines() {
        let line = line.trim_start();
        let after = if let Some(rest) = line.strip_prefix(SERVER) {
            rest
        } else if let Some(rest) = line.strip_prefix(MUST_LOGIN) {
            rest
        } else {
            continue;
        };
        let Some(end) = after.find(')') else {
            continue;
        };
        let reason = &after[..end];
        if !reason.is_empty() {
            return Some(reason);
        }
    }
    None
}

/// The next identity the patch may carry, proven from the server's OWN response —
/// never inferred (WI-1095). The answer must BE the reviewed object: an
/// argoproj.io/v1alpha1 Application whose metadata carries the EXACT reviewed name
/// (byte-exact, never normalised), Argo CD's namespace and the reviewed uid — and a
/// NEW nonblank opaque resourceVersion, different from the reviewed one (a patch that
/// minted no new resourceVersion proved nothing to chain a conditional delete onto).
/// The finalizers must be absent or a genuinely empty array. A retained or
/// reintroduced finalizer, foreign or partial metadata, the reviewed resourceVersion
/// again, whitespace in the new resourceVersion, or malformed finalizers are the
/// truthful `None` — [`KubeFinalizersPatched::IdentityUnknown`], and no follow-up
/// delete gets a precondition from them.
fn identity_of(
    stdout: &[u8],
    reviewed_name: &str,
    reviewed_uid: &str,
    reviewed_resource_version: &str,
) -> Option<(String, String)> {
    let v: Value = serde_json::from_slice(stdout).ok()?;
    if v.get("kind")?.as_str()? != APPLICATION_KIND {
        return None;
    }
    if v.get("apiVersion")?.as_str()? != APPLICATION_GROUP_VERSION {
        return None;
    }
    let metadata = v.get("metadata")?;
    let name = metadata.get("name")?.as_str()?;
    let namespace = metadata.get("namespace")?.as_str()?;
    let uid = metadata.get("uid")?.as_str()?;
    let resource_version = metadata.get("resourceVersion")?.as_str()?;
    if name != reviewed_name || namespace != ARGOCD_NAMESPACE || uid != reviewed_uid {
        return None;
    }
    if resource_version.is_empty()
        || resource_version.chars().any(char::is_whitespace)
        || resource_version == reviewed_resource_version
    {
        return None;
    }
    match metadata.get("finalizers") {
        // Absent is one genuine post-patch shape; the other is a genuinely empty array.
        None => {}
        Some(Value::Array(finalizers)) if finalizers.is_empty() => {}
        // A retained or reintroduced finalizer, or a malformed shape (a string, null,
        // …) proves no cleared array.
        _ => return None,
    }
    Some((uid.to_string(), resource_version.to_string()))
}
