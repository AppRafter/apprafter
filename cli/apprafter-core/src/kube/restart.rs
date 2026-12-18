// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Restart transport (WI-1105), beside [`KubeRemove`]'s conditional
//! writes and deliberately NOT a general editor or a manifest submitter:
//! two entry points, ONE wire shape, no caller-supplied resource, manager
//! or body, no retry, and typed verdicts that never quote the child's
//! stderr or an object body. The only two requests a confirmed restart
//! may send are the server-side applies ADR 0064 measured:
//!
//! * [`KubectlKube::restart_roll`] applies the WI-1102 roll body
//!   ([`crate::apps::restart::restart_roll_manifest`] — the pod-template
//!   annotation and nothing else) to ONE named Deployment in ONE named
//!   namespace under the one dedicated manager
//!   ([`APPRAFTER_CLI_RESTART_FIELD_MANAGER`]). The partial body owns
//!   exactly `f:spec.f:template.f:metadata.f:annotations` → its one key,
//!   so the operator's `replicas` and image are neither claimed nor
//!   contested; `--force-conflicts` migrates a pre-existing owner the way
//!   the CLI's own verb does.
//! * [`KubectlKube::restart_record`] applies the WI-1102 record body
//!   ([`crate::apps::restart::restart_record_manifest`]) to the workload's
//!   `apprafter.io/Application` CR under the SAME manager — the durable
//!   record the operator's one-time selector delete-and-recreate cannot
//!   drop from the Deployment.
//!
//! Both argvs are the CLI's own measured one
//! (`apply --server-side --field-manager=<the restart manager>
//! --force-conflicts -f <owner-only tempfile>`), over the reads' complete
//! child configuration — the Tools-resolved kubectl, `--kubeconfig <the
//! materialised copy>` (never the ambient one), `KUBECONFIG`, stdin null,
//! the mandatory no-cache marker as the LAST argv mutation (ADR 0072), the
//! child-only umask — bounded by the request timeout plus a grace. The
//! body travels by owner-only tempfile (never on the argv, never through
//! IPC), removed when the call returns, ambiguous ends included. A cancel
//! that already landed is the typed [`CoreError::Cancelled`] before
//! anything is built or spawned — nothing ran, nothing was written.
//!
//! # The identity guards ON the write itself
//!
//! Unlike the Remove transport's conditional delete, whose preconditions
//! ride in a DeleteOptions body, an apply's guards ride IN the applied
//! document: each Desktop SSA document is the unchanged WI-1102 builder
//! body with `metadata.uid` and `metadata.resourceVersion` added — the
//! two fields Kubernetes reads as server-side-apply PRECONDITIONS, and
//! strips from the applied configuration before ownership is computed, so
//! the restart manager still owns exactly its one annotation key and
//! nothing else. The apiserver re-checks both against the live object and
//! refuses the whole apply when either no longer matches — the
//! definitive `Conflict` verdict below — so a same-name replacement or a
//! post-read rewrite is refused on the WIRE, never patched. The caller
//! carries the identity it JUST re-verified (the freshness reads'
//! answer), so the guards bind the dispatch to the freshest answer the
//! cluster gave, not to the confirmation-time revision. What is
//! substantiated here is the outgoing document (pinned by the fixtures)
//! and this verdict table's treatment of `Conflict` as the precondition's
//! definitive refusal; how a given apiserver honors the precondition
//! fields is its own behavior, to be qualified against a real cluster —
//! never claimed by this module beyond the document and the fail-closed
//! handling.
//!
//! What the verdicts can and cannot prove is stated on each arm: exit 0 is
//! the apiserver's acceptance of THIS apply under THIS manager (for the
//! roll, a REQUEST — the pods are replaced by a controller afterwards);
//! a `Unauthorized`, `Forbidden`, `NotFound`, `Invalid` or `Conflict`
//! Status reason is a refusal the apiserver issued BEFORE any commit
//! (nothing was applied — `Conflict` names the metadata preconditions
//! refusing: the object under the name does not carry the reviewed
//! identity; `NotFound` names a kind nothing serves; `Invalid` names a
//! body it would not take, the absent-target creation attempt among
//! them); EVERY other end is `Unknown` — the apply may have landed,
//! nothing may retry. No precondition arm ever falls back: no retry, no
//! name-only re-send, no unconditional write. No raw child stderr,
//! response body or manifest value ever rides on any verdict — the
//! refusals carry the classified kind alone.
//!
//! The write path is crate-internal behind the [`KubeRestart`] seam (the
//! test seam is a recording substitute of the same trait, never a parallel
//! manager); the shipping implementation is [`KubectlKube`], which also
//! answers [`Kube::restart_transport`] so the confirmed execute door —
//! which lives beside its prepare, outside the access's own module — can
//! reach its writes through the access's one existing read accessor
//! without a second kubectl transport or an edit to
//! `cluster.rs`.

