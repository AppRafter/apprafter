// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Scheduled backup configuration and triggering: `backup enable`,
//! `backup disable`, `backup set`, and `backup run`.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use cli_core::CliError;
use cli_providers::k8s::sealing::{
    build_sealed_secret, controller_cert_raw_path, public_key_from_cert_pem,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::creds::{
    canonical_from_inline, construct_repo_url, read_cluster_backup_secret, read_dotenv_credentials,
    BackupCredentials, CanonicalCreds,
};
use super::runner::CoreResticRunner;
use super::status::{
    classify_runner_job, describe_cron_daily, describe_cron_weekly, is_job_running,
    spec_backup_from_cluster,
};
use super::{access_context, APPRAFTER_SYSTEM_NAMESPACE, BACKUP_CRONJOB_NAME, PLATFORMSTACK_NAME};
use crate::apps::is_dns_label;
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::kube::{KubeCreated, KubeErrorKind, KubeGet, KubeList, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target_ref::TargetRef;

pub const DEFAULT_BACKUP_CREDENTIAL_NAME: &str = "apprafter-backup-s3";
pub const DEFAULT_BACKUP_JOB_TIMEOUT_MINUTES: u64 = 60;
const DEFAULT_KEEP_DAILY: u32 = 7;
const DEFAULT_KEEP_WEEKLY: u32 = 4;
const DEFAULT_KEEP_MONTHLY: u32 = 6;
const DEFAULT_ENFORCE: &str = "check";
const DEFAULT_STAGING_MODE: &str = "monolithic";
const MIN_JOB_DEADLINE_SECONDS: u64 = 600;
const CRONJOB_SYNC_WAIT_SECS: u64 = 30;
const JOB_POLL_INTERVAL: Duration = Duration::from_secs(2);

pub const BACKUP_SET_KEYS: &[&str] = &[
    "enabled",
    "at",
    "check",
    "cluster-name",
    "check-depth",
    "timezone",
    "keep-daily",
    "keep-weekly",
    "keep-monthly",
    "enforce",
    "staging-mode",
    "staging-size-limit",
    "failure-webhook",
    "deadline",
    "check-deadline",
];

// ---------------------------------------------------------------------------
// Schedule & field validation helpers (pure)
// ---------------------------------------------------------------------------

pub fn parse_at(raw: &str) -> Result<(u32, u32), String> {
    let bad = || {
        format!("invalid time '{raw}': expected 24-hour HH:MM between 00:00 and 23:59, e.g. 03:00")
    };
    let (h, m) = raw.split_once(':').ok_or_else(bad)?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return Err(bad());
    }
    if !h.bytes().all(|b| b.is_ascii_digit()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let h: u32 = h.parse().map_err(|_| bad())?;
    let m: u32 = m.parse().map_err(|_| bad())?;
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok((h, m))
}

pub fn compose_daily(h: u32, m: u32) -> String {
    format!("{m} {h} * * *")
}

pub fn compose_weekly_sunday(h: u32, m: u32) -> String {
    format!("{m} {h} * * 0")
}

pub fn derive_check_time(h: u32, m: u32) -> (u32, u32) {
    ((h + 3) % 24, m)
}

pub fn validate_timezone(zone: &str) -> Result<(), String> {
    let z = zone.trim();
    if z.is_empty() || z.len() > 64 {
        return Err(format!(
            "invalid timezone '{zone}': expected an IANA name like Europe/Berlin or UTC"
        ));
    }
    let ok_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+');
    if !z.chars().all(ok_char) || z.starts_with('/') || z.ends_with('/') {
        return Err(format!(
            "invalid timezone '{zone}': expected an IANA name like Europe/Berlin or UTC"
        ));
    }
    const SINGLE_WORD: &[&str] = &["UTC", "GMT", "UCT", "Zulu", "Universal", "Greenwich"];
    if !z.contains('/') && !SINGLE_WORD.contains(&z) {
        return Err(format!(
            "invalid timezone '{zone}': expected an IANA name like Europe/Berlin or UTC"
        ));
    }
    backup_core::prune::Tz::get(z).map_err(|_| {
        format!("unknown IANA timezone '{zone}': expected a zone like Europe/Berlin or UTC")
    })?;
    Ok(())
}

pub fn resolve_cluster_name(explicit: Option<&str>, target_name: &str) -> Result<String, String> {
    let name = explicit.unwrap_or(target_name).trim().to_string();
    if name.is_empty() {
        return Err("cluster name cannot be empty".to_string());
    }
    if name.chars().any(|c| c.is_whitespace() || c == ',') {
        return Err(format!(
            "cluster name '{name}' cannot contain whitespace or commas"
        ));
    }
    Ok(name)
}

pub fn is_read_data_subset(raw: &str) -> bool {
    if raw.is_empty() || raw.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(pct) = raw.strip_suffix('%') {
        return pct.parse::<f64>().is_ok_and(|v| v > 0.0 && v <= 100.0);
    }
    if let Some((a, b)) = raw.split_once('/') {
        return a
            .parse::<u64>()
            .ok()
            .zip(b.parse::<u64>().ok())
            .is_some_and(|(n, d)| d > 0 && n > 0 && n <= d);
    }
    let trimmed = raw.trim_end_matches(|c: char| {
        matches!(c, 'B' | 'K' | 'M' | 'G' | 'T' | 'k' | 'm' | 'g' | 't')
    });
    !trimmed.is_empty() && trimmed.parse::<u64>().is_ok_and(|v| v > 0)
}

/// Minimum allowed `spec.backup.stagingSizeLimit` (64 MiB).
pub const MIN_STAGING_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

/// Validate a Kubernetes storage/memory quantity for `spec.backup.stagingSizeLimit`
/// (e.g. `10Gi`, `20Gi`, `512Mi`, `1.5Gi`, `20G`). Rejects bare numbers, non-k8s
/// units (`20GB`), signs, whitespace, and values below 64Mi.
pub fn parse_staging_size_limit(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    let bad = |why: &str| {
        format!(
            "invalid staging-size-limit '{value}': {why}. Expected a Kubernetes size like `10Gi`, \
             `20Gi`, or `512Mi` (minimum `64Mi`)."
        )
    };
    if trimmed.is_empty() {
        return Err(bad("value cannot be empty"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(bad("whitespace is not allowed"));
    }
    if trimmed.starts_with('+') || trimmed.starts_with('-') {
        return Err(bad("sign prefix is not allowed"));
    }
    let idx = trimmed
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(trimmed.len());
    let unit = &trimmed[idx..];
    if !matches!(
        unit,
        "Ki" | "Mi" | "Gi" | "Ti" | "Pi" | "k" | "M" | "G" | "T" | "P"
    ) {
        return Err(bad(
            "expected a Kubernetes unit suffix (Ki, Mi, Gi, Ti, Pi, k, M, G, T, P)",
        ));
    }
    let bytes =
        cli_core::quantity::parse_bytes(trimmed).ok_or_else(|| bad("could not parse quantity"))?;
    if bytes < MIN_STAGING_SIZE_LIMIT_BYTES {
        return Err(bad("must be at least 64Mi"));
    }
    Ok(trimmed.to_string())
}

pub fn parse_job_deadline(key: &str, value: &str) -> Result<u64, String> {
    let trimmed = value.trim();
    let secs = if let Some(h) = trimmed.strip_suffix('h') {
        h.parse::<u64>()
            .map_err(|_| format!("{key}: invalid duration '{value}'"))?
            .saturating_mul(3600)
    } else if let Some(m) = trimmed.strip_suffix('m') {
        m.parse::<u64>()
            .map_err(|_| format!("{key}: invalid duration '{value}'"))?
            .saturating_mul(60)
    } else if let Some(s) = trimmed.strip_suffix('s') {
        s.parse::<u64>()
            .map_err(|_| format!("{key}: invalid duration '{value}'"))?
    } else {
        trimmed.parse::<u64>().map_err(|_| {
            format!("{key}: expected seconds or duration like 3600, 30m, 6h — got '{value}'")
        })?
    };
    if secs < MIN_JOB_DEADLINE_SECONDS {
        return Err(format!(
            "{key} must be at least {MIN_JOB_DEADLINE_SECONDS}s (10m) — got {secs}s"
        ));
    }
    Ok(secs)
}

pub fn backup_set_patch(key: &str, value: &str) -> Result<Value, String> {
    let k = key.trim();
    let v = value.trim();
    let mut field = serde_json::Map::new();
    match k {
        "enabled" => {
            let on = match v {
                "true" | "on" | "yes" => true,
                "false" | "off" | "no" => false,
                _ => return Err(format!("enabled takes `true` or `false` — got `{v}`")),
            };
            field.insert("enabled".into(), Value::Bool(on));
        }
        "at" => {
            let (h, m) = parse_at(v)?;
            field.insert("schedule".into(), Value::String(compose_daily(h, m)));
        }
        "check" => {
            if v.eq_ignore_ascii_case("off") {
                field.insert("checkSchedule".into(), Value::String(String::new()));
            } else {
                let (h, m) = parse_at(v)?;
                field.insert(
                    "checkSchedule".into(),
                    Value::String(compose_weekly_sunday(h, m)),
                );
            }
        }
        "check-depth" => {
            let (full, subset) = match v {
                "structure" | "off" | "none" => (false, String::new()),
                "full" | "all" => (true, String::new()),
                sub if is_read_data_subset(sub) => (false, sub.to_string()),
                _ => {
                    return Err(format!(
                        "check-depth takes `structure`, `full`, or a subset (`10%`, `1/12`, `500M`) — got `{v}`"
                    ));
                }
            };
            field.insert("checkReadData".into(), Value::Bool(full));
            field.insert("checkReadDataSubset".into(), Value::String(subset));
        }
        "cluster-name" => {
            field.insert(
                "clusterName".into(),
                Value::String(resolve_cluster_name(Some(v), v)?),
            );
        }
        "timezone" => {
            validate_timezone(v)?;
            field.insert("timeZone".into(), Value::String(v.to_string()));
        }
        "keep-daily" | "keep-weekly" | "keep-monthly" => {
            let n: u32 = v
                .parse()
                .map_err(|_| format!("{k} takes a positive whole number — got `{v}`"))?;
            if n == 0 {
                return Err(format!("{k} must be greater than 0"));
            }
            let cr_key = match k {
                "keep-daily" => "keepDaily",
                "keep-weekly" => "keepWeekly",
                _ => "keepMonthly",
            };
            let mut retention = serde_json::Map::new();
            retention.insert(cr_key.into(), Value::from(n));
            field.insert("retention".into(), Value::Object(retention));
        }
        "enforce" => {
            if !matches!(v, "check" | "cluster" | "operator") {
                return Err(format!(
                    "enforce takes `check`, `cluster` or `operator` — got `{v}`"
                ));
            }
            let mut retention = serde_json::Map::new();
            retention.insert("enforce".into(), Value::String(v.to_string()));
            field.insert("retention".into(), Value::Object(retention));
        }
        "staging-mode" => {
            if !matches!(v, "monolithic" | "sequential") {
                return Err(format!(
                    "staging-mode takes `monolithic` or `sequential` — got `{v}`"
                ));
            }
            field.insert("stagingMode".into(), Value::String(v.to_string()));
        }
        "staging-size-limit" => {
            let limit = parse_staging_size_limit(v)?;
            field.insert("stagingSizeLimit".into(), Value::String(limit));
        }
        "failure-webhook" => {
            field.insert("failureWebhook".into(), Value::String(v.to_string()));
        }
        "deadline" | "check-deadline" => {
            let secs = parse_job_deadline(k, v)?;
            let cr_key = if k == "deadline" {
                "activeDeadlineSeconds"
            } else {
                "checkActiveDeadlineSeconds"
            };
            field.insert(cr_key.into(), Value::from(secs));
        }
        _ => {
            return Err(format!(
                "unknown backup setting `{k}`; supported keys: {}",
                BACKUP_SET_KEYS.join(", ")
            ));
        }
    }
    Ok(json!({ "spec": { "backup": Value::Object(field) } }))
}

// ---------------------------------------------------------------------------
// `backup enable`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupEnableRequest {
    pub bucket: String,
    pub endpoint: Option<String>,
    pub prefix: Option<String>,
    pub credential_name: Option<String>,
    pub cluster_name: Option<String>,
    pub at: Option<String>,
    pub check: Option<String>,
    pub timezone: String,
    pub keep_daily: Option<u32>,
    pub keep_weekly: Option<u32>,
    pub keep_monthly: Option<u32>,
    pub enforce: Option<String>,
    pub staging_mode: Option<String>,
    pub failure_webhook: Option<String>,
    pub i_have_saved_credentials: bool,
    pub run_initial_backup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupEnable {
    DrConfirmationRequired,
    PlatformStackMissing,
    CredentialMissing { detail: String },
    InvalidInput { detail: String },
    RepoUnreachable { detail: String },
}

#[derive(Clone, PartialEq, Eq)]
pub struct BackupEnablePayload {
    pub target: TargetRef,
    pub bucket: String,
    pub credential_secret: String,
    pub seal_creds: Option<CanonicalCreds>,
    pub cluster_name: String,
    pub schedule: String,
    pub check_schedule: String,
    pub time_zone: String,
    pub keep_daily: u32,
    pub keep_weekly: u32,
    pub keep_monthly: u32,
    pub enforce: String,
    pub staging_mode: String,
    pub failure_webhook: Option<String>,
    pub run_initial_backup: bool,
}

impl fmt::Debug for BackupEnablePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupEnablePayload")
            .field("target", &self.target)
            .field("bucket", &self.bucket)
            .field("credential_secret", &self.credential_secret)
            .field(
                "seal_creds",
                &self.seal_creds.as_ref().map(|_| "[REDACTED]"),
            )
            .field("cluster_name", &self.cluster_name)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupEnablePrepared {
    Ready {
        bucket: String,
        credential_secret: String,
        will_seal_secret: bool,
        schedule_human: String,
        check_schedule_human: String,
        plan: Box<Plan<BackupEnablePayload>>,
    },
    Refused {
        why: NoBackupEnable,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupEnableExecuted {
    Enabled {
        bucket: String,
        credential_secret: String,
        sealed_secret: bool,
        initial_job_name: Option<String>,
        initial_backup_note: Option<String>,
    },
    Refused {
        kind: KubeErrorKind,
    },
    CertUnavailable {
        detail: String,
    },
    TimeZonePrunedByCluster {
        expected: String,
        stored: Option<String>,
    },
    Unknown,
}

pub fn enable_prepare(
    access: &ClusterAccess,
    req: &BackupEnableRequest,
    creds: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupEnablePrepared> {
    if !req.i_have_saved_credentials {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::DrConfirmationRequired,
        });
    }

    let bucket =
        match construct_repo_url(&req.bucket, req.endpoint.as_deref(), req.prefix.as_deref()) {
            Ok(b) => b,
            Err(detail) => {
                return Ok(BackupEnablePrepared::Refused {
                    why: NoBackupEnable::InvalidInput { detail },
                });
            }
        };

    if let Err(detail) = validate_timezone(&req.timezone) {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::InvalidInput { detail },
        });
    }

    let (h, m) = match req.at.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match parse_at(raw) {
            Ok(hm) => hm,
            Err(detail) => {
                return Ok(BackupEnablePrepared::Refused {
                    why: NoBackupEnable::InvalidInput { detail },
                });
            }
        },
        None => (3, 0),
    };
    let schedule = compose_daily(h, m);
    let check_schedule = match req
        .check
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(v) if v.eq_ignore_ascii_case("off") => String::new(),
        Some(raw) => match parse_at(raw) {
            Ok((ch, cm)) => compose_weekly_sunday(ch, cm),
            Err(detail) => {
                return Ok(BackupEnablePrepared::Refused {
                    why: NoBackupEnable::InvalidInput { detail },
                });
            }
        },
        None => {
            let (ch, cm) = derive_check_time(h, m);
            compose_weekly_sunday(ch, cm)
        }
    };

    let cluster_name = match resolve_cluster_name(
        req.cluster_name.as_deref().filter(|s| !s.trim().is_empty()),
        access.target().name(),
    ) {
        Ok(n) => n,
        Err(detail) => {
            return Ok(BackupEnablePrepared::Refused {
                why: NoBackupEnable::InvalidInput { detail },
            });
        }
    };

    let enforce = req
        .enforce
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_ENFORCE)
        .to_string();
    if !matches!(enforce.as_str(), "check" | "cluster" | "operator") {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::InvalidInput {
                detail: format!(
                    "invalid enforce '{enforce}': expected check, cluster, or operator"
                ),
            },
        });
    }

    let staging_mode = req
        .staging_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_STAGING_MODE)
        .to_string();
    if !matches!(staging_mode.as_str(), "monolithic" | "sequential") {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::InvalidInput {
                detail: format!(
                    "invalid staging mode '{staging_mode}': expected monolithic or sequential"
                ),
            },
        });
    }

    let keep_daily = req.keep_daily.unwrap_or(DEFAULT_KEEP_DAILY);
    let keep_weekly = req.keep_weekly.unwrap_or(DEFAULT_KEEP_WEEKLY);
    let keep_monthly = req.keep_monthly.unwrap_or(DEFAULT_KEEP_MONTHLY);
    if keep_daily == 0 || keep_weekly == 0 || keep_monthly == 0 {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::InvalidInput {
                detail: "retention counts (keepDaily, keepWeekly, keepMonthly) must be > 0"
                    .to_string(),
            },
        });
    }

    let credential_secret = req
        .credential_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BACKUP_CREDENTIAL_NAME)
        .to_string();
    if !is_dns_label(&credential_secret) {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::InvalidInput {
                detail: format!(
                    "credential secret name '{credential_secret}' must be a valid DNS label"
                ),
            },
        });
    }

    let ps = access.kube().get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    if ps.is_none() {
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::PlatformStackMissing,
        });
    }

    // Resolve credential input: new inline/file credentials (auto-seal) vs existing Secret.
    let (probe_creds, seal_creds) = match creds {
        Some(c) if c.credential_file.is_some() => {
            let path = c.credential_file.as_ref().expect("checked");
            let parsed = read_dotenv_credentials(path)?;
            (parsed.clone(), Some(parsed))
        }
        Some(c) if !c.is_empty_inline() => match canonical_from_inline(c) {
            Ok(parsed) => (parsed.clone(), Some(parsed)),
            Err(detail) => {
                return Ok(BackupEnablePrepared::Refused {
                    why: NoBackupEnable::CredentialMissing { detail },
                });
            }
        },
        _ => {
            if req
                .credential_name
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
            {
                return Ok(BackupEnablePrepared::Refused {
                    why: NoBackupEnable::CredentialMissing {
                        detail: "supply S3 credentials + passphrase to seal a new Secret, or name an existing Secret in apprafter-system"
                            .to_string(),
                    },
                });
            }
            let live = read_cluster_backup_secret(access.kube(), &credential_secret, cancel)?;
            (live, None)
        }
    };

    let pass = probe_creds
        .passphrase()
        .ok_or_else(|| {
            CoreError::from(CliError::Other(
                "RESTIC_PASSWORD is missing after credential normalization".to_string(),
            ))
        })?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, probe_creds.restic_env(), cancel);
    runner.preflight_version()?;
    if let Err(err) = runner.probe_or_init_repo(&bucket, &pass) {
        if matches!(err, CoreError::Cancelled) {
            return Err(err);
        }
        return Ok(BackupEnablePrepared::Refused {
            why: NoBackupEnable::RepoUnreachable {
                detail: err.to_string(),
            },
        });
    }

    let will_seal_secret = seal_creds.is_some();
    let schedule_human = describe_cron_daily(&schedule, Some(&req.timezone));
    let check_schedule_human = if check_schedule.is_empty() {
        "off".to_string()
    } else {
        describe_cron_weekly(&check_schedule, Some(&req.timezone))
    };

    let mut changes = Vec::new();
    if will_seal_secret {
        changes.push(PlannedChange {
            kind: "SealedSecret".to_string(),
            object: format!("{APPRAFTER_SYSTEM_NAMESPACE}/{credential_secret}"),
            action: ChangeAction::Create,
            detail: Some("Seal S3 credentials and restic passphrase (ciphertext only)".to_string()),
        });
    }
    changes.push(PlannedChange {
        kind: "PlatformStack".to_string(),
        object: format!("{APPRAFTER_SYSTEM_NAMESPACE}/{PLATFORMSTACK_NAME}"),
        action: ChangeAction::Update,
        detail: Some(format!(
            "Enable spec.backup -> {bucket} ({schedule_human}, check: {check_schedule_human}, retention: {keep_daily}d/{keep_weekly}w/{keep_monthly}m, enforce: {enforce})"
        )),
    });

    Ok(BackupEnablePrepared::Ready {
        bucket: bucket.clone(),
        credential_secret: credential_secret.clone(),
        will_seal_secret,
        schedule_human,
        check_schedule_human,
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Enable scheduled off-site backups · {cluster_name}"),
            changes,
            payload: BackupEnablePayload {
                target: access.target().clone(),
                bucket,
                credential_secret,
                seal_creds,
                cluster_name,
                schedule,
                check_schedule,
                time_zone: req.timezone.trim().to_string(),
                keep_daily,
                keep_weekly,
                keep_monthly,
                enforce,
                staging_mode,
                failure_webhook: req
                    .failure_webhook
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                run_initial_backup: req.run_initial_backup,
            },
        }),
    })
}

