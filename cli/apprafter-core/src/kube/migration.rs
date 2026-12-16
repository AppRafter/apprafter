// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The MigrationPlan approval transport (WI-1185), beside [`Kube`]'s plain
//! reads and the other write seams — and deliberately NOT a wider `get`, a
//! general editor or a status writer. It is ONE entry point, ONE wire shape
//! per request, no caller-supplied resource, manager or body, no retry, and
//! typed verdicts that never quote the child's stderr or an object body.
//!
//! [`KubectlKube::patch_plan_approval`] sends ONE conditional merge patch of
//! the status SUBRESOURCE — `patch migrationplan.apprafter.io <name> -n
//! <namespace> --subresource=status --type=merge --patch-file <owner-only
//! tempfile>` — whose body is exactly
//! `{"status":{"phase":"approved"},"metadata":{"uid":…,"resourceVersion":…}}`
//! and NOTHING else: only `status.phase` changes (approve attribution stays
//! the managed track's; no controller field is ever stamped here), and the
//! `metadata.uid` + `metadata.resourceVersion` pair in the body are the
//! apiserver's OWN preconditions on an update-shaped write — the same guards
//! every Desktop write carries (WI-1114's shape). A plan replaced or
//! rewritten between the review and the write no longer carries the
//! reviewed identity, so the patch is the definitive 409 — refused on the
//! wire, never approved past a check-and-write race. The
//! `--subresource=status` routing is the CLI's own approve wire
//! (`kubectl_merge_patch_args`'s measured shape): a `status.phase` write
//! MUST go through the status endpoint, or a spec-only webhook rejects it.
//! The body travels by owner-only tempfile (never on the argv, never
//! through IPC; the CLI's `-p <json>` carries the same bytes), removed when
//! the call returns, ambiguous ends included.
//!
//! # What the verdicts can and cannot prove
//!
//! Stated on each arm, one shared classifier ([`super::rollback::
//! verdict_of`]): exit 0 is the apiserver's acceptance of THIS status patch
//! — the approval is RECORDED, and the MigrationPlan controller still has to
//! execute the approved changes afterwards (nothing here claims a migration
//! ran or completed). An explicit `Conflict` reason is the identity guards'
//! definitive refusal (the plan under the name does not carry the reviewed
//! uid and resourceVersion — nothing was written, never retried, never
//! re-sent name-only). An explicit `Unauthorized`, `Forbidden`, `NotFound`
//! or `Invalid` reason is a refusal the apiserver issued BEFORE any commit.
//! EVERY other end is `Unknown` — the patch may have landed, nothing may
//! retry. No raw child stderr, response body or manifest value ever rides on
//! any verdict.
//!
//! The path is crate-internal behind the [`KubeMigrationWrite`] write seam
//! (the test seam for the orchestration is a recording substitute of the
//! write trait, never a parallel manager); the shipping implementation is
//! [`KubectlKube`], which answers [`Kube::migration_writes`](super::Kube::
//! migration_writes) so the confirmed approve execute door — which lives
//! beside its prepare in `migration::approve`, outside the access's own
//! module — can reach it through the access's one existing read accessor
//! without a second kubectl transport or an edit to `cluster.rs`.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::rollback::{
    body_bytes, reviewed_identity, reviewed_namespace, verdict_of, WriteVerdict,
};
use super::{Kube, KubeErrorKind, KubectlKube};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;

/// The phase an approved plan carries — the ONE field this transport writes,
/// exactly as the CLI's own approve names it
/// (`platform-cli`'s `migration approve` body).
pub const PHASE_APPROVED: &str = "approved";

/// The phase a rejected platform plan carries — the ONE field the reject
/// transport writes, matching `platform-cli`'s `migration reject` body.
pub const PHASE_REJECTED: &str = "rejected";

/// The ONE resource this transport writes — the MigrationPlan CRD, pinned
/// here: no caller argument can aim the write at another kind.
pub const MIGRATION_PLAN_RESOURCE: &str = "migrationplan.apprafter.io";

