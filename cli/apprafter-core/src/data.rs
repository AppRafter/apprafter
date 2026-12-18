// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Data domain modules (`db`, `volume`, `secret`, `repo_creds` — D.8):
//! read-only inventory + detail queries and guarded bounded/destructive
//! mutation prepare/execute plans shared between CLI and AppRafter Desktop.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::apps::{is_dns_label, workload_refs};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeGet, KubeScope};

pub mod db;
pub mod repo_creds;
pub mod secret;
pub mod volume;

/// One active `ResourceClaim` bound to a `SharedDatabase` or `SharedVolume`, enriched
/// with its owning AppRafter `Application` workload and parent Argo CD registration when
/// discoverable from cluster metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BoundClaimRef {
    pub claim_name: String,
    pub namespace: String,
    pub workload: Option<String>,
    pub registration: Option<String>,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArgoWorkloadOwner {
    pub registration: String,
    pub project: Option<String>,
}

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

/// Active non-deleting ResourceClaims bound to `shared_ref` (via `spec.sharedRef`),
/// scoped to `target_ns` when provided.
pub(crate) fn active_claims_for_shared_db<'a>(
    claims: &'a [Value],
    target_ns: Option<&str>,
    db_name: &str,
) -> Vec<&'a Value> {
    claims
        .iter()
        .filter(|c| {
            let ns_ok = match target_ns {
                Some(ns) => c.pointer("/metadata/namespace").and_then(Value::as_str) == Some(ns),
                None => true,
            };
            ns_ok
                && c.pointer("/spec/sharedRef").and_then(Value::as_str) == Some(db_name)
                && c.pointer("/metadata/deletionTimestamp").is_none()
        })
        .collect()
}

/// Active non-deleting ResourceClaims bound to `vol_name` (via `apprafter.io/shared-volume`
/// label written by the Application controller, or legacy `spec.sharedRef`), scoped to
/// `target_ns` when provided.
pub(crate) fn active_claims_for_shared_volume<'a>(
    claims: &'a [Value],
    target_ns: Option<&str>,
    vol_name: &str,
) -> Vec<&'a Value> {
    claims
        .iter()
        .filter(|c| {
            let ns_ok = match target_ns {
                Some(ns) => c.pointer("/metadata/namespace").and_then(Value::as_str) == Some(ns),
                None => true,
            };
            let matches_ref = c
                .pointer("/metadata/labels/apprafter.io~1shared-volume")
                .and_then(Value::as_str)
                == Some(vol_name)
                || c.pointer("/spec/sharedRef").and_then(Value::as_str) == Some(vol_name);
            ns_ok && matches_ref && c.pointer("/metadata/deletionTimestamp").is_none()
        })
        .collect()
}

/// Active non-deleting ResourceClaim names bound to `shared_ref` (matching CLI
/// `db::binders_of`), scoped to `target_ns` when provided.
pub(crate) fn active_claim_names_by_ref(
    claims: &[Value],
    target_ns: Option<&str>,
    shared_ref: &str,
) -> Vec<String> {
    let mut out: Vec<String> = active_claims_for_shared_db(claims, target_ns, shared_ref)
        .into_iter()
        .filter_map(|c| {
            c.pointer("/metadata/name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    out.sort();
    out
}

/// Active non-deleting ResourceClaim names bound to a `SharedVolume`.
pub(crate) fn active_volume_claim_names(
    claims: &[Value],
    target_ns: Option<&str>,
    vol_name: &str,
) -> Vec<String> {
    let mut out: Vec<String> = active_claims_for_shared_volume(claims, target_ns, vol_name)
        .into_iter()
        .filter_map(|c| {
            c.pointer("/metadata/name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    out.sort();
    out
}

/// Owning AppRafter `Application` name recorded in `metadata.ownerReferences`.
pub(crate) fn owner_application_name(claim: &Value) -> Option<String> {
    claim
        .pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .and_then(|refs| {
            refs.iter().find_map(|r| {
                let is_app = r.get("kind").and_then(Value::as_str) == Some("Application");
                let api_ok = match r.get("apiVersion").and_then(Value::as_str) {
                    Some(v) => v.starts_with("apprafter.io/"),
                    None => true,
                };
                if !is_app || !api_ok {
                    return None;
                }
                r.get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
        })
}

/// Best-effort index `(workload_namespace, workload_name) -> Argo CD registration + project`.
/// Never fails the parent data read when Argo CD Applications are unavailable or RBAC-denied.
pub(crate) fn list_argo_workload_owners(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> BTreeMap<(String, String), ArgoWorkloadOwner> {
    let q = KubeGet {
        resource: "application.argoproj.io",
        name: None,
        scope: KubeScope::Namespace("argocd"),
    };
    let items = match kube.get(&q, cancel) {
        Ok(Some(v)) => v
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Ok(None) | Err(_) => return BTreeMap::new(),
    };
    let mut sorted_items = items;
    sorted_items.sort_by(|a, b| {
        let an = a
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let bn = b
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        an.cmp(bn)
    });
    let mut owners = BTreeMap::new();
    for item in &sorted_items {
        let Some(reg_name) = text(item, "/metadata/name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let project = text(item, "/spec/project").filter(|s| !s.is_empty());
        for w in workload_refs(item) {
            if let Some(ns) = w.namespace {
                owners
                    .entry((ns, w.name))
                    .or_insert_with(|| ArgoWorkloadOwner {
                        registration: reg_name.clone(),
                        project: project.clone(),
                    });
            }
        }
    }
    owners
}

/// Build structured [`BoundClaimRef`] entries for matched `ResourceClaim` objects.
pub(crate) fn build_bound_claims(
    matched: &[&Value],
    owners: &BTreeMap<(String, String), ArgoWorkloadOwner>,
    fallback_ns: &str,
) -> Vec<BoundClaimRef> {
    let mut out: Vec<BoundClaimRef> = matched
        .iter()
        .filter_map(|c| {
            let claim_name = text(c, "/metadata/name").filter(|s| !s.is_empty())?;
            let namespace = text(c, "/metadata/namespace")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback_ns.to_string());
            let workload = owner_application_name(c);
            let owner = workload
                .as_ref()
                .and_then(|w| owners.get(&(namespace.clone(), w.clone())));
            Some(BoundClaimRef {
                claim_name,
                namespace,
                workload,
                registration: owner.map(|o| o.registration.clone()),
                project: owner.and_then(|o| o.project.clone()),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (
            a.workload.as_deref().unwrap_or(""),
            a.claim_name.as_str(),
            a.namespace.as_str(),
        )
            .cmp(&(
                b.workload.as_deref().unwrap_or(""),
                b.claim_name.as_str(),
                b.namespace.as_str(),
            ))
    });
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

#[cfg(test)]
mod tests {
    use super::validate_dns_1123;

    #[test]
    fn validate_dns_1123_enforces_63_char_boundary() {
        assert!(validate_dns_1123(&"a".repeat(63), "Name").is_ok());
        assert!(validate_dns_1123(&"a".repeat(64), "Name").is_err());
        assert!(validate_dns_1123("MyApp", "Name").is_err());
    }
}
