// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Rollback transport (WI-1112 reads, WI-1114 writes), beside [`Kube`]'s
//! plain reads and the other write seams — and deliberately NOT a wider
//! `get`, a general editor or a manifest submitter. Each half is ONE
//! entry point set, ONE wire shape per request, no caller-supplied resource,
//! manager or body, no retry, and typed verdicts that never quote the
//! child's stderr or an object body.
//!
//! # The read half (WI-1112)
//!
//! [`KubectlKube::get_workload_cr_with_managed_fields`] GETs ONE named
//! workload's `apprafter.io/Application` CR in ONE named namespace WITH its
//! actual `metadata.managedFields` — the CLI's own
//! `kubectl get <resource> --show-managed-fields <name> -n <ns> -o json`
//! argv ([`workload_cr_managed_fields_args`]). kubectl STRIPS
//! `metadata.managedFields` from a plain `get -o json`, and a guard built
//! on that stripped answer sees an empty owner list, concludes nobody owns
//! the pin annotation, and can never fire — the shipped dead-guard defect
//! the CLI fixed with exactly this flag (WI-1112: the Desktop twin must
//! inherit the fix, not the defect). The answer rides the SAME B1 404 rule
//! as every read ([`super::get_of`]): `Ok(None)` is only ever the
//! apiserver's own `NotFound` (an absent CR is a fact), while every other
//! failure — a 403 among them — is the read's own classified `Err`, never
//! folded into a fact and never read as absence. The read rides the SAME
//! managed child as every read — the Tools-resolved kubectl, `--kubeconfig
//! <the materialised copy>` (never the ambient one), the request timeout,
//! the mandatory no-cache marker as the LAST argv mutation (ADR 0072) —
//! through [`KubectlKube::run`].
//!
//! # The write half (WI-1114)
//!
//! The only two requests a CONFIRMED rollback may send, each bound to the
//! identity the execute JUST re-verified:
//!
//! * [`KubectlKube::patch_registration_target_revision`] sends ONE
//!   conditional merge patch — `patch application.argoproj.io <name> -n
//!   argocd --type=merge --patch-file <owner-only tempfile>` — whose body is
//!   the shared WI-1109 builder's body ([`crate::apps::rollback::
//!   rollback_patch_body`], `spec.source.targetRevision` and NOTHING else)
//!   with `metadata.uid` and `metadata.resourceVersion` added. For an
//!   update-shaped write those two fields are the apiserver's own identity
//!   check: the resourceVersion makes the patch an optimistic-concurrency
//!   update (a mismatched one is the definitive 409), and a uid that no
//!   longer matches is refused with it — so a same-named replacement or a
//!   post-read rewrite is refused on the wire, never patched, and the patch
//!   changes ONLY the one intended field.
//! * [`KubectlKube::apply_workload_pin`] sends ONE server-side apply —
//!   `apply --server-side --field-manager=<the one pin manager>
//!   --force-conflicts -f <owner-only tempfile>` under
//!   [`APPRAFTER_CLI_PIN_FIELD_MANAGER`] — of the shared WI-1109 pin body
//!   ([`crate::apps::rollback::pin_manifest`]: the two pin annotations and
//!   nothing else) with the SAME two identity guards added in the document
//!   (GOTCHA-935's shape: SSA reads them as preconditions and strips them
//!   before ownership is computed, so the pin manager still owns exactly its
//!   two annotation keys). The caller decides WHEN a pin may be asked — the
//!   executor refuses to emit this sparse apply at all when the pin manager
//!   owns other fields the apply would prune — and this method applies
//!   exactly what it is given, bound to exactly the reviewed identity.
//!
//! Both write argvs preserve the CLI's own wire semantics (the CLI's merge
//! patch body, the CLI's measured SSA shape and manager) with only the
//! identity guards added natively; the bodies travel by owner-only tempfile
//! (never on the argv, never through IPC — the CLI's `-p <json>` and `-f -`
//! stdin shapes carry the same bytes), removed when the call returns,
//! ambiguous ends included. A cancel that already landed is the typed
//! [`CoreError::Cancelled`] before anything is built or spawned — nothing
//! ran, nothing was written.
//!
//! # What the verdicts can and cannot prove
//!
//! Stated on each arm, one shared classifier ([`verdict_of`]): exit 0 is the
//! apiserver's acceptance of THIS request — for the patch, a REQUEST (Argo
//! CD re-renders in its own reconcile cycle afterwards; nothing here claims
//! a sync or a rollout); for the pin, the pin annotation placed. An
//! explicit `Conflict` reason is the identity guards' definitive refusal
//! (the object under the name does not carry the reviewed uid and
//! resourceVersion — nothing was written, never retried, never re-sent
//! name-only); an explicit `Unauthorized`, `Forbidden`, `NotFound` or
//! `Invalid` reason is a refusal the apiserver issued BEFORE any commit.
//! EVERY other end is `Unknown` — the write may have landed, nothing may
//! retry. No raw child stderr, response body or manifest value ever rides
//! on any verdict.
//!
//! The path is crate-internal behind the [`KubeRollback`] read seam and the
//! [`KubeRollbackWrite`] write seam (the test seam for the orchestration is
//! a recording substitute of the write trait, never a parallel manager);
//! the shipping implementation is [`KubectlKube`], which answers
//! [`Kube::rollback_reads`](super::Kube::rollback_reads) and
//! [`Kube::rollback_writes`](super::Kube::rollback_writes) so the prepare
//! and execute doors — which live beside their siblings in
//! `apps::rollback`, outside the access's own module — can reach them
//! through the access's one existing read accessor without a second
//! kubectl transport or an edit to `cluster.rs`.

use std::io;
use std::path::Path;

use cli_providers::k8s::kubectl::APPRAFTER_CLI_PIN_FIELD_MANAGER;
use serde::Serialize;
use serde_json::Value;

use super::{
    child_umask, get_of, io_error, Finished, Kube, KubeErrorKind, KubeGet, KubeScope, KubectlKube,
    KUBECTL_GRACE,
};
use crate::apps::rollback::{pin_manifest, rollback_patch_body};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::rollup::ARGOCD_NAMESPACE;
use crate::tools::ToolId;

/// The ONE resource this transport reads — the workload's AppRafter
/// `Application` CR, pinned here: no caller argument can aim the read at
/// another kind.
pub const WORKLOAD_CR_RESOURCE: &str = "application.apprafter.io";

