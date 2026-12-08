// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Narrow cluster write & raw-cert read transport for Data resources (`db`,
//! `volume`, `secret`, `repo creds` — D.8): create-only manifests, idempotent
//! `apply -f` for SealedSecrets/SourceCredentials, explicit namespace creation,
//! identity-conditional DELETE for `SharedDatabase`/`SharedVolume`/`SourceCredential`,
//! idempotent `--ignore-not-found` cleanup for `SealedSecret`/`Secret`, and the
//! pinned raw GET for the sealed-secrets controller public X.509 cert.

use std::io;

use cli_core::diagnose::classify_kubectl;
use cli_providers::k8s::sealing::controller_cert_raw_path;
use serde::Serialize;
use serde_json::Value;

use super::remove::{body_bytes, delete_args, delete_options, deleted_of, status_reason};
use super::{
    child_umask, create_of, io_error, raw_args, raw_reason, Finished, Kube, KubeCreate,
    KubeCreated, KubeDeleted, KubeErrorKind, KubectlKube, KUBECTL_GRACE,
};
use crate::apps::is_dns_subdomain;
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::tools::ToolId;

pub const DATA_GROUP_VERSION: &str = "apprafter.io/v1alpha1";

/// Verdict of a single `kubectl apply -f <tempfile>` for SealedSecrets / SourceCredentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "apply", rename_all = "snake_case")]
pub enum KubeDataApplied {
    Applied,
    Refused { kind: KubeErrorKind },
    Unknown,
}

/// Verdict of a single `kubectl delete <kind> <name> -n <ns> --ignore-not-found`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "delete", rename_all = "snake_case")]
pub enum KubeDataDeleteOutcome {
    Deleted,
    AlreadyGone,
    Refused { kind: KubeErrorKind },
    Unknown,
}

