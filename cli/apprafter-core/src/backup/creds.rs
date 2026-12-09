// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Secret-safe credential resolution and repository URL helpers for backups.
//!
//! Credentials (`RESTIC_PASSWORD`, `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY`,
//! `S3_REGION`) are wrapped in [`SecretString`] with custom redacted `Debug`
//! implementations and never serialized or included in plans/logs.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use super::APPRAFTER_SYSTEM_NAMESPACE;
use crate::cancel::CancellationToken;
use crate::context::{Context, SecretString};
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeGet, KubeScope};

pub const REQUIRED_S3_CRED_KEYS: &[&str] = &[
    "S3_ACCESS_KEY_ID",
    "S3_SECRET_ACCESS_KEY",
    "RESTIC_PASSWORD",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupRepoSource {
    Cluster,
    Local,
    Custom { repo: String },
}

/// Zeroized credential inputs supplied natively from CLI or Tauri IPC.
#[derive(Clone, Default)]
pub struct BackupCredentials {
    pub passphrase: Option<SecretString>,
    pub s3_access_key_id: Option<SecretString>,
    pub s3_secret_access_key: Option<SecretString>,
    pub s3_region: Option<SecretString>,
    pub credential_file: Option<PathBuf>,
}

impl fmt::Debug for BackupCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupCredentials")
            .field("passphrase", &self.passphrase.as_ref().map(|_| "[REDACTED]"))
            .field(
                "s3_access_key_id",
                &self.s3_access_key_id.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "s3_secret_access_key",
                &self.s3_secret_access_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("s3_region", &self.s3_region.as_ref().map(|_| "[REDACTED]"))
            .field("credential_file", &self.credential_file)
            .finish()
    }
}

impl BackupCredentials {
    pub fn is_empty_inline(&self) -> bool {
        self.passphrase.is_none()
            && self.s3_access_key_id.is_none()
            && self.s3_secret_access_key.is_none()
            && self.s3_region.is_none()
    }

    pub fn has_s3_pair(&self) -> bool {
        self.s3_access_key_id
            .as_ref()
            .is_some_and(|v| !v.expose().trim().is_empty())
            && self
                .s3_secret_access_key
                .as_ref()
                .is_some_and(|v| !v.expose().trim().is_empty())
    }
}

/// Canonical `S3_*` secret map wrapped in [`SecretString`].
#[derive(Clone, PartialEq, Eq)]
pub struct CanonicalCreds {
    pub map: BTreeMap<String, SecretString>,
}

impl fmt::Debug for CanonicalCreds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.map.keys().map(String::as_str).collect();
        f.debug_struct("CanonicalCreds")
            .field("keys", &keys)
            .finish()
    }
}

impl CanonicalCreds {
    pub fn passphrase(&self) -> Option<&SecretString> {
        self.map.get("RESTIC_PASSWORD")
    }

    pub fn restic_env(&self) -> BTreeMap<String, SecretString> {
        to_restic_env(&self.map)
    }

    pub fn raw_bytes_map(&self) -> BTreeMap<String, Vec<u8>> {
        self.map
            .iter()
            .map(|(k, v)| (k.clone(), v.expose().as_bytes().to_vec()))
            .collect()
    }
}

/// Parse KEY=VALUE lines (skipping blanks and `#` comments).
pub fn parse_credential_dotenv(contents: &str) -> BTreeMap<String, SecretString> {
    let mut map = BTreeMap::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(eq_pos) = trimmed.find('=') {
            let key = trimmed[..eq_pos].trim().to_string();
            let value = trimmed[eq_pos + 1..].trim().to_string();
            if !key.is_empty() {
                map.insert(key, SecretString::new(value));
            }
        }
    }
    map
}

/// Normalize `AWS_*` aliases to canonical `S3_*` keys (explicit `S3_*` wins)
/// and strip trailing `\n`.
pub fn normalize_s3_creds(raw: BTreeMap<String, SecretString>) -> BTreeMap<String, SecretString> {
    let mut out: BTreeMap<String, SecretString> = BTreeMap::new();
    for (k, v) in &raw {
        let canonical = match k.as_str() {
            "AWS_ACCESS_KEY_ID" => "S3_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY" => "S3_SECRET_ACCESS_KEY",
            "AWS_DEFAULT_REGION" => "S3_REGION",
            _ => k.as_str(),
        };
        let cleaned = v.expose().trim_end_matches(['\r', '\n']).to_string();
        out.insert(canonical.to_string(), SecretString::new(cleaned));
    }
    for (k, v) in &raw {
        if matches!(
            k.as_str(),
            "S3_ACCESS_KEY_ID" | "S3_SECRET_ACCESS_KEY" | "S3_REGION" | "RESTIC_PASSWORD"
        ) {
            let cleaned = v.expose().trim_end_matches(['\r', '\n']).to_string();
            out.insert(k.clone(), SecretString::new(cleaned));
        }
    }
    out
}