pub fn enable_execute(
    access: &ClusterAccess,
    plan: Plan<BackupEnablePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupEnableExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(format!(
            "plan belongs to target '{}' rather than active '{}'",
            payload.target.name(),
            access.target().name()
        ))));
    }

    let mut sealed_secret = false;
    if let Some(creds) = payload.seal_creds {
        let data_writes = access.kube().data_writes().ok_or_else(|| {
            CoreError::from(CliError::Other(
                "data write transport unavailable".to_string(),
            ))
        })?;
        reporter.report(Event::Notice {
            message: format!(
                "Fetching sealed-secrets controller certificate for {}",
                payload.credential_secret
            ),
        });
        let cert_pem = match data_writes.get_raw_text(&controller_cert_raw_path(), cancel)? {
            Ok(pem) => pem,
            Err((_kind, msg)) => {
                return Ok(BackupEnableExecuted::CertUnavailable { detail: msg });
            }
        };
        let pub_key = public_key_from_cert_pem(&cert_pem).map_err(CoreError::from)?;
        let raw = creds.raw_bytes_map();
        let sealed = build_sealed_secret(
            &pub_key,
            APPRAFTER_SYSTEM_NAMESPACE,
            &payload.credential_secret,
            &raw,
            "Opaque",
        )
        .map_err(CoreError::from)?;
        match data_writes.apply_manifest(&sealed, cancel)? {
            KubeDataApplied::Applied => sealed_secret = true,
            KubeDataApplied::Refused { kind } => return Ok(BackupEnableExecuted::Refused { kind }),
            KubeDataApplied::Unknown => return Ok(BackupEnableExecuted::Unknown),
        }
    }

    let mut backup_obj = serde_json::Map::new();
    backup_obj.insert("enabled".into(), Value::Bool(true));
    backup_obj.insert("bucket".into(), Value::String(payload.bucket.clone()));
    backup_obj.insert(
        "credentialRef".into(),
        json!({ "name": payload.credential_secret }),
    );
    backup_obj.insert(
        "clusterName".into(),
        Value::String(payload.cluster_name.clone()),
    );
    backup_obj.insert("schedule".into(), Value::String(payload.schedule.clone()));
    backup_obj.insert(
        "checkSchedule".into(),
        Value::String(payload.check_schedule.clone()),
    );
    backup_obj.insert("timeZone".into(), Value::String(payload.time_zone.clone()));
    backup_obj.insert(
        "stagingMode".into(),
        Value::String(payload.staging_mode.clone()),
    );
    backup_obj.insert(
        "retention".into(),
        json!({
            "keepDaily": payload.keep_daily,
            "keepWeekly": payload.keep_weekly,
            "keepMonthly": payload.keep_monthly,
            "enforce": payload.enforce,
        }),
    );
    if let Some(wh) = &payload.failure_webhook {
        backup_obj.insert("failureWebhook".into(), Value::String(wh.clone()));
    }
    let patch = json!({ "spec": { "backup": Value::Object(backup_obj) } });

    let net_writes = access.kube().networking_writes().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "networking write transport unavailable".to_string(),
        ))
    })?;
    match net_writes.merge_patch_platformstack(&patch, cancel)? {
        KubeDataApplied::Applied => {}
        KubeDataApplied::Refused { kind } => return Ok(BackupEnableExecuted::Refused { kind }),
        KubeDataApplied::Unknown => return Ok(BackupEnableExecuted::Unknown),
    }

    if !payload.time_zone.is_empty() {
        let stored = spec_backup_from_cluster(access.kube(), cancel)?.and_then(|s| {
            s.get("timeZone")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if stored.as_deref() != Some(payload.time_zone.as_str()) {
            return Ok(BackupEnableExecuted::TimeZonePrunedByCluster {
                expected: payload.time_zone,
                stored,
            });
        }
    }

    let mut initial_job_name = None;
    let mut initial_backup_note = None;
    if payload.run_initial_backup {
        reporter.report(Event::Notice {
            message: "Waiting briefly for backup CronJob to sync before triggering initial backup"
                .to_string(),
        });
        let started = Instant::now();
        let mut synced_cj = None;
        while started.elapsed() < Duration::from_secs(CRONJOB_SYNC_WAIT_SECS) {
            if cancel.is_cancelled() {
                break;
            }
            if let Some(cj) = access.kube().get(
                &KubeGet {
                    resource: "cronjob",
                    name: Some(BACKUP_CRONJOB_NAME),
                    scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
                },
                cancel,
            )? {
                if cronjob_repo(&cj).as_deref() == Some(payload.bucket.as_str()) {
                    synced_cj = Some(cj);
                    break;
                }
            }
            thread::sleep(JOB_POLL_INTERVAL);
        }
        if let Some(cj) = synced_cj {
            match instantiate_manual_job(access, &cj, false, 1, reporter, cancel) {
                Ok(BackupRunExecuted::Triggered { job_name, .. }) => {
                    initial_job_name = Some(job_name);
                }
                Ok(other) => {
                    initial_backup_note = Some(format!(
                        "Backup is enabled, but initial backup did not start: {other:?}"
                    ));
                }
                Err(e) => {
                    initial_backup_note = Some(format!(
                        "Backup is enabled, but initial backup could not start: {e}"
                    ));
                }
            }
        } else {
            initial_backup_note = Some(
                "Backup is enabled; CronJob has not synced to this bucket yet. Run `Trigger backup` once Argo CD syncs."
                    .to_string(),
            );
        }
    }

    Ok(BackupEnableExecuted::Enabled {
        bucket: payload.bucket,
        credential_secret: payload.credential_secret,
        sealed_secret,
        initial_job_name,
        initial_backup_note,
    })
}

// ---------------------------------------------------------------------------
// `backup disable`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupDisable {
    PlatformStackMissing,
    NotConfigured,
    AlreadyDisabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupDisablePayload {
    pub target: TargetRef,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupDisablePrepared {
    Ready {
        bucket: Option<String>,
        plan: Box<Plan<BackupDisablePayload>>,
    },
    Refused {
        why: NoBackupDisable,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupDisableExecuted {
    Disabled,
    Refused { kind: KubeErrorKind },
    Unknown,
}

pub fn disable_prepare(
    access: &ClusterAccess,
    cancel: &CancellationToken,
) -> CoreResult<BackupDisablePrepared> {
    let ps = access.kube().get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    let Some(stack) = ps else {
        return Ok(BackupDisablePrepared::Refused {
            why: NoBackupDisable::PlatformStackMissing,
        });
    };
    let Some(backup) = stack.pointer("/spec/backup") else {
        return Ok(BackupDisablePrepared::Refused {
            why: NoBackupDisable::NotConfigured,
        });
    };
    if backup.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Ok(BackupDisablePrepared::Refused {
            why: NoBackupDisable::AlreadyDisabled,
        });
    }
    let bucket = backup
        .get("bucket")
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(BackupDisablePrepared::Ready {
        bucket: bucket.clone(),
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: "Disable scheduled backups (retain config)".to_string(),
            changes: vec![PlannedChange {
                kind: "PlatformStack".to_string(),
                object: format!("{APPRAFTER_SYSTEM_NAMESPACE}/{PLATFORMSTACK_NAME}"),
                action: ChangeAction::Update,
                detail: Some(
                    "Set spec.backup.enabled = false (retaining bucket, schedule, and retention)"
                        .to_string(),
                ),
            }],
            payload: BackupDisablePayload {
                target: access.target().clone(),
            },
        }),
    })
}

pub fn disable_execute(
    access: &ClusterAccess,
    plan: Plan<BackupDisablePayload>,
    cancel: &CancellationToken,
) -> CoreResult<BackupDisableExecuted> {
    cancel.check()?;
    if access.target().name() != plan.payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let net_writes = access.kube().networking_writes().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "networking write transport unavailable".to_string(),
        ))
    })?;
    let patch = json!({ "spec": { "backup": { "enabled": false } } });
    match net_writes.merge_patch_platformstack(&patch, cancel)? {
        KubeDataApplied::Applied => Ok(BackupDisableExecuted::Disabled),
        KubeDataApplied::Refused { kind } => Ok(BackupDisableExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(BackupDisableExecuted::Unknown),
    }
}

