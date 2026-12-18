// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `SourceCredential` reads and guarded mutations (`repo creds list`,
//! `show`, `add`, `rotate`, `remove` — D.8d / ADR 0039).

use std::collections::{BTreeMap, BTreeSet};

use cli_providers::k8s::sealing::{
    build_sealed_secret, controller_cert_raw_path, public_key_from_cert_pem,
};
use serde::Serialize;
use serde_json::{json, Value};
use zeroize::Zeroize;

use crate::apps::register::coverage::{normalize_repo_url, repo_prefixes_of, SOURCECRED_NAMESPACE};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::SecretString;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::{KubeDataApplied, KubeDataDeleteOutcome, DATA_GROUP_VERSION};
use crate::kube::{Kube, KubeDeleted, KubeErrorKind, KubeGet, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

use super::{text, validate_dns_1123};

const GIT_USERNAME_ANNOTATION: &str = "apprafter.io/git-username";
const AUTH_TYPE_ANNOTATION: &str = "apprafter.io/auth-type";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourceCredentialCondition {
    pub kind: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourceCredentialRow {
    pub name: String,
    pub namespace: String,
    pub repo_prefixes: Vec<String>,
    pub registry_hosts: Vec<String>,
    pub status: String,
    pub auth_type: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourceCredentialDetail {
    pub name: String,
    pub namespace: String,
    pub repo_prefixes: Vec<String>,
    pub registry_hosts: Vec<String>,
    pub status: String,
    pub auth_type: Option<String>,
    pub username: Option<String>,
    pub material_ref: String,
    pub conditions: Vec<SourceCredentialCondition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "credential", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum NamedSourceCredential {
    Found { detail: SourceCredentialDetail },
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCredsAddRequest {
    pub name: String,
    pub url_prefix: String,
    pub auth_type: String,
    pub username: String,
    pub token: SecretString,
    pub skip_validation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRepoCredsAdd {
    InvalidName { name: String, message: String },
    InvalidUrlPrefix { url_prefix: String, message: String },
    UnsupportedAuthType { auth_type: String, message: String },
    EmptyUsername,
    EmptyToken,
    InvalidTokenFormat { message: String },
    AlreadyExists { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCredsAddPayload {
    pub target: TargetRef,
    pub name: String,
    pub git_prefix: String,
    pub registry_host: Option<String>,
    pub auth_type: String,
    pub username: String,
    pub token: SecretString,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsAddPrepared {
    Ready {
        git_prefix: String,
        inferred_registry_host: Option<String>,
        plan: Box<Plan<RepoCredsAddPayload>>,
    },
    Refused {
        why: NoRepoCredsAdd,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsAddExecuted {
    Added {
        name: String,
        git_prefix: String,
        registry_host: Option<String>,
    },
    AlreadyExists {
        name: String,
    },
    Refused {
        kind: KubeErrorKind,
    },
    CertUnavailable {
        kind: KubeErrorKind,
    },
    InvalidControllerCert,
    Unknown,
    WrongTarget {
        expected: String,
        carried: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCredsRotateRequest {
    pub name: String,
    pub token: SecretString,
    pub skip_validation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRepoCredsRotate {
    Missing { name: String },
    UnsupportedAuthType { auth_type: String, message: String },
    EmptyToken,
    InvalidTokenFormat { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCredsRotatePayload {
    pub target: TargetRef,
    pub name: String,
    pub username: String,
    pub token: SecretString,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRotatePrepared {
    Ready {
        plan: Box<Plan<RepoCredsRotatePayload>>,
    },
    Refused {
        why: NoRepoCredsRotate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRotateExecuted {
    Rotated { name: String },
    Missing { name: String },
    Refused { kind: KubeErrorKind },
    CertUnavailable { kind: KubeErrorKind },
    InvalidControllerCert,
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRepoCredsRemove {
    Missing {
        name: String,
    },
    InUse {
        name: String,
        dependent_apps: Vec<String>,
    },
    UnholdableIdentity {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCredsRemovePayload {
    pub target: TargetRef,
    pub name: String,
    pub uid: String,
    pub resource_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRemovePrepared {
    Ready {
        plan: Box<Plan<RepoCredsRemovePayload>>,
    },
    Refused {
        why: NoRepoCredsRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRemoveExecuted {
    Removed { name: String },
    AlreadyGone { name: String },
    Conflict { name: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

pub fn material_secret_name(cred_name: &str) -> String {
    format!("srccred-{cred_name}-material")
}

/// Normalize a URL prefix into scheme-less trailing-slash form for `spec.git.repoPrefixes`.
pub fn normalize_git_prefix(url_prefix: &str) -> String {
    let trimmed = url_prefix.trim();
    let no_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    format!("{}/", no_scheme.trim_end_matches('/'))
}

/// Infer GHCR registry host prefix (`github.com/<org>/` -> `ghcr.io/<lowercase-org>/`).
pub fn infer_registry_host(git_prefix: &str) -> Option<String> {
    let org = git_prefix.strip_prefix("github.com/")?;
    let org = org.split('/').next().filter(|s| !s.is_empty())?;
    Some(format!("ghcr.io/{}/", org.to_ascii_lowercase()))
}

fn validate_url_prefix(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Repository URL prefix cannot be empty.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Repository URL prefix cannot contain whitespace.".to_string());
    }
    let normalized = normalize_git_prefix(trimmed);
    let host_ok = normalized
        .split('/')
        .next()
        .is_some_and(|host| !host.is_empty());
    if !host_ok {
        return Err("Repository URL prefix must start with a host (e.g. github.com/org/).".into());
    }
    Ok(normalized)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthKind {
    Pat,
    Basic,
}

fn parse_auth_kind(raw: &str) -> Result<AuthKind, String> {
    match raw.trim() {
        "pat" => Ok(AuthKind::Pat),
        "basic" => Ok(AuthKind::Basic),
        "ssh" => {
            Err("SSH-key auth is not supported yet — choose 'pat' or 'basic' for now.".to_string())
        }
        other => Err(format!(
            "Unknown auth type '{other}' — accepted values are 'pat' or 'basic'."
        )),
    }
}

fn validate_token(
    token: &str,
    auth: AuthKind,
    skip_validation: bool,
) -> Result<(), (bool, String)> {
    if token.is_empty() {
        return Err((true, "Token cannot be empty.".to_string()));
    }
    if skip_validation {
        return Ok(());
    }
    if token.chars().any(char::is_whitespace) {
        return Err((
            false,
            "Token cannot contain whitespace; check for copied spaces or newlines.".to_string(),
        ));
    }
    if matches!(auth, AuthKind::Basic) {
        return Ok(());
    }
    if token.starts_with("github_pat_") {
        if token.len() < 80 {
            return Err((
                false,
                format!(
                    "GitHub fine-grained PAT length {} is too short — expected 80+ characters. Enable \"Skip token format validation\" if you are sure it is valid.",
                    token.len()
                ),
            ));
        }
        return Ok(());
    }
    if token.starts_with("ghp_") {
        if token.len() != 40 {
            return Err((
                false,
                format!(
                    "GitHub classic PAT length {} != 40 (expected 'ghp_' + 36 alphanumeric characters). Enable \"Skip token format validation\" to bypass.",
                    token.len()
                ),
            ));
        }
        return Ok(());
    }
    if token.starts_with("glpat-") {
        if token.len() < 20 {
            return Err((
                false,
                format!(
                    "GitLab PAT length {} is too short — expected 'glpat-' + 20+ characters. Enable \"Skip token format validation\" to bypass.",
                    token.len()
                ),
            ));
        }
        return Ok(());
    }
    if token.len() < 20 {
        return Err((
            false,
            format!(
                "Token shape not recognised and length {} < 20. Enable \"Skip token format validation\" for custom self-hosted providers.",
                token.len()
            ),
        ));
    }
    Ok(())
}

fn hosts_of(cred: &Value) -> Vec<String> {
    cred.pointer("/spec/registry/hosts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn conditions_of(cred: &Value) -> Vec<SourceCredentialCondition> {
    cred.pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let kind = c.get("type").and_then(Value::as_str)?.to_string();
                    let status = c
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("Unknown")
                        .to_string();
                    let reason = c.get("reason").and_then(Value::as_str).map(str::to_string);
                    let message = c.get("message").and_then(Value::as_str).map(str::to_string);
                    Some(SourceCredentialCondition {
                        kind,
                        status,
                        reason,
                        message,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn status_summary(cred: &Value) -> String {
    let conds = conditions_of(cred);
    if conds.is_empty() {
        return "pending".to_string();
    }
    let find = |kind: &str| {
        conds
            .iter()
            .find(|c| c.kind == kind)
            .map(|c| c.status.as_str())
    };
    let mut parts = Vec::new();
    if let Some(s) = find("GitPresent") {
        parts.push(format!("git:{s}"));
    }
    if let Some(s) = find("RegistryPresent") {
        parts.push(format!("registry:{s}"));
    }
    if parts.is_empty() {
        "pending".to_string()
    } else {
        parts.join(" ")
    }
}

fn esc_json_pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn annotation(cred: &Value, key: &str) -> Option<String> {
    text(
        cred,
        &format!("/metadata/annotations/{}", esc_json_pointer(key)),
    )
}

fn row_of(cred: &Value) -> Option<SourceCredentialRow> {
    let name = text(cred, "/metadata/name")?;
    let namespace =
        text(cred, "/metadata/namespace").unwrap_or_else(|| SOURCECRED_NAMESPACE.into());
    Some(SourceCredentialRow {
        name,
        namespace,
        repo_prefixes: repo_prefixes_of(cred),
        registry_hosts: hosts_of(cred),
        status: status_summary(cred),
        auth_type: annotation(cred, AUTH_TYPE_ANNOTATION),
        username: annotation(cred, GIT_USERNAME_ANNOTATION),
    })
}

fn detail_of(cred: &Value) -> Option<SourceCredentialDetail> {
    let row = row_of(cred)?;
    let material_ref = text(cred, "/spec/git/backend/sealedSecretRef/name")
        .unwrap_or_else(|| material_secret_name(&row.name));
    Some(SourceCredentialDetail {
        name: row.name,
        namespace: row.namespace,
        repo_prefixes: row.repo_prefixes,
        registry_hosts: row.registry_hosts,
        status: row.status,
        auth_type: row.auth_type,
        username: row.username,
        material_ref,
        conditions: conditions_of(cred),
    })
}

fn build_source_credential_cr(
    name: &str,
    git_prefix: &str,
    registry_host: Option<&str>,
    material_name: &str,
    username: &str,
    auth_type: &str,
) -> Value {
    let mut spec = json!({
        "git": {
            "backend": { "sealedSecretRef": { "name": material_name } },
            "repoPrefixes": [git_prefix],
        }
    });
    if let Some(host) = registry_host {
        spec["registry"] = json!({
            "backend": { "sealedSecretRef": { "name": material_name } },
            "hosts": [host],
        });
    }
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "SourceCredential",
        "metadata": {
            "name": name,
            "namespace": SOURCECRED_NAMESPACE,
            "labels": { "apprafter.io/managed-by": "apprafter" },
            "annotations": {
                GIT_USERNAME_ANNOTATION: username,
                AUTH_TYPE_ANNOTATION: auth_type,
            },
        },
        "spec": spec,
    })
}

fn find_dependent_argo_apps(
    kube: &dyn Kube,
    prefixes: &[String],
    cancel: &CancellationToken,
) -> CoreResult<Vec<String>> {
    if prefixes.is_empty() {
        return Ok(Vec::new());
    }
    let normalized: Vec<String> = prefixes.iter().map(|p| normalize_repo_url(p)).collect();
    let listed = kube.get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: None,
            scope: KubeScope::Namespace("argocd"),
        },
        cancel,
    )?;
    let items = listed
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut deps = BTreeSet::new();
    for item in items {
        let Some(url) = item.pointer("/spec/source/repoURL").and_then(Value::as_str) else {
            continue;
        };
        if normalized.iter().any(|p| url.starts_with(p)) {
            if let Some(app_name) = item.pointer("/metadata/name").and_then(Value::as_str) {
                deps.insert(app_name.to_string());
            }
        }
    }
    Ok(deps.into_iter().collect())
}

pub fn list_with(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SourceCredentialRow>> {
    let listed = kube.get(
        &KubeGet {
            resource: "sourcecredential",
            name: None,
            scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
        },
        cancel,
    )?;
    let items = listed
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut rows: Vec<SourceCredentialRow> = items.iter().filter_map(row_of).collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

pub fn show_with(
    kube: &dyn Kube,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<NamedSourceCredential> {
    let trimmed = name.trim();
    let found = kube.get(
        &KubeGet {
            resource: "sourcecredential",
            name: Some(trimmed),
            scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
        },
        cancel,
    )?;
    Ok(match found.as_ref().and_then(detail_of) {
        Some(detail) => NamedSourceCredential::Found { detail },
        None => NamedSourceCredential::Missing,
    })
}

pub fn add_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: RepoCredsAddRequest,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsAddPrepared> {
    cancel.check()?;
    let name = req.name.trim().to_string();
    if let Err(message) = validate_dns_1123(&name, "Credential name") {
        return Ok(RepoCredsAddPrepared::Refused {
            why: NoRepoCredsAdd::InvalidName { name, message },
        });
    }
    let git_prefix = match validate_url_prefix(&req.url_prefix) {
        Ok(p) => p,
        Err(message) => {
            return Ok(RepoCredsAddPrepared::Refused {
                why: NoRepoCredsAdd::InvalidUrlPrefix {
                    url_prefix: req.url_prefix.trim().to_string(),
                    message,
                },
            });
        }
    };
    let auth_kind = match parse_auth_kind(&req.auth_type) {
        Ok(k) => k,
        Err(message) => {
            return Ok(RepoCredsAddPrepared::Refused {
                why: NoRepoCredsAdd::UnsupportedAuthType {
                    auth_type: req.auth_type.trim().to_string(),
                    message,
                },
            });
        }
    };
    let username = req.username.trim().to_string();
    if username.is_empty() {
        return Ok(RepoCredsAddPrepared::Refused {
            why: NoRepoCredsAdd::EmptyUsername,
        });
    }
    if let Err((empty, message)) =
        validate_token(req.token.expose(), auth_kind, req.skip_validation)
    {
        return Ok(RepoCredsAddPrepared::Refused {
            why: if empty {
                NoRepoCredsAdd::EmptyToken
            } else {
                NoRepoCredsAdd::InvalidTokenFormat { message }
            },
        });
    }

    let existing = kube.get(
        &KubeGet {
            resource: "sourcecredential",
            name: Some(&name),
            scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
        },
        cancel,
    )?;
    if existing.is_some() {
        return Ok(RepoCredsAddPrepared::Refused {
            why: NoRepoCredsAdd::AlreadyExists { name },
        });
    }

    let inferred_registry_host = infer_registry_host(&git_prefix);
    let material_name = material_secret_name(&name);
    let mut changes = vec![
        PlannedChange {
            kind: "SealedSecret".to_string(),
            object: format!("{SOURCECRED_NAMESPACE}/{material_name}"),
            action: ChangeAction::Replace,
            detail: Some(format!(
                "Seals username '{username}' and token client-side via controller RSA-OAEP cert"
            )),
        },
        PlannedChange {
            kind: "SourceCredential".to_string(),
            object: format!("{SOURCECRED_NAMESPACE}/{name}"),
            action: ChangeAction::Create,
            detail: Some(match &inferred_registry_host {
                Some(host) => format!("Git prefix {git_prefix} + inferred registry {host}"),
                None => format!("Git prefix {git_prefix} (git-only credential)"),
            }),
        },
    ];
    let _ = &mut changes;

    let auth_str = req.auth_type.trim().to_string();
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Add source credential · {name}"),
        changes,
        payload: RepoCredsAddPayload {
            target,
            name,
            git_prefix,
            registry_host: inferred_registry_host.clone(),
            auth_type: auth_str,
            username,
            token: req.token,
        },
    });
    Ok(RepoCredsAddPrepared::Ready {
        git_prefix: plan.payload.git_prefix.clone(),
        inferred_registry_host,
        plan,
    })
}

pub fn add_execute_with(
    access: &ClusterAccess,
    plan: Plan<RepoCredsAddPayload>,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsAddExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(RepoCredsAddExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }

    if access
        .kube()
        .get(
            &KubeGet {
                resource: "sourcecredential",
                name: Some(&payload.name),
                scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
            },
            cancel,
        )?
        .is_some()
    {
        return Ok(RepoCredsAddExecuted::AlreadyExists { name: payload.name });
    }

    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");

    let pem = match writes.get_raw_text(&controller_cert_raw_path(), cancel)? {
        Ok(p) => p,
        Err((kind, _)) => return Ok(RepoCredsAddExecuted::CertUnavailable { kind }),
    };
    let Ok(pub_key) = public_key_from_cert_pem(&pem) else {
        return Ok(RepoCredsAddExecuted::InvalidControllerCert);
    };

    let material_name = material_secret_name(&payload.name);
    let mut data: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    data.insert("username".to_string(), payload.username.as_bytes().to_vec());
    data.insert(
        "password".to_string(),
        payload.token.expose().as_bytes().to_vec(),
    );
    let sealed_res = build_sealed_secret(
        &pub_key,
        SOURCECRED_NAMESPACE,
        &material_name,
        &data,
        "Opaque",
    );
    for v in data.values_mut() {
        v.zeroize();
    }
    let sealed = sealed_res
        .map_err(|e| CoreError::from(cli_core::CliError::Other(format!("seal secret: {e}"))))?;

    match writes.apply_manifest(&sealed, cancel)? {
        KubeDataApplied::Applied => {}
        KubeDataApplied::Refused { kind } => return Ok(RepoCredsAddExecuted::Refused { kind }),
        KubeDataApplied::Unknown => return Ok(RepoCredsAddExecuted::Unknown),
    }

    let cr = build_source_credential_cr(
        &payload.name,
        &payload.git_prefix,
        payload.registry_host.as_deref(),
        &material_name,
        &payload.username,
        &payload.auth_type,
    );
    match writes.apply_manifest(&cr, cancel)? {
        KubeDataApplied::Applied => Ok(RepoCredsAddExecuted::Added {
            name: payload.name,
            git_prefix: payload.git_prefix,
            registry_host: payload.registry_host,
        }),
        KubeDataApplied::Refused { kind } => Ok(RepoCredsAddExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(RepoCredsAddExecuted::Unknown),
    }
}

pub fn rotate_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: RepoCredsRotateRequest,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsRotatePrepared> {
    cancel.check()?;
    let name = req.name.trim().to_string();
    let Some(cred) = kube.get(
        &KubeGet {
            resource: "sourcecredential",
            name: Some(&name),
            scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
        },
        cancel,
    )?
    else {
        return Ok(RepoCredsRotatePrepared::Refused {
            why: NoRepoCredsRotate::Missing { name },
        });
    };

    let username = annotation(&cred, GIT_USERNAME_ANNOTATION).unwrap_or_else(|| "git".to_string());
    let auth_raw = annotation(&cred, AUTH_TYPE_ANNOTATION).unwrap_or_else(|| "pat".to_string());
    let auth_kind = match parse_auth_kind(&auth_raw) {
        Ok(k) => k,
        Err(message) => {
            return Ok(RepoCredsRotatePrepared::Refused {
                why: NoRepoCredsRotate::UnsupportedAuthType {
                    auth_type: auth_raw,
                    message,
                },
            });
        }
    };
    if let Err((empty, message)) =
        validate_token(req.token.expose(), auth_kind, req.skip_validation)
    {
        return Ok(RepoCredsRotatePrepared::Refused {
            why: if empty {
                NoRepoCredsRotate::EmptyToken
            } else {
                NoRepoCredsRotate::InvalidTokenFormat { message }
            },
        });
    }

    let material_name = material_secret_name(&name);
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Rotate source credential · {name}"),
        changes: vec![PlannedChange {
            kind: "SealedSecret".to_string(),
            object: format!("{SOURCECRED_NAMESPACE}/{material_name}"),
            action: ChangeAction::Replace,
            detail: Some(format!(
                "Re-seals material in place for user '{username}'; operator re-derives derived secrets on next reconcile"
            )),
        }],
        payload: RepoCredsRotatePayload {
            target,
            name,
            username,
            token: req.token,
        },
    });
    Ok(RepoCredsRotatePrepared::Ready { plan })
}

pub fn rotate_execute_with(
    access: &ClusterAccess,
    plan: Plan<RepoCredsRotatePayload>,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsRotateExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(RepoCredsRotateExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }

    if access
        .kube()
        .get(
            &KubeGet {
                resource: "sourcecredential",
                name: Some(&payload.name),
                scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
            },
            cancel,
        )?
        .is_none()
    {
        return Ok(RepoCredsRotateExecuted::Missing { name: payload.name });
    }

    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");

    let pem = match writes.get_raw_text(&controller_cert_raw_path(), cancel)? {
        Ok(p) => p,
        Err((kind, _)) => return Ok(RepoCredsRotateExecuted::CertUnavailable { kind }),
    };
    let Ok(pub_key) = public_key_from_cert_pem(&pem) else {
        return Ok(RepoCredsRotateExecuted::InvalidControllerCert);
    };

    let material_name = material_secret_name(&payload.name);
    let mut data: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    data.insert("username".to_string(), payload.username.as_bytes().to_vec());
    data.insert(
        "password".to_string(),
        payload.token.expose().as_bytes().to_vec(),
    );
    let sealed_res = build_sealed_secret(
        &pub_key,
        SOURCECRED_NAMESPACE,
        &material_name,
        &data,
        "Opaque",
    );
    for v in data.values_mut() {
        v.zeroize();
    }
    let sealed = sealed_res
        .map_err(|e| CoreError::from(cli_core::CliError::Other(format!("seal secret: {e}"))))?;

    match writes.apply_manifest(&sealed, cancel)? {
        KubeDataApplied::Applied => Ok(RepoCredsRotateExecuted::Rotated { name: payload.name }),
        KubeDataApplied::Refused { kind } => Ok(RepoCredsRotateExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(RepoCredsRotateExecuted::Unknown),
    }
}

pub fn remove_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    name: &str,
    force: bool,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsRemovePrepared> {
    cancel.check()?;
    let name = name.trim().to_string();
    let Some(cred) = kube.get(
        &KubeGet {
            resource: "sourcecredential",
            name: Some(&name),
            scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
        },
        cancel,
    )?
    else {
        return Ok(RepoCredsRemovePrepared::Refused {
            why: NoRepoCredsRemove::Missing { name },
        });
    };

    if !force {
        let prefixes = repo_prefixes_of(&cred);
        let dependent_apps = find_dependent_argo_apps(kube, &prefixes, cancel)?;
        if !dependent_apps.is_empty() {
            return Ok(RepoCredsRemovePrepared::Refused {
                why: NoRepoCredsRemove::InUse {
                    name,
                    dependent_apps,
                },
            });
        }
    }

    let Some(uid) = text(&cred, "/metadata/uid") else {
        return Ok(RepoCredsRemovePrepared::Refused {
            why: NoRepoCredsRemove::UnholdableIdentity { name },
        });
    };
    let Some(resource_version) = text(&cred, "/metadata/resourceVersion") else {
        return Ok(RepoCredsRemovePrepared::Refused {
            why: NoRepoCredsRemove::UnholdableIdentity { name },
        });
    };

    let material_name = material_secret_name(&name);
    let plan = Box::new(Plan {
        class: PlanClass::Destructive,
        title: format!("Remove source credential · {name}"),
        changes: vec![
            PlannedChange {
                kind: "SourceCredential".to_string(),
                object: format!("{SOURCECRED_NAMESPACE}/{name}"),
                action: ChangeAction::Delete,
                detail: Some(
                    "Deletes credential registration (UID/resourceVersion guarded)".into(),
                ),
            },
            PlannedChange {
                kind: "SealedSecret".to_string(),
                object: format!("{SOURCECRED_NAMESPACE}/{material_name}"),
                action: ChangeAction::Delete,
                detail: Some("Deletes sealed material (--ignore-not-found)".into()),
            },
        ],
        payload: RepoCredsRemovePayload {
            target,
            name,
            uid,
            resource_version,
        },
    });
    Ok(RepoCredsRemovePrepared::Ready { plan })
}

pub fn remove_execute_with(
    access: &ClusterAccess,
    plan: Plan<RepoCredsRemovePayload>,
    cancel: &CancellationToken,
) -> CoreResult<RepoCredsRemoveExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(RepoCredsRemoveExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");

    match writes.delete_conditional(
        DATA_GROUP_VERSION,
        "sourcecredentials",
        SOURCECRED_NAMESPACE,
        &payload.name,
        &payload.uid,
        &payload.resource_version,
        cancel,
    )? {
        KubeDeleted::Deleted => {}
        KubeDeleted::AlreadyGone => {
            return Ok(RepoCredsRemoveExecuted::AlreadyGone { name: payload.name });
        }
        KubeDeleted::Conflict => {
            return Ok(RepoCredsRemoveExecuted::Conflict { name: payload.name });
        }
        KubeDeleted::Refused { kind } => {
            return Ok(RepoCredsRemoveExecuted::Refused { kind });
        }
        KubeDeleted::Unknown => return Ok(RepoCredsRemoveExecuted::Unknown),
    }

    let material_name = material_secret_name(&payload.name);
    match writes.delete_ignore_missing(
        "sealedsecret",
        SOURCECRED_NAMESPACE,
        &material_name,
        cancel,
    )? {
        KubeDataDeleteOutcome::Deleted | KubeDataDeleteOutcome::AlreadyGone => {
            Ok(RepoCredsRemoveExecuted::Removed { name: payload.name })
        }
        KubeDataDeleteOutcome::Refused { kind } => Ok(RepoCredsRemoveExecuted::Refused { kind }),
        KubeDataDeleteOutcome::Unknown => Ok(RepoCredsRemoveExecuted::Unknown),
    }
}

impl ClusterAccess {
    pub fn data_repo_creds_list(
        &self,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<SourceCredentialRow>> {
        list_with(self.kube(), cancel)
    }

    pub fn data_repo_creds_show(
        &self,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<NamedSourceCredential> {
        show_with(self.kube(), name, cancel)
    }

    pub fn data_repo_creds_add_prepare(
        &self,
        req: RepoCredsAddRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsAddPrepared> {
        add_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn data_repo_creds_add_execute(
        &self,
        plan: Plan<RepoCredsAddPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsAddExecuted> {
        add_execute_with(self, plan, cancel)
    }

    pub fn data_repo_creds_rotate_prepare(
        &self,
        req: RepoCredsRotateRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsRotatePrepared> {
        rotate_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn data_repo_creds_rotate_execute(
        &self,
        plan: Plan<RepoCredsRotatePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsRotateExecuted> {
        rotate_execute_with(self, plan, cancel)
    }

    pub fn data_repo_creds_remove_prepare(
        &self,
        name: &str,
        force: bool,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsRemovePrepared> {
        remove_prepare_with(self.kube(), self.target().clone(), name, force, cancel)
    }

    pub fn data_repo_creds_remove_execute(
        &self,
        plan: Plan<RepoCredsRemovePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RepoCredsRemoveExecuted> {
        remove_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::test_target;
    use crate::kube::{FakeKube, FakeReply};
    use zeroize::Zeroizing;

    #[test]
    fn infers_lowercase_ghcr_for_github_orgs_and_none_for_other_hosts() {
        let gh = normalize_git_prefix("https://github.com/AcmeOrg");
        assert_eq!(gh, "github.com/AcmeOrg/");
        assert_eq!(
            infer_registry_host(&gh),
            Some("ghcr.io/acmeorg/".to_string())
        );

        let gl = normalize_git_prefix("https://gitlab.com/team/sub/");
        assert_eq!(gl, "gitlab.com/team/sub/");
        assert_eq!(infer_registry_host(&gl), None);
    }

    #[test]
    fn add_prepare_validates_token_and_never_leaks_plaintext_in_plan() {
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "sourcecredential",
                name: Some("gh-main"),
                scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): sourcecredentials.apprafter.io \"gh-main\" not found\n"
                    .into(),
            },
        );
        let cancel = CancellationToken::new();
        let (_dir, target) = test_target("prod-eu");

        let bad_short = add_prepare_with(
            &kube,
            target.clone(),
            RepoCredsAddRequest {
                name: "gh-main".to_string(),
                url_prefix: "https://github.com/acme".to_string(),
                auth_type: "pat".to_string(),
                username: "git".to_string(),
                token: SecretString::from(Zeroizing::new("ghp_short".to_string())),
                skip_validation: false,
            },
            &cancel,
        )
        .unwrap();
        assert!(matches!(
            bad_short,
            RepoCredsAddPrepared::Refused {
                why: NoRepoCredsAdd::InvalidTokenFormat { .. }
            }
        ));

        let sentinel = format!("ghp_{}", "a1b2c3".repeat(6));
        assert_eq!(sentinel.len(), 40);
        let ok = add_prepare_with(
            &kube,
            target,
            RepoCredsAddRequest {
                name: "gh-main".to_string(),
                url_prefix: "https://github.com/Acme".to_string(),
                auth_type: "pat".to_string(),
                username: "octocat".to_string(),
                token: SecretString::from(Zeroizing::new(sentinel.clone())),
                skip_validation: false,
            },
            &cancel,
        )
        .unwrap();

        match ok {
            RepoCredsAddPrepared::Ready {
                git_prefix,
                inferred_registry_host,
                plan,
            } => {
                assert_eq!(git_prefix, "github.com/Acme/");
                assert_eq!(inferred_registry_host, Some("ghcr.io/acme/".to_string()));
                assert_eq!(plan.class, PlanClass::Bounded);
                let plan_text = format!("{} {:?}", plan.title, plan.changes);
                assert!(
                    !plan_text.contains(&sentinel),
                    "token leaked into plan review!"
                );
            }
            RepoCredsAddPrepared::Refused { why } => panic!("unexpected refusal: {why:?}"),
        }
    }

    #[test]
    fn remove_prepare_blocks_on_dependent_argo_apps_unless_forced() {
        let cred = json!({
            "metadata": {
                "name": "gh-main",
                "namespace": "apprafter-system",
                "uid": "uid-1",
                "resourceVersion": "42",
                "annotations": {
                    "apprafter.io/git-username": "git",
                    "apprafter.io/auth-type": "pat"
                }
            },
            "spec": {
                "git": {
                    "backend": { "sealedSecretRef": { "name": "srccred-gh-main-material" } },
                    "repoPrefixes": ["github.com/acme/"]
                },
                "registry": {
                    "backend": { "sealedSecretRef": { "name": "srccred-gh-main-material" } },
                    "hosts": ["ghcr.io/acme/"]
                }
            }
        });
        let argo_apps = json!({
            "items": [{
                "metadata": { "name": "shop-prod", "namespace": "argocd" },
                "spec": { "source": { "repoURL": "https://github.com/acme/shop" } }
            }]
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "sourcecredential",
                    name: Some("gh-main"),
                    scope: KubeScope::Namespace(SOURCECRED_NAMESPACE),
                },
                FakeReply::Out(cred.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "application.argoproj.io",
                    name: None,
                    scope: KubeScope::Namespace("argocd"),
                },
                FakeReply::Out(argo_apps.to_string()),
            );
        let cancel = CancellationToken::new();
        let (_dir, target) = test_target("prod-eu");

        let blocked =
            remove_prepare_with(&kube, target.clone(), "gh-main", false, &cancel).unwrap();
        match blocked {
            RepoCredsRemovePrepared::Refused {
                why:
                    NoRepoCredsRemove::InUse {
                        name,
                        dependent_apps,
                    },
            } => {
                assert_eq!(name, "gh-main");
                assert_eq!(dependent_apps, vec!["shop-prod".to_string()]);
            }
            other => panic!("expected InUse refusal, got {other:?}"),
        }

        let forced = remove_prepare_with(&kube, target, "gh-main", true, &cancel).unwrap();
        match forced {
            RepoCredsRemovePrepared::Ready { plan } => {
                assert_eq!(plan.class, PlanClass::Destructive);
                assert_eq!(plan.payload.uid, "uid-1");
                assert_eq!(plan.payload.resource_version, "42");
            }
            other => panic!("expected Ready with force=true, got {other:?}"),
        }
    }
}