/// Validate that all required S3 backup credential keys are present and non-empty.
pub fn validate_required_s3_creds(creds: &BTreeMap<String, SecretString>) -> Result<(), String> {
    let missing: Vec<&str> = REQUIRED_S3_CRED_KEYS
        .iter()
        .copied()
        .filter(|k| {
            creds
                .get(*k)
                .is_none_or(|v| v.expose().trim().is_empty())
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "backup credential is missing required key(s): {}",
        missing.join(", ")
    ))
}

/// Translate canonical `S3_*` keys into the `AWS_*` env vars restic expects
/// (preserving `RESTIC_PASSWORD`).
pub fn to_restic_env(creds: &BTreeMap<String, SecretString>) -> BTreeMap<String, SecretString> {
    let mut env = BTreeMap::new();
    for (k, v) in creds {
        let out_key = match k.as_str() {
            "S3_ACCESS_KEY_ID" => "AWS_ACCESS_KEY_ID",
            "S3_SECRET_ACCESS_KEY" => "AWS_SECRET_ACCESS_KEY",
            "S3_REGION" => "AWS_DEFAULT_REGION",
            other => other,
        };
        env.insert(out_key.to_string(), v.clone());
    }
    env
}

/// Construct a canonical restic repository URL from bucket + optional endpoint/prefix.
pub fn construct_repo_url(
    bucket: &str,
    endpoint: Option<&str>,
    prefix: Option<&str>,
) -> Result<String, String> {
    const SCHEMES: &[&str] = &[
        "s3:", "b2:", "gs:", "azure:", "swift:", "sftp:", "rest:", "rclone:",
    ];
    let bucket = bucket.trim();
    if bucket.is_empty() {
        return Err("bucket or repository URL cannot be empty".to_string());
    }
    let endpoint = endpoint.map(str::trim).filter(|s| !s.is_empty());
    let prefix = prefix.map(str::trim).filter(|s| !s.is_empty());

    let is_full_url = SCHEMES.iter().any(|s| bucket.starts_with(s))
        || bucket.starts_with('/')
        || bucket.starts_with("./");
    if is_full_url {
        if endpoint.is_some() || prefix.is_some() {
            return Err(
                "pass either a full repository URL in bucket or a bare bucket name with endpoint, not both"
                    .to_string(),
            );
        }
        return Ok(bucket.to_string());
    }

    let raw_endpoint = endpoint.ok_or_else(|| {
        format!(
            "bare bucket name '{bucket}' needs an S3 endpoint host (e.g. nbg1.your-objectstorage.com)"
        )
    })?;
    let (scheme, host_rest) = if let Some(rest) = raw_endpoint.strip_prefix("http://") {
        ("http", rest)
    } else if let Some(rest) = raw_endpoint.strip_prefix("https://") {
        ("https", rest)
    } else {
        ("https", raw_endpoint)
    };
    let host = host_rest.trim_end_matches('/');
    let mut url = format!("s3:{scheme}://{host}/{bucket}");
    if let Some(p) = prefix {
        let trimmed = p.trim_matches('/');
        if !trimmed.is_empty() {
            url.push('/');
            url.push_str(trimmed);
        }
    }
    Ok(url)
}

/// Default local repository directory under the target store root (`<store>/backups/<target>`).
pub fn default_local_repo_path(ctx: &Context, target_name: &str) -> PathBuf {
    ctx.store().root().join("backups").join(target_name)
}

pub(crate) fn read_dotenv_credentials(path: &Path) -> CoreResult<CanonicalCreds> {
    let contents = std::fs::read_to_string(path).map_err(|e| {
        CoreError::from(cli_core::CliError::Other(format!(
            "read credential file {}: {e}",
            path.display()
        )))
    })?;
    let canonical = normalize_s3_creds(parse_credential_dotenv(&contents));
    validate_required_s3_creds(&canonical)
        .map_err(|msg| CoreError::from(cli_core::CliError::Other(msg)))?;
    Ok(CanonicalCreds { map: canonical })
}