// ---------------------------------------------------------------------------
// `backup set`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupSet {
    PlatformStackMissing,
    NotConfigured,
    InvalidInput { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSetPayload {
    pub target: TargetRef,
    pub key: String,
    pub value: String,
    pub patch: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupSetPrepared {
    Ready {
        key: String,
        value: String,
        plan: Box<Plan<BackupSetPayload>>,
    },
    Refused {
        why: NoBackupSet,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupSetExecuted {
    Updated { key: String, value: String },
    PrunedByCluster { key: String, detail: String },
    Refused { kind: KubeErrorKind },
    Unknown,
}

pub fn set_prepare(
    access: &ClusterAccess,
    key: &str,
    value: &str,
    cancel: &CancellationToken,
) -> CoreResult<BackupSetPrepared> {
    let patch = match backup_set_patch(key, value) {
        Ok(p) => p,
        Err(detail) => {
            return Ok(BackupSetPrepared::Refused {
                why: NoBackupSet::InvalidInput { detail },
            });
        }
    };
    let ps = access.kube().get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    let Some(stack) = ps else {
        return Ok(BackupSetPrepared::Refused {
            why: NoBackupSet::PlatformStackMissing,
        });
    };
    if stack.pointer("/spec/backup").is_none() {
        return Ok(BackupSetPrepared::Refused {
            why: NoBackupSet::NotConfigured,
        });
    }

    let k = key.trim().to_string();
    let v = value.trim().to_string();
    Ok(BackupSetPrepared::Ready {
        key: k.clone(),
        value: v.clone(),
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Set backup setting `{k}`"),
            changes: vec![PlannedChange {
                kind: "PlatformStack".to_string(),
                object: format!("{APPRAFTER_SYSTEM_NAMESPACE}/{PLATFORMSTACK_NAME}"),
                action: ChangeAction::Update,
                detail: Some(format!("spec.backup.{k} = {v}")),
            }],
            payload: BackupSetPayload {
                target: access.target().clone(),
                key: k,
                value: v,
                patch,
            },
        }),
    })
}

pub fn set_execute(
    access: &ClusterAccess,
    plan: Plan<BackupSetPayload>,
    cancel: &CancellationToken,
) -> CoreResult<BackupSetExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let net_writes = access.kube().networking_writes().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "networking write transport unavailable".to_string(),
        ))
    })?;
    match net_writes.merge_patch_platformstack(&payload.patch, cancel)? {
        KubeDataApplied::Applied => {}
        KubeDataApplied::Refused { kind } => return Ok(BackupSetExecuted::Refused { kind }),
        KubeDataApplied::Unknown => return Ok(BackupSetExecuted::Unknown),
    }

    if let Some(stored) = spec_backup_from_cluster(access.kube(), cancel)? {
        if let Some(detail) = check_set_readback(&payload.patch["spec"]["backup"], &stored) {
            return Ok(BackupSetExecuted::PrunedByCluster {
                key: payload.key,
                detail,
            });
        }
    }

    Ok(BackupSetExecuted::Updated {
        key: payload.key,
        value: payload.value,
    })
}