use std::io;
use std::path::Path;

use cli_providers::k8s::kubectl::APPRAFTER_CLI_RESTART_FIELD_MANAGER;
use serde::Serialize;
use serde_json::Value;

use super::{child_umask, io_error, Finished, Kube, KubeErrorKind, KubectlKube, KUBECTL_GRACE};
use crate::apps::restart::{restart_record_manifest, restart_roll_manifest};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::tools::ToolId;

#[cfg(test)]
mod tests;

/// What one restart roll apply answered (WI-1105). The one question a roll
/// answers is whether the apiserver ACCEPTED the pod-template annotation
/// under the dedicated manager — and only the server's own verdict decides.
/// An accepted apply is a roll REQUEST: the pods are replaced by a
/// controller over the seconds after it, so `Requested` never reads as
/// "pods replaced". Every ambiguous end stays ambiguous — never retried,
/// never claimed as a non-write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "roll", rename_all = "snake_case")]
pub enum KubeRestartRolled {
    /// kubectl exited 0: the apiserver accepted this apply — the
    /// pod-template annotation carries the restart manager's stamp. The
    /// document carried the reviewed uid and resourceVersion as metadata
    /// preconditions, so where the server honors them the acceptance is
    /// bound to THIS identity; the roll itself is REQUESTED, not the pods
    /// having been replaced.
    Requested,
    /// The apiserver's definitive 409 — the document's metadata
    /// preconditions refused: the object under that name does not carry
    /// the reviewed uid and resourceVersion (replaced or rewritten, or
    /// gone). NOTHING was applied; the reviewed facts are stale and no
    /// request is re-sent name-only or unconditionally — the caller
    /// prepares anew.
    Conflict,
    /// The apiserver refused the request BEFORE any commit (a 401, a 403, a
    /// kind nothing serves, a body it would not take): the classified kind
    /// alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// No definitive server verdict: the child ended or was stopped after
    /// (or before a provable) dispatch with anything else — an
    /// unrecognised or empty stderr, a reset or EOF after the request was
    /// dispatched, a 5xx, our deadline, the cancel. Whether the annotation
    /// was applied is NOT known. Truthfully ambiguous, never retried.
    Unknown,
}

/// What one restart record apply answered (WI-1105) — the same rule as
/// [`KubeRestartRolled`], for the CR's annotation. `Recorded` is the
/// apiserver's acceptance of the record on the object it addressed; it is
/// never claimed when the write did not definitively land, because a
/// record of a restart that may not have been requested is exactly the
/// false audit line the split exists to keep honest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum KubeRestartRecorded {
    /// kubectl exited 0: the apiserver accepted the record annotation
    /// under the dedicated manager — with the document's metadata
    /// preconditions binding the acceptance to the reviewed identity
    /// where the server honors them.
    Recorded,
    /// The apiserver's definitive 409 — the document's metadata
    /// preconditions refused: the CR under that name does not carry the
    /// reviewed uid and resourceVersion. NOTHING was applied; never
    /// retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused the request BEFORE any commit: the classified
    /// kind alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the record landed is NOT
    /// known. Truthfully ambiguous, never retried.
    Unknown,
}

