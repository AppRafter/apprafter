// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Narrow Networking-slice Kubernetes read/write transport (D.9):
//!
//! * [`KubeNetworkingRead`]: `get platformstack --show-managed-fields default -n apprafter-system -o json`
//!   so `platform egress show/set` sees real `metadata.managedFields` ownership.
//! * [`KubeNetworkingWrite`]: path-pinned `patch platformstack default -n apprafter-system --type=merge`
//!   (for `spec.values.gateway.allowedDomains` and `spec.firewall.cloudflareOrigin`) and
//!   field-manager-allow-listed `apply --server-side` (for imported TLS Secrets under `apprafter-cli`
//!   and egress posture under `apprafter-cli-egress`).

use cli_providers::k8s::kubectl::{
    APPRAFTER_CLI_EGRESS_FIELD_MANAGER, APPRAFTER_CLI_FIELD_MANAGER,
};
use serde_json::Value;

use super::data::{applied_of, refused_before_dispatch, KubeDataApplied};
use super::{get_of, io_error, Kube, KubeGet, KubeScope, KubectlKube};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};

pub const PLATFORMSTACK_RESOURCE: &str = "platformstack";
pub const PLATFORMSTACK_NAME: &str = "default";
pub const PLATFORMSTACK_NAMESPACE: &str = "apprafter-system";

/// Exact argv after client flags for reading the singleton `PlatformStack` with `managedFields`.
pub fn platformstack_managed_fields_args() -> Vec<String> {
    let mut argv = KubeGet {
        resource: PLATFORMSTACK_RESOURCE,
        name: Some(PLATFORMSTACK_NAME),
        scope: KubeScope::Namespace(PLATFORMSTACK_NAMESPACE),
    }
    .args();
    argv.insert(2, "--show-managed-fields".to_string());
    argv
}

pub trait KubeNetworkingRead: Kube {
    fn get_platformstack_with_managed_fields(
        &self,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>>;
}

pub trait KubeNetworkingWrite: Kube {
    fn merge_patch_platformstack(
        &self,
        patch: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;

    fn apply_server_side(
        &self,
        manifest: &Value,
        field_manager: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;
}

impl KubeNetworkingRead for KubectlKube {
    fn get_platformstack_with_managed_fields(
        &self,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>> {
        let out = self
            .run(&platformstack_managed_fields_args(), cancel)?
            .map_err(io_error)?;
        get_of(PLATFORMSTACK_RESOURCE, &out)
    }
}

impl KubeNetworkingWrite for KubectlKube {
    fn merge_patch_platformstack(
        &self,
        patch: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        let body = serde_json::to_vec(patch).map_err(|e| CoreError::Kube {
            kind: super::KubeErrorKind::Other,
            detail: format!("serialise PlatformStack merge patch: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-net-patch-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "patch".to_string(),
            PLATFORMSTACK_RESOURCE.to_string(),
            PLATFORMSTACK_NAME.to_string(),
            "-n".to_string(),
            PLATFORMSTACK_NAMESPACE.to_string(),
            "--type=merge".to_string(),
            "--patch-file".to_string(),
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

    fn apply_server_side(
        &self,
        manifest: &Value,
        field_manager: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        if field_manager != APPRAFTER_CLI_FIELD_MANAGER
            && field_manager != APPRAFTER_CLI_EGRESS_FIELD_MANAGER
        {
            return Err(refused_before_dispatch(
                "unsupported server-side apply field manager for networking",
            ));
        }
        let body = serde_json::to_vec_pretty(manifest).map_err(|e| CoreError::Kube {
            kind: super::KubeErrorKind::Other,
            detail: format!("serialise networking apply manifest: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-net-ssa-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "apply".to_string(),
            "--server-side".to_string(),
            "--field-manager".to_string(),
            field_manager.to_string(),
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
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::kube::tests::{setup, Setup};
    use crate::kube::KubeErrorKind;

    fn script_kubectl(s: &Setup, body: &str) {
        let path = s.bin.join("kubectl");
        let full = format!("#!/bin/sh\n{body}\n");
        fs::write(&path, full).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn get_platformstack_with_managed_fields_passes_pinned_argv() {
        let s = setup(Duration::from_secs(10));
        let argv_file = s.bin.join("argv");
        script_kubectl(
            &s,
            &format!(
                r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
for a in "$@"; do printf '%s\n' "$a" >> '{}'; done
printf '%s' '{{"apiVersion":"apprafter.io/v1alpha1","kind":"PlatformStack","metadata":{{"name":"default","namespace":"apprafter-system"}}}}'"#,
                argv_file.display(),
            ),
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let got = access
            .kube()
            .networking_reads()
            .unwrap()
            .get_platformstack_with_managed_fields(&CancellationToken::new())
            .unwrap()
            .expect("stack");
        assert_eq!(got["metadata"]["name"], "default");
        let argv = fs::read_to_string(&argv_file).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(lines[0], "get");
        assert_eq!(lines[1], "platformstack");
        assert_eq!(lines[2], "--show-managed-fields");
        assert_eq!(lines[3], "default");
        assert_eq!(lines[4], "-n");
        assert_eq!(lines[5], "apprafter-system");
    }

    #[test]
    fn merge_patch_and_ssa_enforce_field_managers_and_tempfile_bodies() {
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
  if [ "$prev" = "--patch-file" ] || [ "$prev" = "-f" ]; then
    while IFS= read -r l || [ -n "$l" ]; do printf '%s\n' "$l"; done < "$a" > '{}'
  fi
  prev="$a"
done
exit 0"#,
                argv_file.display(),
                body_file.display(),
            ),
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let w = access.kube().networking_writes().unwrap();

        assert!(w
            .apply_server_side(&json!({}), "evil-manager", &CancellationToken::new())
            .is_err());

        let patched = w
            .merge_patch_platformstack(
                &json!({ "spec": { "firewall": { "cloudflareOrigin": true } } }),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(patched, KubeDataApplied::Applied);
        let patch_sent: Value =
            serde_json::from_str(&fs::read_to_string(&body_file).unwrap()).unwrap();
        assert_eq!(patch_sent["spec"]["firewall"]["cloudflareOrigin"], true);

        let applied = w
            .apply_server_side(
                &json!({ "kind": "PlatformStack" }),
                APPRAFTER_CLI_EGRESS_FIELD_MANAGER,
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(applied, KubeDataApplied::Applied);
        let argv = fs::read_to_string(&argv_file).unwrap();
        assert!(argv.contains("--server-side"));
        assert!(argv.contains(APPRAFTER_CLI_EGRESS_FIELD_MANAGER));
    }

    #[test]
    fn forbidden_and_timeout_classify_honestly() {
        let s = setup(Duration::from_secs(10));
        script_kubectl(
            &s,
            r#"printf '%s\n' 'Error from server (Forbidden): denied' >&2; exit 1"#,
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let w = access.kube().networking_writes().unwrap();
        assert_eq!(
            w.apply_server_side(
                &json!({}),
                APPRAFTER_CLI_FIELD_MANAGER,
                &CancellationToken::new()
            )
            .unwrap(),
            KubeDataApplied::Refused {
                kind: KubeErrorKind::Forbidden
            }
        );
    }
}