/// The approval patch's argv after the client's flags (WI-1185): the CLI's
/// own measured shape — `patch migrationplan.apprafter.io <name> -n
/// <namespace> --subresource=status --type=merge --patch-file <file>` — with
/// the body travelling by file path (never on the argv, never through IPC;
/// the CLI's `-p <json>` carries the same bytes) and the subresource routing
/// pinned (`--subresource=status`: the status endpoint, never the main
/// resource a spec-only webhook guards). The merge type preserves the CLI's
/// body semantics exactly, and the identity guards ride IN the body. The
/// no-cache pair is appended later, LAST, by the marker decoration.
fn plan_approval_patch_args(name: &str, namespace: &str, patch: &Path) -> Vec<String> {
    vec![
        "patch".to_string(),
        MIGRATION_PLAN_RESOURCE.to_string(),
        name.to_string(),
        "-n".to_string(),
        namespace.to_string(),
        "--subresource=status".to_string(),
        "--type=merge".to_string(),
        "--patch-file".to_string(),
        patch.display().to_string(),
    ]
}

/// What one conditional approval patch answered (WI-1185). `Recorded` is the
/// apiserver's acceptance of the status patch — the approval is RECORDED on
/// the reviewed identity; the MigrationPlan controller still executes the
/// approved changes afterwards, and no arm here ever claims a migration ran
/// or completed. `Conflict` is the identity guards' definitive refusal
/// (nothing was written; the reviewed facts are stale and the caller
/// prepares anew). `Refused` is a pre-commit refusal (the classified kind
/// alone). `Unknown` is every ambiguous end — the patch may have landed,
/// nothing may retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "patch", rename_all = "snake_case")]
pub enum KubeApprovalPatched {
    /// kubectl exited 0: the apiserver accepted the guarded status patch,
    /// whose body carried the just-reverified uid and resourceVersion —
    /// where the server honors them the acceptance is bound to THIS
    /// identity. The approval is RECORDED, not executed.
    Recorded,
    /// The apiserver's definitive 409 — the patch's identity guards refused:
    /// the plan under that name does not carry the reviewed uid and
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
    /// (or before a provable) dispatch with anything else. Whether the
    /// approval landed is NOT known. Truthfully ambiguous, never retried.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "patch", rename_all = "snake_case")]
pub enum KubeRejectionPatched {
    /// kubectl exited 0: the apiserver accepted the guarded status patch,
    /// carrying the just-reverified uid and resourceVersion. The rejection is
    /// RECORDED; the controller's rollback execution runs separately.
    Recorded,
    /// The apiserver's definitive 409 — the patch's identity guards refused:
    /// the plan no longer carries the reviewed uid and resourceVersion.
    Conflict,
    /// The apiserver refused BEFORE any commit (401, 403, 404, 422 Invalid
    /// such as the admission webhook refusing external status writes): the
    /// classified kind alone — no raw stderr. Nothing was patched.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// No definitive server verdict: whether the rejection landed is NOT
    /// known. Truthfully ambiguous, never retried.
    Unknown,
}

/// The MigrationPlan write seam (WI-1185/WI-1182): the ONLY writes confirmed
/// approve/reject executors may ask — guarded status-subresource patches
/// [`KubectlKube`] owns, inverted behind a trait so orchestration can be
/// tested over a recording substitute without growing a second transport.
/// The only shipping implementation is [`KubectlKube`].
pub trait KubeMigrationWrite: Kube {
    /// Send the ONE guarded approval status patch to the named MigrationPlan.
    fn patch_plan_approval(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeApprovalPatched>;

    /// Send the ONE guarded rejection status patch to the named platform-scope
    /// MigrationPlan (`status.phase = "rejected"` with uid + resourceVersion).
    fn patch_plan_rejection(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRejectionPatched>;
}

impl KubeMigrationWrite for KubectlKube {
    fn patch_plan_approval(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeApprovalPatched> {
        KubectlKube::patch_plan_approval(self, name, namespace, uid, resource_version, cancel)
    }

    fn patch_plan_rejection(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRejectionPatched> {
        KubectlKube::patch_plan_rejection(self, name, namespace, uid, resource_version, cancel)
    }
}

impl KubectlKube {
    fn patch_plan_status(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        phase: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<WriteVerdict> {
        cancel.check()?;
        let (name, uid, resource_version) = reviewed_identity(name, uid, resource_version)?;
        let namespace = reviewed_namespace(namespace)?;
        let body = status_patch_body(phase, uid, resource_version);
        let bytes = body_bytes(&body)?;
        match self.run_write(
            &bytes,
            |patch| plan_approval_patch_args(name, namespace, patch),
            cancel,
        )? {
            Some(out) => Ok(verdict_of(&out)),
            None => Ok(WriteVerdict::Unknown),
        }
    }

    /// The guarded approval patch (WI-1185): ONE merge patch of the status
    /// subresource whose body is `{"status":{"phase":"approved"}}` plus
    /// `metadata.uid` and `metadata.resourceVersion`.
    pub fn patch_plan_approval(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeApprovalPatched> {
        let verdict = self.patch_plan_status(
            name,
            namespace,
            uid,
            resource_version,
            PHASE_APPROVED,
            cancel,
        )?;
        Ok(match verdict {
            WriteVerdict::Accepted => KubeApprovalPatched::Recorded,
            WriteVerdict::Conflict => KubeApprovalPatched::Conflict,
            WriteVerdict::Refused { kind } => KubeApprovalPatched::Refused { kind },
            WriteVerdict::Unknown => KubeApprovalPatched::Unknown,
        })
    }

    /// The guarded platform-scope rejection patch (WI-1182): ONE merge patch
    /// of the status subresource whose body is `{"status":{"phase":"rejected"}}`
    /// plus `metadata.uid` and `metadata.resourceVersion`.
    pub fn patch_plan_rejection(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeRejectionPatched> {
        let verdict = self.patch_plan_status(
            name,
            namespace,
            uid,
            resource_version,
            PHASE_REJECTED,
            cancel,
        )?;
        Ok(match verdict {
            WriteVerdict::Accepted => KubeRejectionPatched::Recorded,
            WriteVerdict::Conflict => KubeRejectionPatched::Conflict,
            WriteVerdict::Refused { kind } => KubeRejectionPatched::Refused { kind },
            WriteVerdict::Unknown => KubeRejectionPatched::Unknown,
        })
    }
}

/// The guarded status patch document: ONLY `status.phase` plus the two
/// identity guards (`metadata.uid` and `metadata.resourceVersion`).
fn status_patch_body(phase: &str, uid: &str, resource_version: &str) -> Value {
    serde_json::json!({
        "status": { "phase": phase },
        "metadata": {
            "uid": uid,
            "resourceVersion": resource_version,
        },
    })
}

#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::cancel::CancellationToken;
    use crate::context::{Context, PathSource};
    #[cfg(unix)]
    use crate::kube::tests::fake_kubectl;
    use crate::runtime::materialise;

    /// The reviewed identity and address the write cases carry: a
    /// well-formed plan name, its nonblank apiserver pair, its namespace.
    const NAME: &str = "shop-1";
    const NAMESPACE: &str = "shop";
    const UID: &str = "11111111-2222-3333-4444-555555555555";
    const RV: &str = "420";

    /// A context whose only tool directory is `bin`, and a kubeconfig
    /// materialised in its runtime dir; `kube()` once a kubectl is in `bin`.
    struct Rig {
        /// Held for the lifetime of the context's directories.
        _dir: tempfile::TempDir,
        bin: PathBuf,
        ctx: Context,
        file: crate::runtime::MaterialisedKubeconfig,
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

    /// The fake dumps its argv, then copies whichever tempfile the call
    /// handed it (`${12}` — the patch's `--patch-file` file, the twelfth
    /// positional; braces are mandatory: POSIX `$12` parses as `$1` plus a
    /// literal `2`) into
    /// `body`. The child's PATH is the rig's `bin` alone (GOTCHA-104), so
    /// the copy uses BUILTINS only — `read` and `printf`, never `cat`. A
    /// copy carries one trailing newline the original lacks, so the body
    /// is parsed as JSON, never byte-compared.
    const DUMP_ARGV_AND_COPY_BODY: &str = concat!(
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
        ": > \"${0%/*}/body\"\n",
        "for f in \"${12}\"; do\n",
        "  [ -f \"$f\" ] || continue\n",
        "  while IFS= read -r line || [ -n \"$line\" ]; do \
         printf '%s\\n' \"$line\" >> \"${0%/*}/body\"; done < \"$f\"\n",
        "done\n",
        "exit 0\n",
    );

    /// The write hands the pinned child its EXACT argv — the client flags
    /// first, the CLI's measured status-subresource merge-patch shape, the
    /// mandatory no-cache pair LAST (ADR 0072) — and its body as ONLY the
    /// phase write plus the identity guards. The owner-only tempfile is
    /// gone when the call returns.
    #[test]
    #[cfg(unix)]
    fn the_approval_patch_sends_its_exact_argv_and_guarded_body() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        match kube.patch_plan_approval(NAME, NAMESPACE, UID, RV, &CancellationToken::new()) {
            Ok(KubeApprovalPatched::Recorded) => {}
            other => panic!("expected Recorded, got {other:?}"),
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
                "migrationplan.apprafter.io",
                NAME,
                "-n",
                NAMESPACE,
                // The status SUBRESOURCE, pinned: a status.phase write goes
                // through the status endpoint, never the main resource.
                "--subresource=status",
                "--type=merge",
                "--patch-file",
                before[11].as_str(), // the body file's path is the only dynamic part
            ]
        );
        assert!(
            !std::path::Path::new(&before[11]).exists(),
            "the tempfile leaked"
        );
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(r.bin.join("body")).unwrap()).unwrap();
        // The guarded document: ONLY the phase write plus the two
        // identity guards — no name/namespace of its own (they ride the
        // argv), no approvedAt, no approvedBy, no controller field.
        assert_eq!(body.as_object().unwrap().len(), 2, "{body}");
        assert_eq!(body["metadata"].as_object().unwrap().len(), 2);
        assert_eq!(
            body["metadata"],
            json!({ "uid": UID, "resourceVersion": RV })
        );
        assert_eq!(body["status"], json!({ "phase": PHASE_APPROVED }));
    }

    /// The verdicts are the classifier's, one shared rule with the sibling
    /// transports: an explicit `Conflict` reason is the identity guards'
    /// definitive refusal, an explicit `Forbidden` a pre-commit denial,
    /// and an unrecognised end is the honest unknown — the patch may have
    /// landed, nothing may retry.
    #[test]
    #[cfg(unix)]
    fn a_conflict_a_denial_and_an_unknown_end_are_their_typed_verdicts() {
        use std::os::unix::fs::PermissionsExt;

        let cases = [
            (
                "Error from server (Conflict): Operation cannot be fulfilled on \
                 migrationplans.apprafter.io \"shop-1\": the object has been modified",
                KubeApprovalPatched::Conflict,
            ),
            (
                "Error from server (Forbidden): migrationplans.apprafter.io \"shop-1\" \
                 is forbidden: User \"u\" cannot patch resource",
                KubeApprovalPatched::Refused {
                    kind: crate::kube::KubeErrorKind::Forbidden,
                },
            ),
            (
                "error: the connection was closed by the remote end",
                KubeApprovalPatched::Unknown,
            ),
        ];
        for (stderr, want) in cases {
            let r = rig(Duration::from_secs(1));
            fake_kubectl(&r.bin, "echo 'skip' >&2\nexit 1\n");
            // The fake must print the case's stderr and exit 1.
            let bin = r.bin.join("kubectl");
            let body = format!(
                "#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\nprintf '%s\\n' \"{stderr}\" >&2\nexit 1\n"
            );
            std::fs::write(&bin, body).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let kube = r.kube();
            match kube.patch_plan_approval(NAME, NAMESPACE, UID, RV, &CancellationToken::new()) {
                Ok(verdict) => assert_eq!(verdict, want, "{stderr}"),
                other => panic!("{stderr}: expected a verdict, got {other:?}"),
            }
        }
    }

    /// A shape no apiserver could have answered — a name that is not a
    /// Kubernetes object name — is a typed `Err` fired BEFORE anything is
    /// built, written or spawned: the fake never ran, no argv exists.
    #[test]
    #[cfg(unix)]
    fn a_refused_shape_proves_nothing_ran() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        let error = kube
            .patch_plan_approval("Shop_1", NAMESPACE, UID, RV, &CancellationToken::new())
            .expect_err("a malformed name is refused at the door");
        assert!(
            error.to_string().contains("refused before dispatch"),
            "{error:?}"
        );
        assert!(
            !r.bin.join("argv").exists(),
            "nothing ran: the fake was never invoked"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_rejection_patch_sends_its_exact_argv_and_guarded_body() {
        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let kube = r.kube();
        match kube.patch_plan_rejection(
            "platform-bump",
            "apprafter-system",
            UID,
            RV,
            &CancellationToken::new(),
        ) {
            Ok(KubeRejectionPatched::Recorded) => {}
            other => panic!("expected Recorded, got {other:?}"),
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
                "migrationplan.apprafter.io",
                "platform-bump",
                "-n",
                "apprafter-system",
                "--subresource=status",
                "--type=merge",
                "--patch-file",
                before[11].as_str(),
            ]
        );
        assert!(!std::path::Path::new(&before[11]).exists());
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(r.bin.join("body")).unwrap()).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 2, "{body}");
        assert_eq!(
            body["metadata"],
            json!({ "uid": UID, "resourceVersion": RV })
        );
        assert_eq!(body["status"], json!({ "phase": PHASE_REJECTED }));
    }

    #[test]
    #[cfg(unix)]
    fn rejection_verdicts_classify_without_leaking_stderr_and_refuse_malformed_identity() {
        use std::os::unix::fs::PermissionsExt;

        let cases = [
            (
                "Error from server (Conflict): Operation cannot be fulfilled",
                KubeRejectionPatched::Conflict,
            ),
            (
                "Error from server (Forbidden): secret-raw-token-should-not-leak",
                KubeRejectionPatched::Refused {
                    kind: crate::kube::KubeErrorKind::Forbidden,
                },
            ),
            (
                "error: EOF reading apiserver stream",
                KubeRejectionPatched::Unknown,
            ),
        ];
        for (stderr, want) in cases {
            let r = rig(Duration::from_secs(1));
            fake_kubectl(&r.bin, "");
            let bin = r.bin.join("kubectl");
            let body = format!(
                "#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\nprintf '%s\\n' \"{stderr}\" >&2\nexit 1\n"
            );
            std::fs::write(&bin, body).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let kube = r.kube();
            let got = kube
                .patch_plan_rejection(
                    "platform-bump",
                    "apprafter-system",
                    UID,
                    RV,
                    &CancellationToken::new(),
                )
                .unwrap();
            assert_eq!(got, want, "{stderr}");
        }

        let r = rig(Duration::from_secs(1));
        fake_kubectl(&r.bin, DUMP_ARGV_AND_COPY_BODY);
        let err = r
            .kube()
            .patch_plan_rejection(
                "Bad_Name",
                "apprafter-system",
                UID,
                RV,
                &CancellationToken::new(),
            )
            .expect_err("malformed name must fail before spawn");
        assert!(
            err.to_string().contains("refused before dispatch"),
            "{err:?}"
        );
        assert!(!r.bin.join("argv").exists());
    }
}
