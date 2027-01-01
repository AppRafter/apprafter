// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Narrow write transport for triggering zero-downtime credential rotation on
//! `ResourceClaim` objects (`apprafter.io/rotate-credentials`).

use serde_json::{json, Value};

use super::data::{applied_of, refused_before_dispatch, KubeDataApplied};
use super::{io_error, KubeErrorKind, KubectlKube};
use crate::apps::is_dns_subdomain;
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};

/// Annotation patched onto a `ResourceClaim` to trigger immediate rotation.
pub const ROTATE_CREDENTIALS_ANNOTATION: &str = "apprafter.io/rotate-credentials";

/// Plural qualified resource name for AppRafter `ResourceClaim`.
pub const RESOURCECLAIM_RESOURCE: &str = "resourceclaims.apprafter.io";

/// Narrow write seam for triggering credential rotation on one `ResourceClaim`.
pub trait KubeRotateWrite: Send + Sync {
    fn patch_resource_claim_rotation(
        &self,
        namespace: &str,
        name: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;
}

/// Build the JSON merge patch body that sets `apprafter.io/rotate-credentials`.
pub fn rotate_credentials_patch_body(token: &str) -> Value {
    json!({
        "metadata": {
            "annotations": {
                ROTATE_CREDENTIALS_ANNOTATION: token,
            }
        }
    })
}

impl KubeRotateWrite for KubectlKube {
    fn patch_resource_claim_rotation(
        &self,
        namespace: &str,
        name: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        if !is_dns_subdomain(namespace) || !is_dns_subdomain(name) {
            return Err(refused_before_dispatch(
                "namespace or resource claim name is not a valid DNS-1123 name",
            ));
        }
        if token.trim().is_empty() {
            return Err(refused_before_dispatch(
                "rotation annotation token must not be empty",
            ));
        }
        let body = serde_json::to_vec(&rotate_credentials_patch_body(token)).map_err(|e| {
            CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: format!("serialise rotation merge patch: {e}"),
            }
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-rot-patch-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "patch".to_string(),
            RESOURCECLAIM_RESOURCE.to_string(),
            name.to_string(),
            "-n".to_string(),
            namespace.to_string(),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_body_sets_only_rotate_credentials_annotation() {
        let patch = rotate_credentials_patch_body("2027-01-01T16:00:00Z");
        assert_eq!(
            patch,
            json!({
                "metadata": {
                    "annotations": {
                        "apprafter.io/rotate-credentials": "2027-01-01T16:00:00Z"
                    }
                }
            })
        );
    }
}