/// Narrow Data-slice write + controller-cert read seam over [`Kube`].
pub trait KubeDataWrite: Kube {
    fn create_manifest(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeCreated>;

    fn apply_manifest(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;

    fn create_namespace(
        &self,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeCreated>;

    #[allow(clippy::too_many_arguments)]
    fn delete_conditional(
        &self,
        group_version: &str,
        plural: &str,
        namespace: &str,
        name: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDeleted>;

    fn delete_ignore_missing(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataDeleteOutcome>;

    fn get_raw_text(
        &self,
        path: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Result<String, (KubeErrorKind, String)>>;
}

impl KubeDataWrite for KubectlKube {
    fn create_manifest(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeCreated> {
        KubeCreate::create(self, manifest, cancel)
    }

    fn apply_manifest(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        let body = serde_json::to_vec_pretty(manifest).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("serialise the data manifest: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-data-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "apply".to_string(),
            "-f".to_string(),
            file.path().display().to_string(),
        ];
        let finished = match self.run_write_args(&args, cancel) {
            Ok(Some(out)) => out,
            Ok(None) => {
                drop(file);
                return Ok(KubeDataApplied::Unknown);
            }
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        drop(file);
        Ok(applied_of(&finished))
    }

    fn create_namespace(
        &self,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeCreated> {
        cancel.check()?;
        if !is_dns_subdomain(namespace) {
            return Err(refused_before_dispatch(
                "the target namespace is not a valid DNS-1123 name",
            ));
        }
        let args = vec![
            "create".to_string(),
            "namespace".to_string(),
            namespace.to_string(),
        ];
        match self.run_write_args(&args, cancel)? {
            Some(out) => Ok(create_of(&out)),
            None => Ok(KubeCreated::Unknown),
        }
    }

    fn delete_conditional(
        &self,
        group_version: &str,
        plural: &str,
        namespace: &str,
        name: &str,
        uid: &str,
        resource_version: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDeleted> {
        cancel.check()?;
        if group_version != DATA_GROUP_VERSION {
            return Err(refused_before_dispatch("unsupported API group/version"));
        }
        if !matches!(
            plural,
            "shareddatabases" | "sharedvolumes" | "sourcecredentials"
        ) {
            return Err(refused_before_dispatch("unsupported Data resource plural"));
        }
        if !is_dns_subdomain(namespace) || !is_dns_subdomain(name) {
            return Err(refused_before_dispatch(
                "the namespace or resource name is not a Kubernetes object name",
            ));
        }
        if uid.is_empty() || uid.chars().any(char::is_whitespace) {
            return Err(refused_before_dispatch(
                "the reviewed uid is empty or carries whitespace",
            ));
        }
        if resource_version.is_empty() || resource_version.chars().any(char::is_whitespace) {
            return Err(refused_before_dispatch(
                "the reviewed resourceVersion is empty or carries whitespace",
            ));
        }
        let url = format!("/apis/{group_version}/namespaces/{namespace}/{plural}/{name}");
        let bytes = body_bytes(
            &delete_options(uid, resource_version),
            "the DeleteOptions body",
        )?;
        match self.run_conditional(&bytes, |body| delete_args(&url, body), cancel)? {
            Some(out) => Ok(deleted_of(&out)),
            None => Ok(KubeDeleted::Unknown),
        }
    }

    fn delete_ignore_missing(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataDeleteOutcome> {
        cancel.check()?;
        if !matches!(kind, "sealedsecret" | "secret") {
            return Err(refused_before_dispatch(
                "unsupported kind for ignore-not-found delete",
            ));
        }
        if !is_dns_subdomain(namespace) || !is_dns_subdomain(name) {
            return Err(refused_before_dispatch(
                "the namespace or secret name is not a Kubernetes object name",
            ));
        }
        let args = vec![
            "delete".to_string(),
            kind.to_string(),
            name.to_string(),
            "-n".to_string(),
            namespace.to_string(),
            "--ignore-not-found".to_string(),
        ];
        match self.run_write_args(&args, cancel)? {
            Some(out) => Ok(delete_ignore_missing_of(&out)),
            None => Ok(KubeDataDeleteOutcome::Unknown),
        }
    }

    fn get_raw_text(
        &self,
        path: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Result<String, (KubeErrorKind, String)>> {
        if path != controller_cert_raw_path() {
            return Err(refused_before_dispatch(
                "raw text reads are restricted to the sealed-secrets controller public certificate",
            ));
        }
        match self.run(&raw_args(path), cancel)? {
            Ok(out) => {
                if !out.success {
                    return Ok(Err((
                        classify_kubectl(&out.stderr).into(),
                        raw_reason(&out.stderr),
                    )));
                }
                match String::from_utf8(out.stdout) {
                    Ok(pem) => Ok(Ok(pem)),
                    Err(e) => Ok(Err((
                        KubeErrorKind::Other,
                        format!("{path}: certificate response was not UTF-8: {e}"),
                    ))),
                }
            }
            Err(e) => Ok(Err((
                KubeErrorKind::Other,
                format!("could not run kubectl: {e}"),
            ))),
        }
    }
}

impl KubectlKube {
    pub(super) fn run_write_args(
        &self,
        args: &[String],
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Finished>> {
        cancel.check()?;
        let mut cmd = self.configured_command(args)?;
        self.no_cache_marker(&mut cmd)?;
        child_umask(&mut cmd);
        let deadline = self.ctx.request_timeout() + KUBECTL_GRACE;
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                    return Err(io_error(e));
                }
                return Ok(None);
            }
        };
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

pub(super) fn refused_before_dispatch(detail: &str) -> CoreError {
    CoreError::Kube {
        kind: KubeErrorKind::Other,
        detail: format!("data write refused before dispatch: {detail}"),
    }
}

pub(super) fn applied_of(out: &Finished) -> KubeDataApplied {
    use cli_core::diagnose::KubectlFailure as F;
    if out.success {
        return KubeDataApplied::Applied;
    }
    match classify_kubectl(&out.stderr) {
        F::Unauthorized => KubeDataApplied::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        F::Forbidden => KubeDataApplied::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        _ => KubeDataApplied::Unknown,
    }
}

fn delete_ignore_missing_of(out: &Finished) -> KubeDataDeleteOutcome {
    if out.success {
        let trimmed = String::from_utf8_lossy(&out.stdout);
        return if trimmed.trim().is_empty() {
            KubeDataDeleteOutcome::AlreadyGone
        } else {
            KubeDataDeleteOutcome::Deleted
        };
    }
    match status_reason(&out.stderr) {
        Some("Forbidden") => KubeDataDeleteOutcome::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        Some("Unauthorized") => KubeDataDeleteOutcome::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        _ => KubeDataDeleteOutcome::Unknown,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::*;
    use crate::kube::tests::{setup, Setup};

    fn script_kubectl(s: &Setup, body: &str) {
        let path = s.bin.join("kubectl");
        let full = format!("#!/bin/sh\n{body}\n");
        fs::write(&path, full).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn delete_conditional_sends_exact_raw_endpoint_and_preconditions() {
        let s = setup(Duration::from_secs(10));
        let argv_file = s.bin.join("argv");
        let body_file = s.bin.join("body");
        script_kubectl(
            &s,
            &format!(
                r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
prev=""
for a in "$@"; do
  printf '%s\n' "$a" >> '{}'
  if [ "$prev" = "-f" ]; then while IFS= read -r l || [ -n "$l" ]; do printf '%s\n' "$l"; done < "$a" > '{}'; fi
  prev="$a"
done
if [ "$1" = "delete" ] && [ "$2" = "--raw" ]; then
  exit 0
fi
exit 1"#,
                argv_file.display(),
                body_file.display()
            ),
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let got = access
            .kube()
            .data_writes()
            .unwrap()
            .delete_conditional(
                DATA_GROUP_VERSION,
                "shareddatabases",
                "shop",
                "orders-db",
                "uid-1",
                "42",
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(got, KubeDeleted::Deleted);
        let argv = fs::read_to_string(&argv_file).unwrap();
        assert!(
            argv.contains("/apis/apprafter.io/v1alpha1/namespaces/shop/shareddatabases/orders-db")
        );
        let sent: Value = serde_json::from_str(&fs::read_to_string(&body_file).unwrap()).unwrap();
        assert_eq!(sent["preconditions"]["uid"], "uid-1");
        assert_eq!(sent["preconditions"]["resourceVersion"], "42");
    }

    #[test]
    fn delete_conditional_classifies_conflict_and_refuses_bad_identity() {
        let s = setup(Duration::from_secs(10));
        script_kubectl(
            &s,
            r#"printf '%s\n' 'Error from server (Conflict): object modified' >&2; exit 1"#,
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let w = access.kube().data_writes().unwrap();
        assert_eq!(
            w.delete_conditional(
                DATA_GROUP_VERSION,
                "sharedvolumes",
                "shop",
                "vol",
                "u1",
                "7",
                &CancellationToken::new()
            )
            .unwrap(),
            KubeDeleted::Conflict
        );
        assert!(w
            .delete_conditional(
                DATA_GROUP_VERSION,
                "secrets",
                "shop",
                "x",
                "u1",
                "7",
                &CancellationToken::new()
            )
            .is_err());
        assert!(w
            .delete_conditional(
                DATA_GROUP_VERSION,
                "sharedvolumes",
                "BAD",
                "vol",
                "u1",
                "7",
                &CancellationToken::new()
            )
            .is_err());
    }

    #[test]
    fn get_raw_text_pins_controller_cert_path() {
        let s = setup(Duration::from_secs(10));
        script_kubectl(&s, r#"printf '%s' 'PEM-DATA'"#);
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let w = access.kube().data_writes().unwrap();
        assert!(w
            .get_raw_text("/apis/other", &CancellationToken::new())
            .is_err());
        let got = w
            .get_raw_text(&controller_cert_raw_path(), &CancellationToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(got, "PEM-DATA");
    }
}