pub(crate) fn read_cluster_backup_secret(
    kube: &dyn Kube,
    secret_name: &str,
    cancel: &CancellationToken,
) -> CoreResult<CanonicalCreds> {
    let Some(secret) = kube.get(
        &KubeGet {
            resource: "secret",
            name: Some(secret_name),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?
    else {
        return Err(CoreError::from(cli_core::CliError::Other(format!(
            "credential Secret '{secret_name}' not found in {APPRAFTER_SYSTEM_NAMESPACE}"
        ))));
    };
    let data = secret
        .pointer("/data")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            CoreError::from(cli_core::CliError::Other(format!(
                "credential Secret '{secret_name}' in {APPRAFTER_SYSTEM_NAMESPACE} has no data keys"
            )))
        })?;
    let mut decoded = BTreeMap::new();
    for (k, val) in data {
        let Some(b64) = val.as_str() else {
            continue;
        };
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
            if let Ok(s) = String::from_utf8(bytes) {
                decoded.insert(k.clone(), SecretString::new(s));
            }
        }
    }
    let canonical = normalize_s3_creds(decoded);
    validate_required_s3_creds(&canonical)
        .map_err(|msg| CoreError::from(cli_core::CliError::Other(msg)))?;
    Ok(CanonicalCreds { map: canonical })
}

pub(crate) fn canonical_from_inline(creds: &BackupCredentials) -> Result<CanonicalCreds, String> {
    let mut raw = BTreeMap::new();
    if let Some(id) = &creds.s3_access_key_id {
        raw.insert("S3_ACCESS_KEY_ID".to_string(), id.clone());
    }
    if let Some(secret) = &creds.s3_secret_access_key {
        raw.insert("S3_SECRET_ACCESS_KEY".to_string(), secret.clone());
    }
    if let Some(region) = &creds.s3_region {
        if !region.expose().trim().is_empty() {
            raw.insert("S3_REGION".to_string(), region.clone());
        }
    }
    if let Some(pass) = &creds.passphrase {
        raw.insert("RESTIC_PASSWORD".to_string(), pass.clone());
    }
    let canonical = normalize_s3_creds(raw);
    validate_required_s3_creds(&canonical)?;
    Ok(CanonicalCreds { map: canonical })
}

/// Resolve S3/restic credentials from inline input, credential file, or cluster Secret.
pub(crate) fn resolve_offsite_creds(
    input: Option<&BackupCredentials>,
    kube: Option<&dyn Kube>,
    spec_backup: Option<&serde_json::Value>,
    cancel: &CancellationToken,
) -> CoreResult<CanonicalCreds> {
    if let Some(c) = input {
        if let Some(path) = &c.credential_file {
            return read_dotenv_credentials(path);
        }
        if c.has_s3_pair() || c.passphrase.is_some() {
            return canonical_from_inline(c)
                .map_err(|msg| CoreError::from(cli_core::CliError::Other(msg)));
        }
    }
    if let Some(k) = kube {
        let secret_name = spec_backup
            .and_then(|s| s.pointer("/credentialRef/name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("apprafter-backup-s3");
        return read_cluster_backup_secret(k, secret_name, cancel);
    }
    Err(CoreError::from(cli_core::CliError::Other(
        "no backup credentials supplied and no cluster reachable to read them from".to_string(),
    )))
}

/// Resolve credentials for local or explicit repo (passphrase only required unless S3 creds supplied).
pub(crate) fn resolve_passphrase_only_or_s3(
    input: Option<&BackupCredentials>,
    kube: Option<&dyn Kube>,
    spec_backup: Option<&serde_json::Value>,
    cancel: &CancellationToken,
) -> CoreResult<CanonicalCreds> {
    if let Some(c) = input {
        if let Some(path) = &c.credential_file {
            return read_dotenv_credentials(path);
        }
        if c.has_s3_pair() {
            return canonical_from_inline(c)
                .map_err(|msg| CoreError::from(cli_core::CliError::Other(msg)));
        }
        if let Some(pass) = &c.passphrase {
            if !pass.expose().trim().is_empty() {
                let mut map = BTreeMap::new();
                map.insert("RESTIC_PASSWORD".to_string(), pass.clone());
                return Ok(CanonicalCreds { map });
            }
        }
    }
    if let Some(k) = kube {
        if let Some(spec) = spec_backup {
            let secret_name = spec
                .pointer("/credentialRef/name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("apprafter-backup-s3");
            return read_cluster_backup_secret(k, secret_name, cancel);
        }
    }
    Err(CoreError::from(cli_core::CliError::Other(
        "restic passphrase is required".to_string(),
    )))
}