/// The Restart write seam (WI-1105): the ONLY two writes the confirmed
/// restart executor may ask — the same two identity-bound server-side
/// applies [`KubectlKube`] owns, inverted behind a trait so the
/// orchestration can be tested over a recording substitute without
/// growing a second transport. The only shipping implementation is
/// [`KubectlKube`]; nothing here widens what may be asked (arbitrary
/// resources, managers, bodies or retries stay impossible). It extends
/// [`Kube`] because the confirmed execute also READS: the reviewed set is
/// freshly re-verified through the same seam before the first write, and
/// the identity each write then carries is the JUST-REVERIFIED answer's
/// own — uid and resourceVersion as the documents' metadata preconditions.
pub trait KubeRestart: Kube {
    /// Apply the roll body to ONE workload's Deployment —
    /// [`KubectlKube::restart_roll`]'s contract, unchanged.
    fn restart_roll(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRolled>;

    /// Apply the record body to ONE workload's Application CR —
    /// [`KubectlKube::restart_record`]'s contract, unchanged.
    fn restart_record(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRecorded>;
}

impl KubeRestart for KubectlKube {
    fn restart_roll(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRolled> {
        KubectlKube::restart_roll(self, name, namespace, uid, resource_version, at, cancel)
    }

    fn restart_record(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRecorded> {
        KubectlKube::restart_record(self, name, namespace, uid, resource_version, at, cancel)
    }
}

impl KubectlKube {
    /// The restart roll (WI-1105): ONE server-side apply of the WI-1102
    /// roll body — the pod-template annotation and nothing else — to the
    /// named Deployment in the named namespace, under the one dedicated
    /// manager, with the reviewed identity carried ON THE WRITE: the
    /// document adds `metadata.uid` and `metadata.resourceVersion`, the
    /// two fields server-side apply reads as preconditions, so a same-name
    /// replacement is refused on the wire, never patched. The name,
    /// namespace, uid, resourceVersion and timestamp are held to the
    /// Kubernetes object-name / nonempty-opaque rules BEFORE anything is
    /// built or spawned: a refused shape is a typed `Err` that proves
    /// nothing ran. `Ok` is the apiserver's verdict or the honest
    /// [`KubeRestartRolled::Unknown`]; a precondition conflict is the
    /// definitive [`KubeRestartRolled::Conflict`] — never a fallback.
    pub fn restart_roll(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRolled> {
        let (name, namespace, at) = reviewed_restart_identity(name, namespace, at)?;
        let (uid, resource_version) = reviewed_preconditions(uid, resource_version)?;
        let body = guarded_document(
            restart_roll_manifest(name, namespace, at),
            uid,
            resource_version,
        );
        match self.run_apply(&body, cancel)? {
            Some(out) => Ok(rolled_of(&out)),
            None => Ok(KubeRestartRolled::Unknown),
        }
    }

    /// The restart record (WI-1105): ONE server-side apply of the WI-1102
    /// record body — the annotation and nothing else — to the named
    /// workload's `apprafter.io/Application` CR, under the SAME manager as
    /// the roll, with the SAME metadata preconditions carried on the
    /// document. The caller decides WHEN a record may be asked (the
    /// executor applies it only to a workload whose CR the fresh reads
    /// answered, and never to invent one for an absent CR — an apply of
    /// this partial body against an absent object would otherwise CREATE
    /// one); this method applies exactly what it is given, bound to
    /// exactly the reviewed identity. `Ok` is the apiserver's verdict or
    /// the honest [`KubeRestartRecorded::Unknown`]; a precondition
    /// conflict is the definitive [`KubeRestartRecorded::Conflict`] —
    /// never a fallback.
    pub fn restart_record(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRecorded> {
        let (name, namespace, at) = reviewed_restart_identity(name, namespace, at)?;
        let (uid, resource_version) = reviewed_preconditions(uid, resource_version)?;
        let body = guarded_document(
            restart_record_manifest(name, namespace, at),
            uid,
            resource_version,
        );
        match self.run_apply(&body, cancel)? {
            Some(out) => Ok(recorded_of(&out)),
            None => Ok(KubeRestartRecorded::Unknown),
        }
    }

    /// One server-side apply run over the pinned client: the body by
    /// owner-only tempfile, the SAME complete configuration every read and
    /// the other writes get — the Tools-resolved kubectl, `--kubeconfig
    /// <the materialised copy>` (never the ambient one), `KUBECONFIG`,
    /// stdin null, the mandatory no-cache marker as the LAST argv mutation
    /// (ADR 0072), the child-only umask — bounded by the request timeout
    /// plus a grace. `Err` fires only where nothing has run (the entry
    /// cancel, a refused tempfile or marker, tool resolution, a spawn
    /// ENOENT — the create seam's own list); any other spawn failure may
    /// have surfaced while the child ran, so it is `Ok(None)`:
    /// dispatched-or-not unknown, `Unknown` at the verdicts, never a
    /// claimed non-write, never a retry. `Ok(Some)` is a finished child
    /// whose verdict the caller classifies.
    fn run_apply(&self, body: &Value, cancel: &CancellationToken) -> CoreResult<Option<Finished>> {
        cancel.check()?;
        // The builder's exact object, pretty-serialised as the create-only
        // write's tempfile body is.
        let bytes = body_bytes(body)?;
        // Owner-only from its first byte (WI-473), removed when dropped: the
        // body is handed to the pinned child by file path — private
        // transfer, never on the argv, never through IPC.
        let file = cli_core::owner_only::write_temp_file("apprafter-restart-", ".json", &bytes)
            .map_err(io_error)?;
        let mut cmd = match self.configured_command(&apply_args(file.path())) {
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
            // Only ENOENT proves the exec itself failed — no child ever ran,
            // no request was dispatched (spawn ENOENT is tool_not_found for
            // every tool, spec §3.1). ANY other I/O error may have surfaced
            // while the child ran: conservatively ambiguous.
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
        // No status at all is a child killed mid-flight — the deadline's
        // tree kill or the cancel's. The child RAN, so the request may have
        // been delivered: `Unknown`, never a bare `Cancelled` (that would
        // claim no write happened) and never a retry.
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

/// The server-side apply's argv after the client's flags (WI-1105): the
/// CLI's own measured shape — `apply --server-side
/// --field-manager=<the one restart manager> --force-conflicts -f <file>`.
/// The manager is pinned in Rust: no caller argument can rename the owner
/// the annotation is applied under, and a body carrying a second field
/// would make this manager an owner of that field too, so the BODIES are
/// pinned with it (the WI-1102 builders, one annotation key each). The
/// no-cache pair is appended later, LAST, by the marker decoration.
fn apply_args(body: &Path) -> Vec<String> {
    vec![
        "apply".to_string(),
        "--server-side".to_string(),
        format!("--field-manager={APPRAFTER_CLI_RESTART_FIELD_MANAGER}"),
        "--force-conflicts".to_string(),
        "-f".to_string(),
        body.display().to_string(),
    ]
}

/// A built body's exact bytes, pretty-serialised as the create-only write's
/// tempfile body is. A serialisation failure is impossible for the bodies
/// the WI-1102 builders render — and is still a typed `Err` fired before
/// any tempfile or child, never a panic.
fn body_bytes(body: &Value) -> CoreResult<Vec<u8>> {
    serde_json::to_vec_pretty(body)
        .map_err(|e| refused_at_the_door(&format!("serialise the restart apply body: {e}")))
}

/// The Desktop SSA document: the UNCHANGED WI-1102 builder body with the
/// reviewed identity added as `metadata.uid` and `metadata.resourceVersion`
/// — the two fields server-side apply reads as preconditions and strips
/// before ownership is computed, so the CLI's annotation body keeps its
/// exact shape and the restart manager still owns exactly its one
/// annotation key. The builder bodies stay the CLI's own; the guards are
/// this transport's addition, present on every write it dispatches.
fn guarded_document(body: Value, uid: &str, resource_version: &str) -> Value {
    let mut guarded = body;
    guarded["metadata"]["uid"] = serde_json::json!(uid);
    guarded["metadata"]["resourceVersion"] = serde_json::json!(resource_version);
    guarded
}

/// The precondition values at the door (WI-1105): opaque apiserver tokens,
/// used EXACTLY as given — nonempty and carrying no whitespace, never
/// trimmed or normalised into a different reviewed identity. A value that
/// could not be the reviewed one is refused as a typed `Err` fired BEFORE
/// anything is built, written or spawned, and `Err` never means "the write
/// may have landed".
fn reviewed_preconditions<'a>(
    uid: &'a str,
    resource_version: &'a str,
) -> CoreResult<(&'a str, &'a str)> {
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
    Ok((uid, resource_version))
}

/// The identity checks at the door (WI-1105): the workload name and
/// namespace must be Kubernetes object names, and the timestamp must be a
/// nonempty token carrying no whitespace (it is an annotation VALUE, and a
/// blank or whitespace-bearing one is not a timestamp the executor could
/// have stamped). The values are used EXACTLY as given — never trimmed or
/// normalised — so a value that could not be the reviewed one is refused
/// as a typed `Err` fired BEFORE anything is built, written or spawned,
/// and `Err` never means "the write may have landed".
fn reviewed_restart_identity<'a>(
    name: &'a str,
    namespace: &'a str,
    at: &'a str,
) -> CoreResult<(&'a str, &'a str, &'a str)> {
    if !is_dns_subdomain(name) {
        return Err(refused_at_the_door(
            "the workload name is not a Kubernetes object name",
        ));
    }
    if !is_dns_subdomain(namespace) {
        return Err(refused_at_the_door(
            "the workload namespace is not a Kubernetes object name",
        ));
    }
    if at.is_empty() || at.chars().any(char::is_whitespace) {
        return Err(refused_at_the_door(
            "the restart timestamp is empty or carries whitespace",
        ));
    }
    Ok((name, namespace, at))
}

/// The one pre-dispatch refusal shape (WI-1105): ours alone — a short
/// sentence, no server text — at a point that proves nothing was built,
/// written or spawned.
fn refused_at_the_door(detail: &str) -> CoreError {
    CoreError::Kube {
        kind: KubeErrorKind::Other,
        detail: format!("restart refused before dispatch: {detail}"),
    }
}

/// A Kubernetes object name: an RFC 1123 subdomain — the exact rule the
/// Remove transport holds the registration name to (`crate::kube::remove`'s
/// `is_dns_subdomain`, kept private to that transport's own callers),
/// restated here so this transport needs nothing of its sibling. Dot-
/// separated segments of at most 63 lowercase alphanumeric-or-hyphen
/// characters, each starting and ending alphanumeric, 253 characters in
/// all: a name the apiserver could never have given an object is refused
/// before anything is built, written or spawned.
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

/// The Kubernetes failure reason kubectl itself names, parsed from the
/// Status line it renders — `Error from server (<Reason>): …` — and from
/// the client's own 401 rendering, `error: You must be logged in to the
/// server (Unauthorized)`. The reason token is the ONLY evidence a refusal
/// verdict may use: free-form text elsewhere in the stderr — a conflict or
/// test-failure sentence in a generic 422, a not-found phrase inside a 5xx
/// — proves nothing and is never classified. The prefixes are matched
/// exactly as kubectl prints them; the first line that names a nonempty
/// reason wins. `None` when kubectl named no reason.
fn status_reason(stderr: &str) -> Option<&str> {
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

/// What one finished apply answered, before the roll/record split: one
/// classification for both writes and both implementations. The rule is
/// the Kubernetes failure reason kubectl ITSELF names in its Status line —
/// nothing else: exit 0 is the acceptance; an explicit `Conflict` reason
/// is the definitive precondition refusal (the document carried
/// `metadata.uid`/`metadata.resourceVersion`, and the object under the
/// name no longer carries them — with `--force-conflicts` set, no field
/// conflict can reach this answer instead); an explicit `Unauthorized`,
/// `Forbidden`, `NotFound` or `Invalid` reason is a refusal the apiserver
/// issued BEFORE any commit (a 401, a 403, a kind nothing serves, a body
/// it would not take — the absent-target creation attempt among them), so
/// nothing was applied. EVERY OTHER end — a generic 422, a 5xx, an
/// unrecognised or empty stderr, a reset or EOF after the request was
/// dispatched, a signal — is not a verdict: the apply MAY have landed.
/// No raw stderr text ever leaves this function.
enum ApplyVerdict {
    Accepted,
    Conflict,
    Refused { kind: KubeErrorKind },
    Unknown,
}

fn apply_verdict(out: &Finished) -> ApplyVerdict {
    if out.success {
        return ApplyVerdict::Accepted;
    }
    match status_reason(&out.stderr) {
        Some("Conflict") => ApplyVerdict::Conflict,
        Some("Unauthorized") => ApplyVerdict::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        Some("Forbidden") => ApplyVerdict::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        Some("NotFound") => ApplyVerdict::Refused {
            kind: KubeErrorKind::KindNotServed,
        },
        Some("Invalid") => ApplyVerdict::Refused {
            kind: KubeErrorKind::Other,
        },
        // A named-but-unrecognised reason, or no reason at all: not a
        // verdict.
        _ => ApplyVerdict::Unknown,
    }
}

/// What a finished roll apply answered (WI-1105), one classification for
/// both implementations.
fn rolled_of(out: &Finished) -> KubeRestartRolled {
    match apply_verdict(out) {
        ApplyVerdict::Accepted => KubeRestartRolled::Requested,
        ApplyVerdict::Conflict => KubeRestartRolled::Conflict,
        ApplyVerdict::Refused { kind } => KubeRestartRolled::Refused { kind },
        ApplyVerdict::Unknown => KubeRestartRolled::Unknown,
    }
}

/// What a finished record apply answered (WI-1105), one classification for
/// both implementations.
fn recorded_of(out: &Finished) -> KubeRestartRecorded {
    match apply_verdict(out) {
        ApplyVerdict::Accepted => KubeRestartRecorded::Recorded,
        ApplyVerdict::Conflict => KubeRestartRecorded::Conflict,
        ApplyVerdict::Refused { kind } => KubeRestartRecorded::Refused { kind },
        ApplyVerdict::Unknown => KubeRestartRecorded::Unknown,
    }
}
