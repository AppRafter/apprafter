// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Data domain modules (`db`, `volume`, `secret`, `repo_creds` — D.8):
//! read-only inventory + detail queries and guarded bounded/destructive
//! mutation prepare/execute plans shared between CLI and AppRafter Desktop.

use serde_json::Value;

use crate::apps::is_dns_label;
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeGet, KubeScope};

pub mod db;
pub mod repo_creds;
pub mod secret;
pub mod volume;

pub(crate) fn text(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub(crate) fn validate_dns_1123(name: &str, what: &str) -> Result<(), String> {
    if !is_dns_label(name) {
        return Err(format!(
            "{what} '{name}' must be 1..63 DNS-1123 characters (lowercase [a-z0-9-], starting and ending alphanumeric)."
        ));
    }
    Ok(())
}

/// Checks whether a Kubernetes namespace exists via exact `get namespace <ns>`.
pub(crate) fn namespace_exists(
    kube: &dyn Kube,
    namespace: &str,
    cancel: &CancellationToken,
) -> CoreResult<bool> {
    let q = KubeGet {
        resource: "namespace",
        name: Some(namespace),
        scope: KubeScope::Default,
    };
    Ok(kube.get(&q, cancel)?.is_some())
}

/// Best-effort ResourceClaim inventory read: `None` means the read failed (e.g.
/// RBAC 403) — callers must treat `None` as unmeasured, never zero binders.
pub(crate) fn list_resource_claims(
    kube: &dyn Kube,
    scope: KubeScope<'_>,
    cancel: &CancellationToken,
) -> Option<Vec<Value>> {
    let q = KubeGet {
        resource: "resourceclaim.apprafter.io",
        name: None,
        scope,
    };
    match kube.get(&q, cancel) {
        Ok(Some(v)) => Some(
            v.get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        ),
        Ok(None) => Some(Vec::new()),
        Err(_) => None,
    }
}

/// Active non-deleting ResourceClaim names bound to `shared_ref` (matching CLI
/// `db::binders_of`), scoped to `target_ns` when provided.
pub(crate) fn active_claim_names_by_ref(
    claims: &[Value],
    target_ns: Option<&str>,
    shared_ref: &str,
) -> Vec<String> {
    let mut out: Vec<String> = claims
        .iter()
        .filter(|c| {
            let ns_ok = match target_ns {
                Some(ns) => c.pointer("/metadata/namespace").and_then(Value::as_str) == Some(ns),
                None => true,
            };
            ns_ok
                && c.pointer("/spec/sharedRef").and_then(Value::as_str) == Some(shared_ref)
                && c.pointer("/metadata/deletionTimestamp").is_none()
        })
        .filter_map(|c| {
            c.pointer("/metadata/name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
pub(crate) fn test_target(name: &str) -> (tempfile::TempDir, crate::target_ref::TargetRef) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://unused");
    let t = cli_core::target::Target {
        name: name.to_string(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    let tr = crate::target_ref::TargetRef::named(&ctx, name).unwrap();
    (dir, tr)
}