/// The EXACT argv of the pin's ownership-preserving CR read, after the
/// client's flags: `get application.apprafter.io --show-managed-fields <name>
/// -n <namespace> -o json`. The flag sits BEFORE the object name (the CLI's
/// own `kubectl_get_args` rule), so kubectl parses it as a flag rather than a
/// second positional resource.
pub fn workload_cr_managed_fields_args(name: &str, namespace: &str) -> Vec<String> {
    let mut argv = KubeGet {
        resource: WORKLOAD_CR_RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
    .args();
    argv.insert(2, "--show-managed-fields".to_string());
    argv
}

/// The rollback prepare's one managed-fields read (WI-1112), beside
/// [`Kube`]'s plain reads: GET ONE named workload's AppRafter CR WITH its
/// actual `metadata.managedFields`, so the pin's ownership question is
/// answered from the apiserver's own answer and never from output a client
/// silently stripped. The pin's contract, kept narrow by construction:
///
/// * `Ok(Some)` is the CR as the apiserver holds it — managedFields
///   included;
/// * `Ok(None)` is the apiserver's own `NotFound` — an absent CR, a fact the
///   caller words its own way (a pin cannot create it);
/// * `Err` is every other end, classified (a 403 stays `Forbidden`): a
///   DENIED ownership answer is an error, never an ownerless one.
///
/// Only ever a GET: the trait carries no write, no retry and no second
/// resource.
pub trait KubeRollback: Kube {
    /// The workload CR named `name` in `namespace`, with managedFields.
    fn get_workload_cr_with_managed_fields(
        &self,
        name: &str,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>>;
}

impl KubeRollback for KubectlKube {
    fn get_workload_cr_with_managed_fields(
        &self,
        name: &str,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>> {
        let out = self
            .run(&workload_cr_managed_fields_args(name, namespace), cancel)?
            .map_err(io_error)?;
        get_of(WORKLOAD_CR_RESOURCE, &out)
    }
}

/// What one conditional `targetRevision` patch answered (WI-1114). `Patched`
/// is the apiserver's acceptance of the ONE conditional merge patch — the
/// revision change REQUESTED; Argo CD re-renders the registration in its own
/// reconcile cycle afterwards, so nothing here ever claims a sync or a
/// completed rollout. `Conflict` is the identity guards' definitive refusal
/// (nothing was written; the reviewed facts are stale and the caller
/// prepares anew); `Refused` is a pre-commit refusal (the classified kind
/// alone); `Unknown` is every ambiguous end — the patch may have landed,
/// nothing may retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "patch", rename_all = "snake_case")]
pub enum KubeRevisionPatched {
    /// kubectl exited 0: the apiserver accepted the patch, whose document
    /// carried the just-reverified uid and resourceVersion — where the
    /// server honors them the acceptance is bound to THIS identity. The
    /// revision change is REQUESTED, not synced.
    Patched,
    /// The apiserver's definitive 409 — the patch's identity guards refused:
    /// the object under that name does not carry the reviewed uid and
    /// resourceVersion (replaced or rewritten, or gone). NOTHING was
    /// patched; never retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused BEFORE any commit (a 401, a 403, a kind nothing
    /// serves, a body it would not take): the classified kind alone — no
    /// server text. Nothing was patched.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// No definitive server verdict: the child ended or was stopped after
    /// (or before a provable) dispatch with anything else. Whether the patch
    /// landed is NOT known. Truthfully ambiguous, never retried.
    Unknown,
}

/// What one pin server-side apply answered (WI-1114) — the same rule as
/// [`KubeRevisionPatched`], for the workload CR's two pin annotations under
/// the one pin manager. `Pinned` is the apiserver's acceptance of the pin —
/// the annotations exist on the reviewed identity from this moment; the
/// workload's image move is the operator's to reconcile afterwards, and no
/// arm claims the rollout completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "pin", rename_all = "snake_case")]
pub enum KubePinApplied {
    /// kubectl exited 0: the apiserver accepted the pin apply under the pin
    /// manager, the document's metadata preconditions binding the
    /// acceptance to the reviewed identity where the server honors them.
    Pinned,
    /// The apiserver's definitive 409 — the document's identity guards
    /// refused: the CR under that name does not carry the reviewed uid and
    /// resourceVersion. NOTHING was applied; never retried, never re-sent
    /// name-only.
    Conflict,
    /// The apiserver refused BEFORE any commit: the classified kind alone —
    /// no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the pin landed is NOT
    /// known. Truthfully ambiguous, never retried.
    Unknown,
}

/// What one release server-side apply answered (WI-1121) — the same rule
/// as [`KubePinApplied`], for the SAME sparse apply shape with the pin
/// body's annotations left EMPTY: the release apply prunes exactly what the
/// pin manager's MAIN `Apply` entry owned. `Released` is the apiserver's
/// acceptance of the release — the ownership change REQUESTED; whether the
/// annotation is gone and whether the workload rolls forward is the
/// operator's reconcile to show afterwards, and no arm claims either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "pin", rename_all = "snake_case")]
pub enum KubePinReleased {
    /// kubectl exited 0: the apiserver accepted the guarded release apply
    /// under the pin manager, the document's metadata preconditions binding
    /// the acceptance to the reviewed identity where the server honors
    /// them. The release is REQUESTED — never claimed as the annotation
    /// being gone or the workload having moved.
    Released,
    /// The apiserver's definitive 409 — the document's identity guards
    /// refused: the CR under that name does not carry the reviewed uid and
    /// resourceVersion. NOTHING was applied; never retried, never re-sent
    /// name-only.
    Conflict,
    /// The apiserver refused BEFORE any commit: the classified kind alone —
    /// no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the release landed is NOT
    /// known. Truthfully ambiguous, never retried.
    Unknown,
}

/// The Rollback write seam (WI-1114): the ONLY two writes a confirmed
/// rollback executor may ask — the one conditional `targetRevision` patch
/// and the one pin server-side apply [`KubectlKube`] owns, inverted behind a
/// trait so the orchestration can be tested over a recording substitute
/// without growing a second transport. The only shipping implementation is
/// [`KubectlKube`]; nothing here widens what may be asked (arbitrary
/// resources, managers, bodies or retries stay impossible). It extends
/// [`Kube`] because the confirmed execute also READS: the reviewed rollback
/// is freshly re-verified through the same seam before the first write, and
/// the identity each write carries is the JUST-REVERIFIED answer's own.
pub trait KubeRollbackWrite: Kube {
    /// Send the ONE conditional `targetRevision` merge patch to the named
    /// registration in Argo CD's namespace —
    /// [`KubectlKube::patch_registration_target_revision`]'s contract,
    /// unchanged. The revision arrives through the shared builder's body
    /// plus the identity guards; the caller holds uid/resourceVersion from
    /// the reads it JUST re-verified.
    fn patch_registration_target_revision(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        revision: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRevisionPatched>;

    /// Send the ONE pin server-side apply to the named workload CR —
    /// [`KubectlKube::apply_workload_pin`]'s contract, unchanged. The
    /// reference and timestamp arrive through the shared builder's body plus
    /// the identity guards, under the ONE pin manager; the caller holds
    /// uid/resourceVersion from the reads it JUST re-verified, and answers
    /// for the sparse-apply ownership check before it calls. (Eight
    /// arguments: every one is a fact the reviewed pin held — none is
    /// derivable from another.)
    #[allow(clippy::too_many_arguments)]
    fn apply_workload_pin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        reference: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinApplied>;
}

impl KubeRollbackWrite for KubectlKube {
    fn patch_registration_target_revision(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        revision: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRevisionPatched> {
        KubectlKube::patch_registration_target_revision(
            self,
            name,
            uid,
            resource_version,
            revision,
            cancel,
        )
    }

    fn apply_workload_pin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        reference: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinApplied> {
        KubectlKube::apply_workload_pin(
            self,
            name,
            namespace,
            uid,
            resource_version,
            reference,
            at,
            cancel,
        )
    }
}

/// The confirmed unpin's write seam (WI-1121): the ONE write a confirmed
/// unpin executor may ask — the one release server-side apply
/// [`KubectlKube`] owns, inverted behind a trait so the orchestration can
/// be tested over a recording substitute without growing a second
/// transport. The only shipping implementation is [`KubectlKube`]; nothing
/// here widens what may be asked (arbitrary resources, managers, bodies, a
/// pin placement, a create or a retry stay impossible). It extends
/// [`Kube`] because the confirmed execute also READS: the reviewed release
/// is freshly re-verified through the same seam before the write, and the
/// identity the write carries is the JUST-RE-VERIFIED answer's own.
pub trait KubeUnpinWrite: Kube {
    /// Send the ONE release server-side apply to the named workload CR —
    /// [`KubectlKube::apply_workload_unpin`]'s contract, unchanged. The
    /// sparse pin body's EMPTY annotations arrive through the shared
    /// builder plus the identity guards, under the ONE pin manager; the
    /// caller holds uid/resourceVersion from the reads it JUST re-verified,
    /// and answers for the sparse-apply ownership proof before it calls.
    fn apply_workload_unpin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinReleased>;
}

impl KubeUnpinWrite for KubectlKube {
    fn apply_workload_unpin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinReleased> {
        KubectlKube::apply_workload_unpin(self, name, namespace, uid, resource_version, cancel)
    }
}

impl KubectlKube {
    /// The conditional `targetRevision` patch (WI-1114): ONE merge patch of
    /// the shared WI-1109 builder's body — `spec.source.targetRevision` and
    /// NOTHING else — to the named registration Application in Argo CD's
    /// namespace, with the just-reverified identity carried ON the patch as
    /// `metadata.uid` and `metadata.resourceVersion` (the fields an
    /// update-shaped write checks: a mismatched resourceVersion is the
    /// definitive conflict, a uid that no longer matches refuses with it).
    /// The name, uid, resourceVersion and revision are held to the
    /// Kubernetes object-name / nonempty-opaque rules BEFORE anything is
    /// built or spawned: a refused shape is a typed `Err` that proves
    /// nothing ran. `Ok` is the apiserver's verdict or the honest
    /// [`KubeRevisionPatched::Unknown`]; a guard conflict is the definitive
    /// [`KubeRevisionPatched::Conflict`] — never a fallback.
    pub fn patch_registration_target_revision(
        &self,
        name: &str,
        uid: &str,
        resource_version: &str,
        revision: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRevisionPatched> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        let revision = reviewed_revision(revision)?;
        let body = guarded_patch_body(revision, uid, resource_version)?;
        let bytes = body_bytes(&body)?;
        match self.run_write(
            &bytes,
            |patch| target_revision_patch_args(name, patch),
            cancel,
        )? {
            Some(out) => Ok(patched_of(&out)),
            None => Ok(KubeRevisionPatched::Unknown),
        }
    }

    /// The pin apply (WI-1114): ONE server-side apply of the shared WI-1109
    /// pin body — the two pin annotations and nothing else — to the named
    /// workload's `apprafter.io/Application` CR under the ONE pin manager
    /// ([`APPRAFTER_CLI_PIN_FIELD_MANAGER`]), with the SAME identity guards
    /// carried in the document (SSA reads them as preconditions and strips
    /// them before ownership is computed, so the manager still owns exactly
    /// its two annotation keys). The reference and the UTC timestamp are
    /// annotation VALUES: used exactly as given, refused when they could
    /// not be the reviewed ones. `Ok` is the apiserver's verdict or the
    /// honest [`KubePinApplied::Unknown`]; a guard conflict is the
    /// definitive [`KubePinApplied::Conflict`] — never a fallback. (Eight
    /// arguments: every one is a fact the reviewed pin held — none is
    /// derivable from another.)
    #[allow(clippy::too_many_arguments)]
    pub fn apply_workload_pin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        reference: &str,
        at: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinApplied> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        let namespace = reviewed_namespace(namespace)?;
        let reference = reviewed_reference(reference)?;
        let at = reviewed_at(at)?;
        let body = guarded_document(
            pin_manifest(name, namespace, Some((reference, at))),
            uid,
            resource_version,
        );
        let bytes = body_bytes(&body)?;
        match self.run_write(&bytes, pin_apply_args, cancel)? {
            Some(out) => Ok(applied_of(&out)),
            None => Ok(KubePinApplied::Unknown),
        }
    }

    /// The release apply (WI-1121): ONE server-side apply of the shared
    /// builder's sparse body with the pin left OFF
    /// ([`pin_manifest(name, namespace, None)`](crate::apps::rollback::
    /// pin_manifest)) — EMPTY annotations and NOTHING else — to the named
    /// workload's `apprafter.io/Application` CR under the ONE pin manager
    /// ([`APPRAFTER_CLI_PIN_FIELD_MANAGER`]), with the SAME identity guards
    /// carried in the document (SSA reads them as preconditions and strips
    /// them before ownership is computed, so the manager ends owning
    /// nothing: exactly what it owned of the pin is pruned). No timestamp,
    /// no reference, no second field: a body that carried one would make
    /// this manager an owner of it too. The name, uid, resourceVersion and
    /// namespace are held to the same door rules the pin apply holds them
    /// to BEFORE anything is built or spawned. `Ok` is the apiserver's
    /// verdict or the honest [`KubePinReleased::Unknown`]; a guard conflict
    /// is the definitive [`KubePinReleased::Conflict`] — never a fallback,
    /// never a create, never a retry.
    pub fn apply_workload_unpin(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubePinReleased> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        let namespace = reviewed_namespace(namespace)?;
        let body = guarded_document(pin_manifest(name, namespace, None), uid, resource_version);
        let bytes = body_bytes(&body)?;
        match self.run_write(&bytes, pin_apply_args, cancel)? {
            Some(out) => Ok(released_of(&out)),
            None => Ok(KubePinReleased::Unknown),
        }
    }

    /// One write run over the pinned client: the body by owner-only
    /// tempfile, the SAME complete configuration every read and the other
    /// writes get — the Tools-resolved kubectl, `--kubeconfig <the
    /// materialised copy>` (never the ambient one), `KUBECONFIG`, stdin
    /// null, the mandatory no-cache marker as the LAST argv mutation (ADR
    /// 0072), the child-only umask — bounded by the request timeout plus a
    /// grace. `Err` fires only where nothing has run (the entry cancel, a
    /// refused tempfile or marker, tool resolution, a spawn ENOENT — the
    /// create seam's own list); any other spawn failure may have surfaced
    /// while the child ran, so it is `Ok(None)`: dispatched-or-not unknown,
    /// `Unknown` at the verdicts, never a claimed non-write, never a retry.
    /// `Ok(Some)` is a finished child whose verdict the caller classifies.
    pub(super) fn run_write(
        &self,
        body: &[u8],
        args_for: impl FnOnce(&Path) -> Vec<String>,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Finished>> {
        cancel.check()?;
        // Owner-only from its first byte (WI-473), removed when dropped: the
        // body is handed to the pinned child by file path — private
        // transfer, never on the argv, never through IPC.
        let file = cli_core::owner_only::write_temp_file("apprafter-rollback-", ".json", body)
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

/// The conditional patch's argv after the client's flags (WI-1114): the
/// CLI's own merge-patch shape — `patch application.argoproj.io <name> -n
/// argocd --type=merge --patch-file <file>` — with the body travelling by
/// file path (never on the argv, never through IPC; the CLI's `-p <json>`
/// carries the same bytes). The type is pinned: a merge patch preserves the
/// CLI's body semantics exactly, and the identity guards ride IN the body.
/// The no-cache pair is appended later, LAST, by the marker decoration.
fn target_revision_patch_args(name: &str, patch: &Path) -> Vec<String> {
    vec![
        "patch".to_string(),
        "application.argoproj.io".to_string(),
        name.to_string(),
        "-n".to_string(),
        ARGOCD_NAMESPACE.to_string(),
        "--type=merge".to_string(),
        "--patch-file".to_string(),
        patch.display().to_string(),
    ]
}

/// The pin apply's argv after the client's flags (WI-1114): the CLI's own
/// measured SSA shape — `apply --server-side --field-manager=<the one pin
/// manager> --force-conflicts -f <file>`. The manager is pinned in Rust to
/// the CLI's own ([`APPRAFTER_CLI_PIN_FIELD_MANAGER`]); a body carrying a
/// second field would make this manager an owner of that field too, so the
/// BODY is pinned with it (the shared WI-1109 builder, two annotation keys).
/// The no-cache pair is appended later, LAST, by the marker decoration.
fn pin_apply_args(body: &Path) -> Vec<String> {
    vec![
        "apply".to_string(),
        "--server-side".to_string(),
        format!("--field-manager={APPRAFTER_CLI_PIN_FIELD_MANAGER}"),
        "--force-conflicts".to_string(),
        "-f".to_string(),
        body.display().to_string(),
    ]
}

/// A built body's exact bytes, pretty-serialised as the create-only write's
/// tempfile body is. A serialisation failure is impossible for the bodies
/// the shared builders render — and is still a typed `Err` fired before any
/// tempfile or child, never a panic.
pub(super) fn body_bytes(body: &Value) -> CoreResult<Vec<u8>> {
    serde_json::to_vec_pretty(body)
        .map_err(|e| refused_at_the_door(&format!("serialise the rollback write body: {e}")))
}

/// The conditional patch's document (WI-1114): the SHARED builder's merge
/// body parsed back (its exact JSON, one field) with the just-reverified
/// identity added as `metadata.uid` and `metadata.resourceVersion` — the
/// fields an update-shaped write checks, and system-managed fields no field
/// manager tracks ownership of, so the patch still changes ONLY
/// `spec.source.targetRevision`. The builder stays the one copy; the guards
/// are this transport's addition, present on every patch it dispatches.
fn guarded_patch_body(revision: &str, uid: &str, resource_version: &str) -> CoreResult<Value> {
    let body: Value = serde_json::from_str(&rollback_patch_body(revision))
        .map_err(|e| refused_at_the_door(&format!("the rollback patch body: {e}")))?;
    Ok(guarded_document(body, uid, resource_version))
}

/// The write document with the just-reverified identity added (WI-1114) —
/// the Desktop guards' shape: `metadata.uid` and `metadata.resourceVersion`
/// IN the applied document, exactly as the restart transport carries them.
fn guarded_document(mut body: Value, uid: &str, resource_version: &str) -> Value {
    body["metadata"]["uid"] = serde_json::json!(uid);
    body["metadata"]["resourceVersion"] = serde_json::json!(resource_version);
    body
}

/// The identity checks at the door (WI-1114): the name must be a Kubernetes
/// object name, and the uid and resourceVersion must be nonempty opaque
/// tokens carrying no whitespace. The values are used EXACTLY as given —
/// never trimmed or normalised into a different reviewed identity — so a
/// value that could not be the reviewed one is refused as a typed `Err`
/// fired BEFORE anything is built, written or spawned, and `Err` never
/// means "the write may have landed".
pub(super) fn reviewed_identity<'a>(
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

/// The workload namespace at the pin's door (WI-1114): a Kubernetes object
/// name, or nothing runs.
pub(super) fn reviewed_namespace(namespace: &str) -> CoreResult<&str> {
    if !is_dns_subdomain(namespace) {
        return Err(refused_at_the_door(
            "the workload namespace is not a Kubernetes object name",
        ));
    }
    Ok(namespace)
}

/// The desired revision at the patch's door (WI-1114): nonempty and carrying
/// no whitespace — a Git refname never carries whitespace, and a blank
/// revision is never written (the prepare refuses it earlier; this door
/// never trusts that).
fn reviewed_revision(revision: &str) -> CoreResult<&str> {
    nonempty_token(revision, "the target revision")
}

/// The composed reference at the pin's door (WI-1114): nonempty and carrying
/// no whitespace — an image reference never carries whitespace, and a blank
/// annotation value is never written.
fn reviewed_reference(reference: &str) -> CoreResult<&str> {
    nonempty_token(reference, "the pin reference")
}

/// The timestamp at the pin's door (WI-1114): nonempty and carrying no
/// whitespace — the executor's RFC3339 UTC stamp shape, and a blank or
/// whitespace-bearing one is not a timestamp the executor could have
/// stamped.
fn reviewed_at(at: &str) -> CoreResult<&str> {
    nonempty_token(at, "the pin timestamp")
}

fn nonempty_token<'a>(value: &'a str, what: &str) -> CoreResult<&'a str> {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Err(refused_at_the_door(&format!(
            "{what} is empty or carries whitespace"
        )));
    }
    Ok(value)
}

/// The one pre-dispatch refusal shape (WI-1114): ours alone — a short
/// sentence, no server text — at a point that proves nothing was built,
/// written or spawned.
fn refused_at_the_door(detail: &str) -> CoreError {
    CoreError::Kube {
        kind: KubeErrorKind::Other,
        detail: format!("rollback refused before dispatch: {detail}"),
    }
}

/// A Kubernetes object name: an RFC 1123 subdomain — the exact rule the
/// reads and the sibling transports hold object names to
/// (`crate::kube::remove`'s `is_dns_subdomain`, restated per transport),
/// shared `pub(super)` with the sibling approval transport (WI-1185).
/// Dot-separated segments of at most 63 lowercase
/// alphanumeric-or-hyphen characters, each starting and ending alphanumeric,
/// 253 characters in all: a name the apiserver could never have given an
/// object is refused before anything is built, written or spawned.
pub(super) fn is_dns_subdomain(name: &str) -> bool {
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

/// What one finished rollback write answered, before the patch/pin split:
/// one classification for both writes and both implementations — the same
/// rule the Restart transport holds its applies to. The rule is the
/// Kubernetes failure reason kubectl ITSELF names in its Status line —
/// nothing else: exit 0 is the acceptance; an explicit `Conflict` reason is
/// the definitive identity-guard refusal (the document carried
/// `metadata.uid`/`metadata.resourceVersion`, and the object under the name
/// no longer carries them — with `--force-conflicts` set on the pin apply,
/// no field conflict can reach this answer instead); an explicit
/// `Unauthorized`, `Forbidden`, `NotFound` or `Invalid` reason is a refusal
/// the apiserver issued BEFORE any commit. EVERY OTHER end — a generic 422,
/// a 5xx, an unrecognised or empty stderr, a reset or EOF after the request
/// was dispatched, a signal — is not a verdict: the write MAY have landed.
/// No raw stderr text ever leaves this function.
pub(super) enum WriteVerdict {
    Accepted,
    Conflict,
    Refused { kind: KubeErrorKind },
    Unknown,
}

pub(super) fn verdict_of(out: &Finished) -> WriteVerdict {
    if out.success {
        return WriteVerdict::Accepted;
    }
    match status_reason(&out.stderr) {
        Some("Conflict") => WriteVerdict::Conflict,
        Some("Unauthorized") => WriteVerdict::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        Some("Forbidden") => WriteVerdict::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        Some("NotFound") => WriteVerdict::Refused {
            kind: KubeErrorKind::KindNotServed,
        },
        Some("Invalid") => WriteVerdict::Refused {
            kind: KubeErrorKind::Other,
        },
        // A named-but-unrecognised reason, or no reason at all: not a
        // verdict.
        _ => WriteVerdict::Unknown,
    }
}

/// What a finished conditional patch answered (WI-1114), one classification
/// for both implementations.
fn patched_of(out: &Finished) -> KubeRevisionPatched {
    match verdict_of(out) {
        WriteVerdict::Accepted => KubeRevisionPatched::Patched,
        WriteVerdict::Conflict => KubeRevisionPatched::Conflict,
        WriteVerdict::Refused { kind } => KubeRevisionPatched::Refused { kind },
        WriteVerdict::Unknown => KubeRevisionPatched::Unknown,
    }
}

/// What a finished pin apply answered (WI-1114), one classification for both
/// implementations.
fn applied_of(out: &Finished) -> KubePinApplied {
    match verdict_of(out) {
        WriteVerdict::Accepted => KubePinApplied::Pinned,
        WriteVerdict::Conflict => KubePinApplied::Conflict,
        WriteVerdict::Refused { kind } => KubePinApplied::Refused { kind },
        WriteVerdict::Unknown => KubePinApplied::Unknown,
    }
}

/// What a finished release apply answered (WI-1121), one classification for
/// both implementations.
fn released_of(out: &Finished) -> KubePinReleased {
    match verdict_of(out) {
        WriteVerdict::Accepted => KubePinReleased::Released,
        WriteVerdict::Conflict => KubePinReleased::Conflict,
        WriteVerdict::Refused { kind } => KubePinReleased::Refused { kind },
        WriteVerdict::Unknown => KubePinReleased::Unknown,
    }
}

#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod tests {
    use super::*;
    use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind};

    /// The argv is the CLI's own managed-fields getter: the flag BEFORE the
    /// object name, over the same `KubeGet` argv rule every read builds on.
    #[test]
    fn the_managed_fields_flag_sits_before_the_object_name() {
        assert_eq!(
            workload_cr_managed_fields_args("web", "shop"),
            [
                "get",
                "application.apprafter.io",
                "--show-managed-fields",
                "web",
                "-n",
                "shop",
                "-o",
                "json"
            ]
        );
    }

    /// The fake answers the PINNED argv through the same B1 404 rule the
    /// real seam reads back: a NotFound is `Ok(None)` (an absent CR is a
    /// fact), a 403 is the classified `Err` (a denied ownership answer is
    /// never an ownerless one), and a wrong-argv call is recorded and
    /// unanswered.
    #[test]
    fn the_fake_answers_the_pinned_argv_through_the_b1_rule() {
        let argv = workload_cr_managed_fields_args("web", "shop");
        let kube = FakeKube::new().on(
            argv.clone(),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): applications.apprafter.io \
                         \"web\" not found"
                    .to_string(),
            },
        );
        assert_eq!(
            kube.get_workload_cr_with_managed_fields("web", "shop", &CancellationToken::new())
                .unwrap(),
            None
        );
        let kube = FakeKube::new().on(
            argv,
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): applications.apprafter.io \"web\" \
                         is forbidden"
                    .to_string(),
            },
        );
        match kube.get_workload_cr_with_managed_fields("web", "shop", &CancellationToken::new()) {
            Err(err) if kube_error_kind(&err) == Some(KubeErrorKind::Forbidden) => {}
            other => panic!("expected a classified Forbidden, got {other:?}"),
        }
        // The Forbidden call was ANSWERED (its classification is the fact),
        // and no other call went without one.
        assert!(kube.unanswered().is_empty(), "{:?}", kube.unanswered());
        assert_eq!(kube.calls().len(), 1);
    }

    // ---- the write half (WI-1114) ----

    use std::path::PathBuf;
    use std::time::Duration;

    use cli_providers::k8s::kubectl::APPRAFTER_CLI_PIN_FIELD_MANAGER;
    use serde_json::json;

    use super::{
        applied_of, patched_of, pin_apply_args, refused_at_the_door, status_reason,
        target_revision_patch_args, KubePinApplied, KubeRevisionPatched,
    };
    use crate::context::{Context, PathSource};
    use crate::error::CoreError;
    #[cfg(unix)]
    use crate::kube::tests::{fake_kubectl, fifo, wait_for};
    use crate::runtime::{materialise, MaterialisedKubeconfig};

    /// The reviewed identity and facts the write cases carry: a well-formed
    /// registration name, its nonblank apiserver pair, the confirmed
    /// revision, the composed pin reference and the executor's stamp shape.
    const NAME: &str = "shop-prod";
    const UID: &str = "11111111-2222-3333-4444-555555555555";
    const RV: &str = "1247";
    const REVISION: &str = "bbbbbbb";
    const WORKLOAD: &str = "api";
    const NAMESPACE: &str = "shop";
    const REFERENCE: &str = "ghcr.io/acme/web@sha256:aaa";
    const AT: &str = "2026-09-14T10:00:00+00:00";

    /// A context whose only tool directory is `bin`, and a kubeconfig
    /// materialised in its runtime dir; `kube()` once a kubectl is in `bin`.
    struct Rig {
        /// Held for the lifetime of the context's directories.
        _dir: tempfile::TempDir,
        bin: PathBuf,
        ctx: Context,
        file: MaterialisedKubeconfig,
    }

    fn rig(timeout: Duration) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
            .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
            .with_request_timeout(timeout);
        let file = materialise(&ctx, "apiVersion: v1\nkind: Config\nclusters: []\n").unwrap();
        Rig {
            _dir: dir,
            bin,
            ctx,
            file,
        }
    }

    impl Rig {
        fn kube(&self) -> KubectlKube {
            KubectlKube::new(&self.ctx, &self.file).unwrap()
        }

        fn marker(&self) -> String {
            self.ctx
                .marker_location()
                .unwrap()
                .path()
                .display()
                .to_string()
        }

        fn kubeconfig(&self) -> String {
            self.file.path().display().to_string()
        }
    }

    /// A finished child's shape, for the pure classifiers.
    fn finished(success: bool, stderr: &str) -> Finished {
        Finished {
            success,
            exit: Some(if success { 0 } else { 1 }),
            stdout: Vec::new(),
            stderr: stderr.to_string(),
        }
    }

    /// The argv builders are the two measured shapes, exactly: the CLI's
    /// merge-patch shape over the registration (body by `--patch-file`,
    /// never on the argv) and the CLI's measured SSA shape under the ONE
    /// pin manager.
    #[test]
    fn the_write_args_are_the_measured_shapes() {
        let body = std::path::Path::new("/tmp/apprafter-test/rollback-body.json");
        assert_eq!(
            target_revision_patch_args(NAME, body),
            vec![
                "patch".to_string(),
                "application.argoproj.io".to_string(),
                NAME.to_string(),
                "-n".to_string(),
                "argocd".to_string(),
                "--type=merge".to_string(),
                "--patch-file".to_string(),
                body.display().to_string(),
            ]
        );
        assert_eq!(
            pin_apply_args(body),
            vec![
                "apply".to_string(),
                "--server-side".to_string(),
                format!("--field-manager={APPRAFTER_CLI_PIN_FIELD_MANAGER}"),
                "--force-conflicts".to_string(),
                "-f".to_string(),
                body.display().to_string(),
            ]
        );
    }

    /// The fake dumps its argv, then copies whichever tempfile the call
    /// handed it (`${9}` for the apply's `-f`, `${11}` for the patch's
    /// `--patch-file` — braces are mandatory: POSIX `$11` parses as `$1`
    /// plus a literal `1`) into `body`. The child's PATH is the rig's `bin`
    /// alone (GOTCHA-104), so the copy uses BUILTINS only — `read` and
    /// `printf`, never `cat`. A copy carries one trailing newline the
    /// original lacks, so the body is parsed as JSON, never byte-compared.
    const DUMP_ARGV_AND_COPY_BODY: &str = concat!(
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
        ": > \"${0%/*}/body\"\n",
        "for f in \"${9}\" \"${11}\"; do\n",
        "  [ -f \"$f\" ] || continue\n",
        "  while IFS= read -r line || [ -n \"$line\" ]; do \
         printf '%s\\n' \"$line\" >> \"${0%/*}/body\"; done < \"$f\"\n",
        "done\n",
        "exit 0\n",
    );

    /// Each write hands the pinned child its EXACT argv — the reads' client
    /// flags first, the write's own argv, the mandatory no-cache pair LAST
    /// (ADR 0072) — and its body as the shared builder's document with the
    /// identity guards added; the owner-only tempfile is gone when the call
    /// returns.
    #[cfg(unix)]
    #[test]
    fn each_write_sends_its_exact_argv_and_guarded_builder_body() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        // (1) The conditional patch: the shared builder body + guards.
        match kube.patch_registration_target_revision(
            NAME,
            UID,
            RV,
            REVISION,
            &CancellationToken::new(),
        ) {
            Ok(KubeRevisionPatched::Patched) => {}
            other => panic!("expected Patched, got {other:?}"),
        }
        let lines: Vec<String> = std::fs::read_to_string(r.bin.join("argv"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        let (before, marker) = lines.split_at(lines.len() - 2);
        assert_eq!(marker, ["--cache-dir", r.marker().as_str()]);
        assert_eq!(
            before,
            [
                "--kubeconfig",
                r.kubeconfig().as_str(),
                "--request-timeout=1s",
                "patch",
                "application.argoproj.io",
                NAME,
                "-n",
                "argocd",
                "--type=merge",
                "--patch-file",
                before[10].as_str(), // the body file's path is the only dynamic part
            ]
        );
        assert!(
            !std::path::Path::new(&before[10]).exists(),
            "the tempfile leaked"
        );
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(r.bin.join("body")).unwrap()).unwrap();
        let mut want: serde_json::Value =
            serde_json::from_str(&rollback_patch_body(REVISION)).unwrap();
        want["metadata"]["uid"] = json!(UID);
        want["metadata"]["resourceVersion"] = json!(RV);
        assert_eq!(body, want, "the patch body is the shared builder + guards");
        // The guards are the ONLY addition: the builder's one spec field,
        // and a metadata object holding exactly the two guards — the patch
        // names no name/namespace of its own (they ride the argv).
        assert_eq!(body.as_object().unwrap().len(), 2);
        assert_eq!(body["metadata"].as_object().unwrap().len(), 2);
        assert_eq!(
            body["metadata"],
            json!({ "uid": UID, "resourceVersion": RV })
        );

        // (2) The pin apply: the shared pin body + guards, pin manager.
        match kube.apply_workload_pin(
            WORKLOAD,
            NAMESPACE,
            UID,
            RV,
            REFERENCE,
            AT,
            &CancellationToken::new(),
        ) {
            Ok(KubePinApplied::Pinned) => {}
            other => panic!("expected Pinned, got {other:?}"),
        }
        let lines: Vec<String> = std::fs::read_to_string(r.bin.join("argv"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        let (before, marker) = lines.split_at(lines.len() - 2);
        assert_eq!(marker, ["--cache-dir", r.marker().as_str()]);
        assert_eq!(
            before,
            [
                "--kubeconfig",
                r.kubeconfig().as_str(),
                "--request-timeout=1s",
                "apply",
                "--server-side",
                format!("--field-manager={APPRAFTER_CLI_PIN_FIELD_MANAGER}").as_str(),
                "--force-conflicts",
                "-f",
                before[8].as_str(),
            ]
        );
        assert!(
            !std::path::Path::new(&before[8]).exists(),
            "the tempfile leaked"
        );
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(r.bin.join("body")).unwrap()).unwrap();
        let mut want = pin_manifest(WORKLOAD, NAMESPACE, Some((REFERENCE, AT)));
        want["metadata"]["uid"] = json!(UID);
        want["metadata"]["resourceVersion"] = json!(RV);
        assert_eq!(body, want, "the pin body is the shared builder + guards");
        // Nothing but the two annotations, and the guards' metadata keys:
        // the pin manager must stay an owner of exactly its own keys. (The
        // pin body's metadata carries the builder's name, namespace and
        // annotations — the maps and keys the `.` markers mark — plus the
        // two guards; name and namespace are stripped from ownership
        // tracking by the apiserver, so no extra owner appears.)
        assert!(body.get("spec").is_none());
        let mut metadata_keys: Vec<_> = body["metadata"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        metadata_keys.sort_unstable();
        assert_eq!(
            metadata_keys,
            ["annotations", "name", "namespace", "resourceVersion", "uid"]
        );
    }

    /// The verdicts one shared classifier proves, one table for both writes:
    /// exit 0 is acceptance; the Status reasons kubectl ITSELF names are
    /// definitive (a Conflict is the identity guards refusing); everything
    /// else is Unknown — the write MAY have landed, nothing retries.
    #[test]
    fn the_verdicts_the_server_can_prove_and_the_ones_it_cannot() {
        for (success, stderr, want_patched, want_applied) in [
            (
                true,
                "",
                KubeRevisionPatched::Patched,
                KubePinApplied::Pinned,
            ),
            (
                false,
                "Error from server (Conflict): Operation cannot be fulfilled",
                KubeRevisionPatched::Conflict,
                KubePinApplied::Conflict,
            ),
            (
                false,
                "error: You must be logged in to the server (Unauthorized)",
                KubeRevisionPatched::Refused {
                    kind: KubeErrorKind::Unauthorized,
                },
                KubePinApplied::Refused {
                    kind: KubeErrorKind::Unauthorized,
                },
            ),
            (
                false,
                "Error from server (Forbidden): applications.argoproj.io is forbidden",
                KubeRevisionPatched::Refused {
                    kind: KubeErrorKind::Forbidden,
                },
                KubePinApplied::Refused {
                    kind: KubeErrorKind::Forbidden,
                },
            ),
            (
                false,
                "Error from server (NotFound): the server could not find the requested resource",
                KubeRevisionPatched::Refused {
                    kind: KubeErrorKind::KindNotServed,
                },
                KubePinApplied::Refused {
                    kind: KubeErrorKind::KindNotServed,
                },
            ),
            (
                false,
                "Error from server (Invalid): Application.argoproj.io is invalid: spec.source: \
                 Required value",
                KubeRevisionPatched::Refused {
                    kind: KubeErrorKind::Other,
                },
                KubePinApplied::Refused {
                    kind: KubeErrorKind::Other,
                },
            ),
            (
                false,
                "Unable to connect to the server: dial tcp 127.0.0.1:6443: connect: connection \
                 refused",
                KubeRevisionPatched::Unknown,
                KubePinApplied::Unknown,
            ),
            (
                false,
                "",
                KubeRevisionPatched::Unknown,
                KubePinApplied::Unknown,
            ),
            (
                false,
                "something about conflict inside a 5xx nobody can classify",
                KubeRevisionPatched::Unknown,
                KubePinApplied::Unknown,
            ),
        ] {
            let out = finished(success, stderr);
            assert_eq!(patched_of(&out), want_patched, "{stderr}");
            assert_eq!(applied_of(&out), want_applied, "{stderr}");
        }
        // The reason token is the ONLY evidence: kubectl's own spellings.
        assert_eq!(
            status_reason("Error from server (Forbidden): x"),
            Some("Forbidden")
        );
        assert_eq!(
            status_reason("error: You must be logged in to the server (Unauthorized)"),
            Some("Unauthorized")
        );
        assert_eq!(status_reason("warning: v1 Deprecated"), None);
    }

    /// The doors refuse unsafe shapes BEFORE anything is built or spawned:
    /// each refusal is the typed sentence, and the fake's argv file proving
    /// no child ever ran.
    #[cfg(unix)]
    #[test]
    fn the_write_doors_refuse_unsafe_shapes_before_anything_spawns() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        for (name, uid, rv, revision) in [
            ("SHOP-PROD", UID, RV, REVISION), // not an object name
            ("", UID, RV, REVISION),          // blank name
            (NAME, "", RV, REVISION),         // blank uid
            (NAME, "u i d", RV, REVISION),    // whitespace in the uid
            (NAME, UID, "", REVISION),        // blank resourceVersion
            (NAME, UID, "12 47", REVISION),   // whitespace in the rv
            (NAME, UID, RV, ""),              // blank revision
            (NAME, UID, RV, "main br"),       // whitespace in the revision
        ] {
            match kube.patch_registration_target_revision(
                name,
                uid,
                rv,
                revision,
                &CancellationToken::new(),
            ) {
                Err(CoreError::Kube {
                    kind: KubeErrorKind::Other,
                    detail,
                }) => {
                    assert!(
                        detail.starts_with("rollback refused before dispatch: "),
                        "{detail}"
                    );
                }
                other => panic!(
                    "({name}, {uid}, {rv}, {revision}): expected a door refusal, \
                     got {other:?}"
                ),
            }
            assert!(
                !r.bin.join("argv").exists(),
                "a refused patch shape spawned a child"
            );
        }
        for (name, namespace, uid, rv, reference, at) in [
            ("API", NAMESPACE, UID, RV, REFERENCE, AT), // not an object name
            (WORKLOAD, "SHOP", UID, RV, REFERENCE, AT), // not an object namespace
            (WORKLOAD, NAMESPACE, UID, RV, "", AT),     // blank reference
            (
                WORKLOAD,
                NAMESPACE,
                UID,
                RV,
                "ghcr.io/acme web@sha256:aaa",
                AT,
            ), // whitespace
            (WORKLOAD, NAMESPACE, UID, RV, REFERENCE, ""), // blank stamp
            (WORKLOAD, NAMESPACE, UID, RV, REFERENCE, "2026 09 14"), // whitespace stamp
        ] {
            match kube.apply_workload_pin(
                name,
                namespace,
                uid,
                rv,
                reference,
                at,
                &CancellationToken::new(),
            ) {
                Err(CoreError::Kube {
                    kind: KubeErrorKind::Other,
                    detail,
                }) => {
                    assert!(
                        detail.starts_with("rollback refused before dispatch: "),
                        "{detail}"
                    );
                }
                other => panic!(
                    "({name}, {namespace}, {reference}, {at}): expected a door \
                     refusal, got {other:?}"
                ),
            }
            assert!(
                !r.bin.join("argv").exists(),
                "a refused pin shape spawned a child"
            );
        }
        // The pre-dispatch refusal shape names its transport.
        match refused_at_the_door("probe") {
            CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail,
            } => {
                assert_eq!(detail, "rollback refused before dispatch: probe");
            }
            other => panic!("expected Kube, got {other:?}"),
        }
    }

    /// A cancel that already landed is the typed error before anything is
    /// built or spawned — nothing ran, nothing was written, for either
    /// write.
    #[cfg(unix)]
    #[test]
    fn a_pre_cancelled_write_spawns_nothing() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        let cancel = CancellationToken::new();
        cancel.cancel();
        match kube.patch_registration_target_revision(NAME, UID, RV, REVISION, &cancel) {
            Err(CoreError::Cancelled) => {}
            other => panic!("expected Cancelled, got {other:?}"),
        }
        match kube.apply_workload_pin(WORKLOAD, NAMESPACE, UID, RV, REFERENCE, AT, &cancel) {
            Err(CoreError::Cancelled) => {}
            other => panic!("expected Cancelled, got {other:?}"),
        }
        assert!(!r.bin.join("argv").exists());
    }

    /// A hung kubectl is killed at the deadline and the write reads Unknown:
    /// the child RAN, so the request may have been delivered — never a
    /// claimed non-write, never a retry.
    #[cfg(unix)]
    #[test]
    fn a_hung_write_is_killed_at_the_deadline_and_reads_unknown() {
        let r = rig(Duration::from_secs(1));
        fifo(&r.bin);
        fake_kubectl(&r.bin, "read line < \"${0%/*}/fifo\"");
        let kube = r.kube();
        match kube.patch_registration_target_revision(
            NAME,
            UID,
            RV,
            REVISION,
            &CancellationToken::new(),
        ) {
            Ok(KubeRevisionPatched::Unknown) => {}
            other => panic!("expected Unknown, got {other:?}"),
        }
        match kube.apply_workload_pin(
            WORKLOAD,
            NAMESPACE,
            UID,
            RV,
            REFERENCE,
            AT,
            &CancellationToken::new(),
        ) {
            Ok(KubePinApplied::Unknown) => {}
            other => panic!("expected Unknown, got {other:?}"),
        }
    }

    /// A cancel that lands while the child runs kills the tree; the child
    /// RAN, so the write reads Unknown — never a claimed non-write.
    #[cfg(unix)]
    #[test]
    fn a_cancel_during_the_child_reads_unknown() {
        let r = rig(Duration::from_secs(60));
        fifo(&r.bin);
        fake_kubectl(
            &r.bin,
            ": > \"${0%/*}/started\"\nread line < \"${0%/*}/fifo\"\n",
        );
        let kube = r.kube();
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        let started = r.bin.join("started");
        let t = std::thread::spawn(move || {
            wait_for(&started);
            trip.cancel();
        });
        let result = kube.patch_registration_target_revision(NAME, UID, RV, REVISION, &cancel);
        t.join().unwrap();
        assert!(
            matches!(result, Ok(KubeRevisionPatched::Unknown)),
            "{result:?}"
        );
    }

    // ---- the release apply (WI-1121) ----

    /// The release apply hands the pinned child the SAME measured SSA argv
    /// the pin apply uses (the ONE `apprafter-cli-pin` manager) and its
    /// body is the shared builder's sparse `pin_manifest(name, ns, None)` —
    /// EMPTY annotations, NOTHING else — plus the identity guards as the
    /// only metadata additions. No spec, no labels, no timestamp, no second
    /// field: nothing the apply could prune beyond what the pin manager
    /// owned, and nothing it could write a default over. The tempfile is
    /// gone when the call returns.
    #[cfg(unix)]
    #[test]
    fn the_release_apply_sends_the_exact_ssa_argv_and_the_sparse_empty_body() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        match kube.apply_workload_unpin(WORKLOAD, NAMESPACE, UID, RV, &CancellationToken::new()) {
            Ok(KubePinReleased::Released) => {}
            other => panic!("expected Released, got {other:?}"),
        }
        let lines: Vec<String> = std::fs::read_to_string(r.bin.join("argv"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        let (before, marker) = lines.split_at(lines.len() - 2);
        assert_eq!(marker, ["--cache-dir", r.marker().as_str()]);
        assert_eq!(
            before,
            [
                "--kubeconfig",
                r.kubeconfig().as_str(),
                "--request-timeout=1s",
                "apply",
                "--server-side",
                format!("--field-manager={APPRAFTER_CLI_PIN_FIELD_MANAGER}").as_str(),
                "--force-conflicts",
                "-f",
                before[8].as_str(), // the body file's path is the only dynamic part
            ]
        );
        assert!(
            !std::path::Path::new(&before[8]).exists(),
            "the tempfile leaked"
        );
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(r.bin.join("body")).unwrap()).unwrap();
        let mut want = pin_manifest(WORKLOAD, NAMESPACE, None);
        want["metadata"]["uid"] = json!(UID);
        want["metadata"]["resourceVersion"] = json!(RV);
        assert_eq!(
            body, want,
            "the release body is the sparse builder + guards"
        );
        // The sparse proof, key by key: the two identity guards IN the
        // document, the annotations container present and EMPTY, and no
        // spec/labels/timestamp/unrelated field the apply could prune or
        // default. The CR's other annotations and its observed
        // `status.image` are untouched by construction — the document
        // names nothing of them.
        assert_eq!(body["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(body["kind"], "Application");
        assert_eq!(body["metadata"]["name"], WORKLOAD);
        assert_eq!(body["metadata"]["namespace"], NAMESPACE);
        assert_eq!(body["metadata"]["annotations"], json!({}));
        assert_eq!(body["metadata"]["uid"], json!(UID));
        assert_eq!(body["metadata"]["resourceVersion"], json!(RV));
        let mut metadata_keys: Vec<_> = body["metadata"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        metadata_keys.sort_unstable();
        assert_eq!(
            metadata_keys,
            ["annotations", "name", "namespace", "resourceVersion", "uid"]
        );
        let mut top_keys: Vec<_> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        top_keys.sort_unstable();
        assert_eq!(top_keys, ["apiVersion", "kind", "metadata"]);
    }

    /// The release apply's verdicts are the ONE shared classifier's: exit 0
    /// is the REQUESTED acceptance; the Status reasons kubectl ITSELF names
    /// are definitive (a Conflict is the identity guards refusing a late
    /// replacement); everything else is Unknown — the write MAY have
    /// landed, nothing retries.
    #[test]
    fn the_release_verdicts_the_server_can_prove_and_the_ones_it_cannot() {
        for (success, stderr, want) in [
            (true, "", KubePinReleased::Released),
            (
                false,
                "Error from server (Conflict): Operation cannot be fulfilled",
                KubePinReleased::Conflict,
            ),
            (
                false,
                "error: You must be logged in to the server (Unauthorized)",
                KubePinReleased::Refused {
                    kind: KubeErrorKind::Unauthorized,
                },
            ),
            (
                false,
                "Error from server (Forbidden): applications.apprafter.io is forbidden",
                KubePinReleased::Refused {
                    kind: KubeErrorKind::Forbidden,
                },
            ),
            (
                false,
                "Error from server (NotFound): the server could not find the requested resource",
                KubePinReleased::Refused {
                    kind: KubeErrorKind::KindNotServed,
                },
            ),
            (
                false,
                "Unable to connect to the server: dial tcp 127.0.0.1:6443: connect: connection \
                 refused",
                KubePinReleased::Unknown,
            ),
            (false, "", KubePinReleased::Unknown),
            (
                false,
                "something about conflict inside a 5xx nobody can classify",
                KubePinReleased::Unknown,
            ),
        ] {
            let out = finished(success, stderr);
            assert_eq!(released_of(&out), want, "{stderr}");
        }
    }

    /// The release door refuses unsafe shapes BEFORE anything is built or
    /// spawned — the same door rules the pin apply holds them to — and a
    /// cancel that already landed is the typed error with nothing run.
    #[cfg(unix)]
    #[test]
    fn the_release_door_refuses_unsafe_shapes_before_anything_spawns() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        for (name, namespace, uid, rv) in [
            ("API", NAMESPACE, UID, RV),         // not an object name
            ("", NAMESPACE, UID, RV),            // blank name
            (WORKLOAD, "SHOP", UID, RV),         // not an object namespace
            (WORKLOAD, "", UID, RV),             // blank namespace
            (WORKLOAD, NAMESPACE, "", RV),       // blank uid
            (WORKLOAD, NAMESPACE, "u i d", RV),  // whitespace in the uid
            (WORKLOAD, NAMESPACE, UID, ""),      // blank resourceVersion
            (WORKLOAD, NAMESPACE, UID, "30 10"), // whitespace in the rv
        ] {
            match kube.apply_workload_unpin(name, namespace, uid, rv, &CancellationToken::new()) {
                Err(CoreError::Kube {
                    kind: KubeErrorKind::Other,
                    detail,
                }) => {
                    assert!(
                        detail.starts_with("rollback refused before dispatch: "),
                        "{detail}"
                    );
                }
                other => panic!(
                    "({name}, {namespace}, {uid}, {rv}): expected a door refusal, got {other:?}"
                ),
            }
            assert!(
                !r.bin.join("argv").exists(),
                "a refused release shape spawned a child"
            );
        }
        let cancel = CancellationToken::new();
        cancel.cancel();
        match kube.apply_workload_unpin(WORKLOAD, NAMESPACE, UID, RV, &cancel) {
            Err(CoreError::Cancelled) => {}
            other => panic!("expected Cancelled, got {other:?}"),
        }
        assert!(!r.bin.join("argv").exists());
    }
}