fn check_set_readback(sent: &Value, stored: &Value) -> Option<String> {
    let sent_obj = sent.as_object()?;
    for (k, val) in sent_obj {
        if let Some(sub) = val.as_object() {
            let stored_sub = stored.get(k).and_then(Value::as_object);
            for (sk, sv) in sub {
                if stored_sub.and_then(|m| m.get(sk)) != Some(sv) {
                    return Some(format!(
                        "Cluster CRD pruned `spec.backup.{k}.{sk}` on write; upgrade PlatformStack CRD first."
                    ));
                }
            }
        } else if stored.get(k) != Some(val) {
            return Some(format!(
                "Cluster CRD pruned `spec.backup.{k}` on write; upgrade PlatformStack CRD first."
            ));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// `backup run`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupRunRequest {
    pub wait: bool,
    pub timeout_minutes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupRun {
    CronJobMissing,
    JobAlreadyActive { job: String },
    InvalidCronJobTemplate { detail: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackupRunPayload {
    pub target: TargetRef,
    pub cronjob: Value,
    pub wait: bool,
    pub timeout_minutes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupRunPrepared {
    Ready {
        suspended_schedule: bool,
        wait: bool,
        timeout_minutes: u64,
        plan: Box<Plan<BackupRunPayload>>,
    },
    Refused {
        why: NoBackupRun,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupRunExecuted {
    Triggered {
        job_name: String,
        waited: bool,
        succeeded: Option<bool>,
        detail: Option<String>,
    },
    JobAlreadyActive {
        job: String,
    },
    Refused {
        kind: KubeErrorKind,
    },
    Unknown,
}

pub fn run_prepare(
    access: &ClusterAccess,
    req: &BackupRunRequest,
    cancel: &CancellationToken,
) -> CoreResult<BackupRunPrepared> {
    let Some(cj) = access.kube().get(
        &KubeGet {
            resource: "cronjob",
            name: Some(BACKUP_CRONJOB_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?
    else {
        return Ok(BackupRunPrepared::Refused {
            why: NoBackupRun::CronJobMissing,
        });
    };

    if cj.pointer("/spec/jobTemplate/spec").is_none() {
        return Ok(BackupRunPrepared::Refused {
            why: NoBackupRun::InvalidCronJobTemplate {
                detail: format!("CronJob '{BACKUP_CRONJOB_NAME}' has no spec.jobTemplate"),
            },
        });
    }

    let jobs = access.kube().list(
        &KubeList {
            resource: "jobs",
            selector: "",
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    if let Some(active) = jobs
        .iter()
        .find(|j| classify_runner_job(j).is_some() && is_job_running(j))
    {
        let job = active
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("active-backup-job")
            .to_string();
        return Ok(BackupRunPrepared::Refused {
            why: NoBackupRun::JobAlreadyActive { job },
        });
    }

    let suspended = cj
        .pointer("/spec/suspend")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_minutes = req
        .timeout_minutes
        .unwrap_or(DEFAULT_BACKUP_JOB_TIMEOUT_MINUTES)
        .max(1);

    Ok(BackupRunPrepared::Ready {
        suspended_schedule: suspended,
        wait: req.wait,
        timeout_minutes,
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: "Trigger on-demand cluster backup".to_string(),
            changes: vec![PlannedChange {
                kind: "Job".to_string(),
                object: format!("{APPRAFTER_SYSTEM_NAMESPACE}/{BACKUP_CRONJOB_NAME}-manual-*"),
                action: ChangeAction::Create,
                detail: Some(if req.wait {
                    format!("Create one-off Job from CronJob/{BACKUP_CRONJOB_NAME} and wait up to {timeout_minutes}m")
                } else {
                    format!("Create one-off Job from CronJob/{BACKUP_CRONJOB_NAME} without waiting")
                }),
            }],
            payload: BackupRunPayload {
                target: access.target().clone(),
                cronjob: cj,
                wait: req.wait,
                timeout_minutes,
            },
        }),
    })
}

pub fn run_execute(
    access: &ClusterAccess,
    plan: Plan<BackupRunPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupRunExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    instantiate_manual_job(
        access,
        &payload.cronjob,
        payload.wait,
        payload.timeout_minutes,
        reporter,
        cancel,
    )
}

fn instantiate_manual_job(
    access: &ClusterAccess,
    cronjob: &Value,
    wait: bool,
    timeout_minutes: u64,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupRunExecuted> {
    let jobs = access.kube().list(
        &KubeList {
            resource: "jobs",
            selector: "",
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    if let Some(active) = jobs
        .iter()
        .find(|j| classify_runner_job(j).is_some() && is_job_running(j))
    {
        let job = active
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("active-backup-job")
            .to_string();
        return Ok(BackupRunExecuted::JobAlreadyActive { job });
    }

    let stamp = jiff::Timestamp::now().strftime("%Y%m%d-%H%M%S").to_string();
    let job_name = format!("apprafter-backup-manual-{stamp}");
    let manifest = build_manual_job_manifest(cronjob, &job_name)?;
    let data_writes = access.kube().data_writes().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "data write transport unavailable".to_string(),
        ))
    })?;
    match data_writes.create_manifest(&manifest, cancel)? {
        KubeCreated::Created | KubeCreated::AlreadyExists => {}
        KubeCreated::Refused { kind } => return Ok(BackupRunExecuted::Refused { kind }),
        KubeCreated::Unknown => return Ok(BackupRunExecuted::Unknown),
    }

    reporter.report(Event::Notice {
        message: format!("Created Job {APPRAFTER_SYSTEM_NAMESPACE}/{job_name}"),
    });
    if !wait {
        return Ok(BackupRunExecuted::Triggered {
            job_name,
            waited: false,
            succeeded: None,
            detail: Some("Triggered in background".to_string()),
        });
    }

    let deadline = Instant::now() + Duration::from_secs(timeout_minutes * 60);
    loop {
        cancel.check()?;
        if let Some(job) = access.kube().get(
            &KubeGet {
                resource: "job",
                name: Some(&job_name),
                scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
            },
            cancel,
        )? {
            if let Some(conds) = job.pointer("/status/conditions").and_then(Value::as_array) {
                for c in conds {
                    if c.get("status").and_then(Value::as_str) != Some("True") {
                        continue;
                    }
                    match c.get("type").and_then(Value::as_str) {
                        Some("Complete") => {
                            return Ok(BackupRunExecuted::Triggered {
                                job_name,
                                waited: true,
                                succeeded: Some(true),
                                detail: Some("Backup Job completed".to_string()),
                            });
                        }
                        Some("Failed") => {
                            let reason =
                                c.get("reason").and_then(Value::as_str).unwrap_or("Failed");
                            let msg = c.get("message").and_then(Value::as_str).unwrap_or("");
                            return Ok(BackupRunExecuted::Triggered {
                                job_name,
                                waited: true,
                                succeeded: Some(false),
                                detail: Some(if msg.is_empty() {
                                    reason.to_string()
                                } else {
                                    format!("{reason}: {msg}")
                                }),
                            });
                        }
                        _ => {}
                    }
                }
            }
            if job
                .pointer("/status/succeeded")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                > 0
            {
                return Ok(BackupRunExecuted::Triggered {
                    job_name,
                    waited: true,
                    succeeded: Some(true),
                    detail: Some("Backup Job completed".to_string()),
                });
            }
        }
        if Instant::now() >= deadline {
            return Ok(BackupRunExecuted::Triggered {
                job_name,
                waited: true,
                succeeded: None,
                detail: Some(format!("Timed out waiting after {timeout_minutes}m")),
            });
        }
        thread::sleep(JOB_POLL_INTERVAL);
    }
}

pub(crate) fn build_manual_job_manifest(cronjob: &Value, job_name: &str) -> CoreResult<Value> {
    let template = cronjob.pointer("/spec/jobTemplate").ok_or_else(|| {
        CoreError::from(CliError::Other(format!(
            "CronJob '{BACKUP_CRONJOB_NAME}' missing spec.jobTemplate"
        )))
    })?;
    let mut labels = template
        .pointer("/metadata/labels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    labels.insert("apprafter.io/manual".to_string(), Value::from("true"));

    let mut annotations = template
        .pointer("/metadata/annotations")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    annotations.insert(
        "cronjob.kubernetes.io/instantiate".to_string(),
        Value::from("manual"),
    );

    Ok(json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": APPRAFTER_SYSTEM_NAMESPACE,
            "labels": Value::Object(labels),
            "annotations": Value::Object(annotations),
        },
        "spec": template.pointer("/spec").cloned().unwrap_or_else(|| json!({})),
    }))
}

fn cronjob_repo(cronjob: &Value) -> Option<String> {
    cronjob
        .pointer("/spec/jobTemplate/spec/template/spec/containers")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|c| c.pointer("/env").and_then(Value::as_array))
        .flatten()
        .find(|e| e.pointer("/name").and_then(Value::as_str) == Some("APPRAFTER_BACKUP_REPO"))
        .and_then(|e| e.pointer("/value"))
        .and_then(Value::as_str)
        .map(str::to_string)
}
