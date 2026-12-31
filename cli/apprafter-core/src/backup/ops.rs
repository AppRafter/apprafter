// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Backup, export, and repository maintenance operations:
//! `backup create`, `export`, `backup check`, `backup unlock`, and `backup prune`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use backup_core::cluster::{cluster_uids_in, is_uuid};
use backup_core::engine::{
    first_cnpg_image, read_helper_keep_alive, resource_refs, run_backup_with_summary, BackupOpts,
    DEFAULT_BACKUP_HOST,
};
use backup_core::extract::{claims_without_data_capture, plan_extraction, run_extraction};
use backup_core::helper_pod::run_deadline_of_spec_backup;
use backup_core::images::pg_helper_image;
use backup_core::manifest::{BackupManifest, MANIFEST_VERSION_CURRENT};
use backup_core::prune::{plan_prune, run_prune, PruneOutcome, RetentionPolicy, SnapshotMeta, Tz};
use backup_core::restic::{
    restic_check_argv, restic_snapshots_argv, restic_stats_argv, restic_unlock_argv,
};
use backup_core::{ResticRunner, StagingMode};
use cli_core::CliError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::creds::{default_local_repo_path, BackupCredentials, BackupRepoSource, CanonicalCreds};
use super::runner::{ensure_local_repo_parent, write_json_file, CoreKubeExec, CoreResticRunner};
use super::snapshots::resolve_target_repo_and_creds;
use super::status::{read_cluster_uid, spec_backup_from_cluster};
use super::{access_context, PLATFORMSTACK_NAME};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::kube::{KubeErrorKind, KubeGet, KubeList, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum BackupStagingMode {
    Monolithic,
    Sequential,
}

impl From<BackupStagingMode> for StagingMode {
    fn from(m: BackupStagingMode) -> Self {
        match m {
            BackupStagingMode::Monolithic => StagingMode::Monolithic,
            BackupStagingMode::Sequential => StagingMode::Sequential,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared cluster discovery helpers
// ---------------------------------------------------------------------------

pub(crate) fn discover_app_namespaces(
    kube: &dyn crate::kube::Kube,
    namespaces: &[String],
    select: bool,
    cancel: &CancellationToken,
) -> CoreResult<Vec<String>> {
    let apps = kube.list(
        &KubeList {
            resource: "applications.apprafter.io",
            selector: "",
            scope: KubeScope::AllNamespaces,
        },
        cancel,
    )?;
    let mut set: Vec<String> = apps
        .iter()
        .filter_map(|a| {
            a.pointer("/metadata/namespace")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    set.sort();
    set.dedup();
    if select && !namespaces.is_empty() {
        set.retain(|ns| namespaces.contains(ns));
    }
    Ok(set)
}

fn claims_in_namespaces(
    kube: &dyn crate::kube::Kube,
    namespaces: &[String],
    cancel: &CancellationToken,
) -> CoreResult<Vec<Value>> {
    let mut out = Vec::new();
    for ns in namespaces {
        let items = kube.list(
            &KubeList {
                resource: "resourceclaims.apprafter.io",
                selector: "",
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        )?;
        out.extend(items);
    }
    Ok(out)
}

fn read_platform_version(kube: &dyn crate::kube::Kube, cancel: &CancellationToken) -> String {
    kube.get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(super::APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )
    .ok()
    .flatten()
    .and_then(|p| {
        p.pointer("/status/currentVersion")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
    .unwrap_or_else(|| "unknown".to_string())
}

// ---------------------------------------------------------------------------
// `backup create`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupCreateRequest {
    pub namespaces: Vec<String>,
    pub select: bool,
    pub repo: Option<String>,
    pub staging_mode: BackupStagingMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupCreate {
    NoApplications,
    PassphraseRequired,
    InvalidInput { detail: String },
}

#[derive(Clone, PartialEq, Eq)]
pub struct BackupCreatePayload {
    pub target: TargetRef,
    pub repo: String,
    pub creds: CanonicalCreds,
    pub namespaces: Vec<String>,
    pub is_subset: bool,
    pub staging_mode: StagingMode,
    pub backup_host: String,
    pub cluster_uid: String,
    pub platform_version: String,
}

impl fmt::Debug for BackupCreatePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupCreatePayload")
            .field("target", &self.target)
            .field("repo", &self.repo)
            .field("creds", &"[REDACTED]")
            .field("namespaces", &self.namespaces)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCreatePrepared {
    Ready {
        repo: String,
        namespaces: Vec<String>,
        plan: Box<Plan<BackupCreatePayload>>,
    },
    Refused {
        why: NoBackupCreate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCreateExecuted {
    Created {
        repo: String,
        snapshot_id: Option<String>,
        namespaces: Vec<String>,
        uncaptured_warnings: Vec<String>,
    },
}

pub fn create_prepare(
    access: &ClusterAccess,
    req: &BackupCreateRequest,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupCreatePrepared> {
    let ctx = access_context(access)?;
    ctx.tools().resolve(ToolId::Restic)?;
    ctx.tools().resolve(ToolId::Kubectl)?;

    let source = match req.repo.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => BackupRepoSource::Custom {
            repo: r.to_string(),
        },
        None => BackupRepoSource::Local,
    };
    let (repo, creds) = match resolve_target_repo_and_creds(access, &source, creds_input, cancel) {
        Ok(pair) => pair,
        Err(_) => {
            return Ok(BackupCreatePrepared::Refused {
                why: NoBackupCreate::PassphraseRequired,
            });
        }
    };
    if creds
        .passphrase()
        .is_none_or(|p| p.expose().trim().is_empty())
    {
        return Ok(BackupCreatePrepared::Refused {
            why: NoBackupCreate::PassphraseRequired,
        });
    }

    let namespaces = discover_app_namespaces(access.kube(), &req.namespaces, req.select, cancel)?;
    if namespaces.is_empty() {
        return Ok(BackupCreatePrepared::Refused {
            why: NoBackupCreate::NoApplications,
        });
    }

    let cluster_uid = read_cluster_uid(access.kube(), cancel)?;
    let spec_backup = spec_backup_from_cluster(access.kube(), cancel)
        .ok()
        .flatten();
    let backup_host = spec_backup
        .as_ref()
        .and_then(|s| s.get("clusterName"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BACKUP_HOST)
        .to_string();
    let platform_version = read_platform_version(access.kube(), cancel);
    let staging: StagingMode = req.staging_mode.into();
    let mode_label = match req.staging_mode {
        BackupStagingMode::Monolithic => "monolithic",
        BackupStagingMode::Sequential => "sequential",
    };

    Ok(BackupCreatePrepared::Ready {
        repo: repo.clone(),
        namespaces: namespaces.clone(),
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Create encrypted backup · {}", access.target().name()),
            changes: vec![PlannedChange {
                kind: "ResticSnapshot".to_string(),
                object: repo.clone(),
                action: ChangeAction::Create,
                detail: Some(format!(
                    "Backup {} namespace(s) ({mode_label}): {}",
                    namespaces.len(),
                    namespaces.join(", ")
                )),
            }],
            payload: BackupCreatePayload {
                target: access.target().clone(),
                repo,
                creds,
                namespaces,
                is_subset: req.select,
                staging_mode: staging,
                backup_host,
                cluster_uid,
                platform_version,
            },
        }),
    })
}

pub fn create_execute(
    access: &ClusterAccess,
    plan: Plan<BackupCreatePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupCreateExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    ensure_local_repo_parent(&payload.repo)?;
    let staging = cli_core::owner_only::temp_dir("apprafter-backup-")
        .map_err(|e| CoreError::from(CliError::Other(format!("create staging dir: {e}"))))?;

    let k = CoreKubeExec::new(access, cancel);
    let keep_alive = read_helper_keep_alive(&k).map_err(CoreError::from)?;
    let pg_image = pg_helper_image(first_cnpg_image(&k, &payload.namespaces).as_deref());
    let pass = payload
        .creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let r = CoreResticRunner::new(ctx, payload.creds.restic_env(), cancel);

    let opts = BackupOpts {
        repo: payload.repo.clone(),
        passphrase: pass,
        cluster_id: access.target().name().to_string(),
        cluster_uid: payload.cluster_uid,
        created_at: jiff::Timestamp::now().to_string(),
        platform_version: payload.platform_version,
        namespaces: payload.namespaces.clone(),
        is_subset: payload.is_subset,
        staging_root: staging.path().to_path_buf(),
        pg_image,
        helper_keep_alive: keep_alive,
        staging_mode: payload.staging_mode,
        backup_host: Some(payload.backup_host),
    };

    reporter.report(Event::Stage {
        index: 1,
        total: 2,
        title: "Extracting workloads and encrypting snapshot".to_string(),
    });
    let summary = match run_backup_with_summary(&k, &r, &opts) {
        Ok(s) => s,
        Err(err) => {
            let _ = k.cleanup_helpers();
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            return Err(CoreError::from(err));
        }
    };
    reporter.report(Event::Stage {
        index: 2,
        total: 2,
        title: "Backup snapshot committed".to_string(),
    });
    let uncaptured_warnings = summary
        .uncaptured_claims
        .into_iter()
        .map(|u| {
            format!(
                "{}: {}/{} captured as config only (no data payload)",
                u.claim_type, u.namespace, u.name
            )
        })
        .collect();

    Ok(BackupCreateExecuted::Created {
        repo: payload.repo,
        snapshot_id: summary.snapshot_id,
        namespaces: payload.namespaces,
        uncaptured_warnings,
    })
}

// ---------------------------------------------------------------------------
// `export`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupExportRequest {
    pub namespaces: Vec<String>,
    pub select: bool,
    pub out_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupExport {
    NoApplications,
    InvalidOutDir { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupExportPayload {
    pub target: TargetRef,
    pub namespaces: Vec<String>,
    pub out_dir: PathBuf,
    pub platform_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupExportPrepared {
    Ready {
        out_dir: String,
        namespaces: Vec<String>,
        plan: Box<Plan<BackupExportPayload>>,
    },
    Refused {
        why: NoBackupExport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupExportExecuted {
    Exported {
        out_dir: String,
        namespaces: Vec<String>,
        claim_count: usize,
        extracted_count: usize,
        uncaptured_warnings: Vec<String>,
    },
}

pub fn export_prepare(
    access: &ClusterAccess,
    req: &BackupExportRequest,
    cancel: &CancellationToken,
) -> CoreResult<BackupExportPrepared> {
    let ctx = access_context(access)?;
    ctx.tools().resolve(ToolId::Kubectl)?;
    let out_dir = match req
        .out_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => PathBuf::from(raw),
        None => default_local_repo_path(ctx, access.target().name())
            .with_file_name(format!("{}-export", access.target().name())),
    };
    if out_dir.as_os_str().is_empty() {
        return Ok(BackupExportPrepared::Refused {
            why: NoBackupExport::InvalidOutDir {
                detail: "export output directory cannot be empty".to_string(),
            },
        });
    }

    let namespaces = discover_app_namespaces(access.kube(), &req.namespaces, req.select, cancel)?;
    if namespaces.is_empty() {
        return Ok(BackupExportPrepared::Refused {
            why: NoBackupExport::NoApplications,
        });
    }
    let platform_version = read_platform_version(access.kube(), cancel);
    let out_display = out_dir.display().to_string();

    Ok(BackupExportPrepared::Ready {
        out_dir: out_display.clone(),
        namespaces: namespaces.clone(),
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Export native claim data · {}", access.target().name()),
            changes: vec![PlannedChange {
                kind: "LocalDirectory".to_string(),
                object: out_display,
                action: ChangeAction::Create,
                detail: Some(format!(
                    "Pull native data + manifest.json for {} (no CRs or secrets)",
                    namespaces.join(", ")
                )),
            }],
            payload: BackupExportPayload {
                target: access.target().clone(),
                namespaces,
                out_dir,
                platform_version,
            },
        }),
    })
}

pub fn export_execute(
    access: &ClusterAccess,
    plan: Plan<BackupExportPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupExportExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    std::fs::create_dir_all(&payload.out_dir).map_err(|e| {
        CoreError::from(CliError::Other(format!(
            "create export dir {}: {e}",
            payload.out_dir.display()
        )))
    })?;

    reporter.report(Event::Stage {
        index: 1,
        total: 2,
        title: "Extracting claim payloads".to_string(),
    });
    let claims = claims_in_namespaces(access.kube(), &payload.namespaces, cancel)?;
    let extract_plan = plan_extraction(&claims);
    let k = CoreKubeExec::new(access, cancel);
    let keep_alive = read_helper_keep_alive(&k).map_err(CoreError::from)?;
    let pg_image = pg_helper_image(first_cnpg_image(&k, &payload.namespaces).as_deref());

    if let Err(err) = run_extraction(&k, &extract_plan, &payload.out_dir, &pg_image, keep_alive) {
        let _ = k.cleanup_helpers();
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        return Err(CoreError::from(err));
    }

    reporter.report(Event::Stage {
        index: 2,
        total: 2,
        title: "Writing manifest.json".to_string(),
    });
    let manifest = BackupManifest {
        manifest_version: MANIFEST_VERSION_CURRENT,
        cluster_id: access.target().name().to_string(),
        created_at: jiff::Timestamp::now().to_string(),
        platform_version: payload.platform_version,
        namespaces: payload.namespaces.clone(),
        secret_namespaces: Vec::new(),
        resources: resource_refs(&[], &claims),
    };
    let manifest_val = serde_json::to_value(&manifest)
        .map_err(|e| CoreError::from(CliError::Other(format!("serialise export manifest: {e}"))))?;
    write_json_file(&payload.out_dir.join("manifest.json"), &manifest_val)?;

    let uncaptured_warnings = claims_without_data_capture(&claims)
        .into_iter()
        .map(|u| {
            format!(
                "{}: {}/{} captured as config only (no data payload)",
                u.claim_type, u.namespace, u.name
            )
        })
        .collect();

    Ok(BackupExportExecuted::Exported {
        out_dir: payload.out_dir.display().to_string(),
        namespaces: payload.namespaces,
        claim_count: claims.len(),
        extracted_count: extract_plan.len(),
        uncaptured_warnings,
    })
}

// ---------------------------------------------------------------------------
// `backup check` & `backup unlock`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupMaintenance {
    RepoOrCredsMissing { detail: String },
}

#[derive(Clone, PartialEq, Eq)]
pub struct BackupCheckPayload {
    pub target: TargetRef,
    pub repo: String,
    pub creds: CanonicalCreds,
    pub read_data: bool,
}

impl fmt::Debug for BackupCheckPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupCheckPayload")
            .field("target", &self.target)
            .field("repo", &self.repo)
            .field("read_data", &self.read_data)
            .field("creds", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCheckPrepared {
    Ready {
        repo: String,
        read_data: bool,
        plan: Box<Plan<BackupCheckPayload>>,
    },
    Refused {
        why: NoBackupMaintenance,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCheckExecuted {
    Passed {
        repo: String,
        read_data: bool,
        snapshots_count: Option<u64>,
        total_size_bytes: Option<u64>,
    },
}

pub fn check_prepare(
    access: &ClusterAccess,
    source: &BackupRepoSource,
    read_data: bool,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupCheckPrepared> {
    access_context(access)?.tools().resolve(ToolId::Restic)?;
    let (repo, creds) = match resolve_target_repo_and_creds(access, source, creds_input, cancel) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(BackupCheckPrepared::Refused {
                why: NoBackupMaintenance::RepoOrCredsMissing {
                    detail: err.to_string(),
                },
            });
        }
    };
    Ok(BackupCheckPrepared::Ready {
        repo: repo.clone(),
        read_data,
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: if read_data {
                "Verify backup repository integrity (deep --read-data)".to_string()
            } else {
                "Verify backup repository integrity".to_string()
            },
            changes: vec![PlannedChange {
                kind: "ResticRepository".to_string(),
                object: repo.clone(),
                action: ChangeAction::Keep,
                detail: Some(if read_data {
                    "Run `restic check --read-data` against repository".to_string()
                } else {
                    "Run `restic check` (structure & pack index check)".to_string()
                }),
            }],
            payload: BackupCheckPayload {
                target: access.target().clone(),
                repo,
                creds,
                read_data,
            },
        }),
    })
}

pub fn check_execute(
    access: &ClusterAccess,
    plan: Plan<BackupCheckPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupCheckExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let pass = payload
        .creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, payload.creds.restic_env(), cancel);
    reporter.report(Event::Notice {
        message: format!("Running restic check on {}", payload.repo),
    });
    runner
        .run(&restic_check_argv(&payload.repo, payload.read_data), &pass)
        .map_err(|e| {
            if cancel.is_cancelled() {
                CoreError::Cancelled
            } else {
                CoreError::from(e)
            }
        })?;

    let stats = runner
        .run_stdout(&restic_stats_argv(&payload.repo, None), &pass)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(raw.trim()).ok());
    let total_size_bytes = stats
        .as_ref()
        .and_then(|v| v.get("total_size"))
        .and_then(Value::as_u64);
    let snapshots_count = stats
        .as_ref()
        .and_then(|v| v.get("snapshots_count"))
        .and_then(Value::as_u64);

    Ok(BackupCheckExecuted::Passed {
        repo: payload.repo,
        read_data: payload.read_data,
        snapshots_count,
        total_size_bytes,
    })
}

#[derive(Clone, PartialEq, Eq)]
pub struct BackupUnlockPayload {
    pub target: TargetRef,
    pub repo: String,
    pub creds: CanonicalCreds,
}

impl fmt::Debug for BackupUnlockPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupUnlockPayload")
            .field("target", &self.target)
            .field("repo", &self.repo)
            .field("creds", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupUnlockPrepared {
    Ready {
        repo: String,
        plan: Box<Plan<BackupUnlockPayload>>,
    },
    Refused {
        why: NoBackupMaintenance,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupUnlockExecuted {
    Unlocked { repo: String },
}

pub fn unlock_prepare(
    access: &ClusterAccess,
    source: &BackupRepoSource,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupUnlockPrepared> {
    access_context(access)?.tools().resolve(ToolId::Restic)?;
    let (repo, creds) = match resolve_target_repo_and_creds(access, source, creds_input, cancel) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(BackupUnlockPrepared::Refused {
                why: NoBackupMaintenance::RepoOrCredsMissing {
                    detail: err.to_string(),
                },
            });
        }
    };
    Ok(BackupUnlockPrepared::Ready {
        repo: repo.clone(),
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: "Remove stale restic locks".to_string(),
            changes: vec![PlannedChange {
                kind: "ResticRepository".to_string(),
                object: repo.clone(),
                action: ChangeAction::Update,
                detail: Some("Run `restic unlock` to clear stale locks".to_string()),
            }],
            payload: BackupUnlockPayload {
                target: access.target().clone(),
                repo,
                creds,
            },
        }),
    })
}

pub fn unlock_execute(
    access: &ClusterAccess,
    plan: Plan<BackupUnlockPayload>,
    cancel: &CancellationToken,
) -> CoreResult<BackupUnlockExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let pass = payload
        .creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, payload.creds.restic_env(), cancel);
    runner
        .run(&restic_unlock_argv(&payload.repo), &pass)
        .map_err(|e| {
            if cancel.is_cancelled() {
                CoreError::Cancelled
            } else {
                CoreError::from(e)
            }
        })?;
    Ok(BackupUnlockExecuted::Unlocked { repo: payload.repo })
}

// ---------------------------------------------------------------------------
// `backup prune` (`PlanClass::Destructive`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupPruneRequest {
    pub source: BackupRepoSource,
    pub keep_daily: Option<u32>,
    pub keep_weekly: Option<u32>,
    pub keep_monthly: Option<u32>,
    pub timezone: Option<String>,
    pub cluster_uid_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupPrune {
    InvalidInput { detail: String },
    RepoOrCredsMissing { detail: String },
    OfflineClusterUidMismatch { detail: String },
}

#[derive(Clone)]
pub struct BackupPrunePayload {
    pub target: TargetRef,
    pub repo: String,
    pub creds: CanonicalCreds,
    pub policy: RetentionPolicy,
    pub target_uid: String,
    pub own_uid: Option<String>,
    pub configured_repo: Option<String>,
    pub run_deadline_secs: u64,
}

impl PartialEq for BackupPrunePayload {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
            && self.repo == other.repo
            && self.creds == other.creds
            && self.policy.keep_daily == other.policy.keep_daily
            && self.policy.keep_weekly == other.policy.keep_weekly
            && self.policy.keep_monthly == other.policy.keep_monthly
            && self.policy.zone.iana_name() == other.policy.zone.iana_name()
            && self.target_uid == other.target_uid
            && self.own_uid == other.own_uid
            && self.configured_repo == other.configured_repo
            && self.run_deadline_secs == other.run_deadline_secs
    }
}

impl Eq for BackupPrunePayload {}

impl fmt::Debug for BackupPrunePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupPrunePayload")
            .field("target", &self.target)
            .field("repo", &self.repo)
            .field("target_uid", &self.target_uid)
            .field("creds", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupPrunePrepared {
    Ready {
        repo: String,
        kept_runs: usize,
        forget_runs: usize,
        forget_snapshots: usize,
        unfinished_runs: usize,
        keep_daily: u32,
        keep_weekly: u32,
        keep_monthly: u32,
        timezone: String,
        plan: Box<Plan<BackupPrunePayload>>,
    },
    Refused {
        why: NoBackupPrune,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupPruneExecuted {
    Pruned {
        repo: String,
        forgot_snapshots: usize,
        forgot_runs: usize,
        kept_runs: usize,
        unfinished_runs: usize,
        last_prune_stamped: Option<String>,
    },
    NothingToPrune {
        repo: String,
        kept_runs: usize,
        unfinished_runs: usize,
        last_prune_stamped: Option<String>,
    },
    NotPermitted {
        repo: String,
        would_forget_snapshots: usize,
        would_forget_runs: usize,
        detail: String,
    },
    StampRefused {
        repo: String,
        forgot_snapshots: usize,
        kind: KubeErrorKind,
    },
}

pub fn prune_prepare(
    access: &ClusterAccess,
    req: &BackupPruneRequest,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupPrunePrepared> {
    let ctx = access_context(access)?;
    ctx.tools().resolve(ToolId::Restic)?;

    if let Some(uid) = req
        .cluster_uid_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_uuid(uid) {
            return Ok(BackupPrunePrepared::Refused {
                why: NoBackupPrune::InvalidInput {
                    detail: format!(
                        "cluster UID '{uid}' must be a canonical 8-4-4-4-12 Kubernetes UID"
                    ),
                },
            });
        }
    }

    let spec_backup = spec_backup_from_cluster(access.kube(), cancel)
        .ok()
        .flatten();
    let zone_str = req
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            spec_backup
                .as_ref()
                .and_then(|s| s.get("timeZone"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("UTC");
    let zone: Tz = Tz::get(zone_str).map_err(|_| {
        CoreError::from(CliError::Other(format!(
            "invalid prune timezone '{zone_str}'"
        )))
    })?;

    let ret = spec_backup.as_ref().and_then(|s| s.get("retention"));
    let keep_daily = req
        .keep_daily
        .or_else(|| {
            ret.and_then(|r| r.get("keepDaily"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        })
        .unwrap_or(7);
    let keep_weekly = req
        .keep_weekly
        .or_else(|| {
            ret.and_then(|r| r.get("keepWeekly"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        })
        .unwrap_or(4);
    let keep_monthly = req
        .keep_monthly
        .or_else(|| {
            ret.and_then(|r| r.get("keepMonthly"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        })
        .unwrap_or(6);

    let policy = RetentionPolicy {
        keep_daily,
        keep_weekly,
        keep_monthly,
        zone: zone.clone(),
    };

    let (repo, creds) =
        match resolve_target_repo_and_creds(access, &req.source, creds_input, cancel) {
            Ok(pair) => pair,
            Err(err) => {
                return Ok(BackupPrunePrepared::Refused {
                    why: NoBackupPrune::RepoOrCredsMissing {
                        detail: err.to_string(),
                    },
                });
            }
        };
    let pass = creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let runner = CoreResticRunner::new(ctx, creds.restic_env(), cancel);
    let listing = runner
        .run_stdout(&restic_snapshots_argv(&repo), &pass)
        .map_err(|e| {
            if cancel.is_cancelled() {
                CoreError::Cancelled
            } else {
                CoreError::from(e)
            }
        })?;
    let snapshots = parse_prune_snapshots(&listing)?;
    let own_uid = read_cluster_uid(access.kube(), cancel).ok();
    let target_uid = match req
        .cluster_uid_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(uid) => {
            let values: Vec<Value> = super::snapshots::parse_snapshots_array(&listing)?;
            let present = cluster_uids_in(&values);
            if !present.is_empty() && !present.iter().any(|p| p == uid) {
                return Ok(BackupPrunePrepared::Refused {
                    why: NoBackupPrune::OfflineClusterUidMismatch {
                        detail: format!(
                            "cluster UID {uid} has no snapshots in {repo}; repository holds: {}",
                            present.join(", ")
                        ),
                    },
                });
            }
            uid.to_string()
        }
        None => own_uid.clone().ok_or_else(|| {
            CoreError::from(CliError::Other(
                "could not read cluster UID from kube-system; supply clusterUidOverride".into(),
            ))
        })?,
    };

    let run_deadline = run_deadline_of_spec_backup(spec_backup.as_ref());
    let preview = plan_prune(
        &snapshots,
        &policy,
        &target_uid,
        jiff::Timestamp::now(),
        run_deadline,
    );
    let configured_repo = spec_backup
        .as_ref()
        .and_then(|s| s.get("bucket"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let summary_line = format!(
        "Forget {} run(s) ({} snapshot(s)); keep {} run(s) under {keep_daily}d/{keep_weekly}w/{keep_monthly}m ({})",
        preview.forget_runs,
        preview.forget_ids.len(),
        preview.kept_runs,
        zone.iana_name().unwrap_or("UTC")
    );

    Ok(BackupPrunePrepared::Ready {
        repo: repo.clone(),
        kept_runs: preview.kept_runs,
        forget_runs: preview.forget_runs,
        forget_snapshots: preview.forget_ids.len(),
        unfinished_runs: preview.unfinished_runs,
        keep_daily,
        keep_weekly,
        keep_monthly,
        timezone: zone.iana_name().unwrap_or("UTC").to_string(),
        plan: Box::new(Plan {
            class: PlanClass::Destructive,
            title: format!("Prune backup repository · {}", access.target().name()),
            changes: vec![PlannedChange {
                kind: "ResticRepository".to_string(),
                object: repo.clone(),
                action: ChangeAction::Delete,
                detail: Some(summary_line),
            }],
            payload: BackupPrunePayload {
                target: access.target().clone(),
                repo,
                creds,
                policy,
                target_uid,
                own_uid,
                configured_repo,
                run_deadline_secs: run_deadline.as_secs(),
            },
        }),
    })
}

pub fn prune_execute(
    access: &ClusterAccess,
    plan: Plan<BackupPrunePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupPruneExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let pass = payload
        .creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, payload.creds.restic_env(), cancel);
    reporter.report(Event::Notice {
        message: format!("Executing retention prune on {}", payload.repo),
    });

    let outcome = run_prune(
        &runner,
        &payload.repo,
        &pass,
        &payload.policy,
        &payload.target_uid,
        jiff::Timestamp::now(),
        std::time::Duration::from_secs(payload.run_deadline_secs),
    )
    .map_err(|e| {
        if cancel.is_cancelled() {
            CoreError::Cancelled
        } else {
            CoreError::from(e)
        }
    })?;

    match outcome {
        PruneOutcome::NotPermitted {
            would_forget_snapshots,
            would_forget_runs,
            restic_said,
            ..
        } => Ok(BackupPruneExecuted::NotPermitted {
            repo: payload.repo,
            would_forget_snapshots,
            would_forget_runs,
            detail: restic_said,
        }),
        PruneOutcome::NothingToPrune {
            kept_runs,
            unfinished_runs,
        } => {
            let stamp = maybe_stamp_last_prune(
                access,
                &payload.repo,
                payload.configured_repo.as_deref(),
                &payload.target_uid,
                payload.own_uid.as_deref(),
                cancel,
            )?;
            match stamp {
                Ok(stamped) => Ok(BackupPruneExecuted::NothingToPrune {
                    repo: payload.repo,
                    kept_runs,
                    unfinished_runs,
                    last_prune_stamped: stamped,
                }),
                Err(kind) => Ok(BackupPruneExecuted::StampRefused {
                    repo: payload.repo,
                    forgot_snapshots: 0,
                    kind,
                }),
            }
        }
        PruneOutcome::Pruned {
            forgot_snapshots,
            forgot_runs,
            kept_runs,
            unfinished_runs,
        } => {
            let stamp = maybe_stamp_last_prune(
                access,
                &payload.repo,
                payload.configured_repo.as_deref(),
                &payload.target_uid,
                payload.own_uid.as_deref(),
                cancel,
            )?;
            match stamp {
                Ok(stamped) => Ok(BackupPruneExecuted::Pruned {
                    repo: payload.repo,
                    forgot_snapshots,
                    forgot_runs,
                    kept_runs,
                    unfinished_runs,
                    last_prune_stamped: stamped,
                }),
                Err(kind) => Ok(BackupPruneExecuted::StampRefused {
                    repo: payload.repo,
                    forgot_snapshots,
                    kind,
                }),
            }
        }
    }
}

fn maybe_stamp_last_prune(
    access: &ClusterAccess,
    repo: &str,
    configured_repo: Option<&str>,
    pruned_uid: &str,
    own_uid: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<Result<Option<String>, crate::kube::KubeErrorKind>> {
    let same_repo =
        configured_repo.is_some_and(|c| c.trim_end_matches('/') == repo.trim_end_matches('/'));
    if !same_repo || own_uid != Some(pruned_uid) {
        return Ok(Ok(None));
    }
    let Some(net_writes) = access.kube().networking_writes() else {
        return Ok(Ok(None));
    };
    let ts = jiff::Timestamp::now().to_string();
    let patch = json!({
        "metadata": {
            "annotations": {
                "apprafter.io/last-prune": ts
            }
        }
    });
    match net_writes.merge_patch_platformstack(&patch, cancel)? {
        KubeDataApplied::Applied => Ok(Ok(Some(ts))),
        KubeDataApplied::Refused { kind } => Ok(Err(kind)),
        KubeDataApplied::Unknown => Ok(Ok(None)),
    }
}

fn parse_prune_snapshots(json: &str) -> CoreResult<Vec<SnapshotMeta>> {
    let arr = super::snapshots::parse_snapshots_array(json)?;
    struct Raw {
        id: String,
        run_tag: String,
        time: String,
        ended: Option<String>,
        paths: Vec<String>,
        tags: Vec<String>,
    }
    let mut raws = Vec::new();
    for s in &arr {
        let id = s
            .pointer("/id")
            .or_else(|| s.pointer("/short_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if id.is_empty() {
            continue;
        }
        let tags: Vec<String> = s
            .pointer("/tags")
            .and_then(Value::as_array)
            .map(|t| {
                t.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let run_tag = tags.first().cloned().unwrap_or_default();
        let time = s
            .pointer("/time")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let paths: Vec<String> = s
            .pointer("/paths")
            .and_then(Value::as_array)
            .map(|p| {
                p.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let ended = s
            .pointer("/summary/backup_end")
            .and_then(Value::as_str)
            .map(str::to_string);
        raws.push(Raw {
            id,
            run_tag,
            time,
            ended,
            paths,
            tags,
        });
    }
    let mut group_size: BTreeMap<String, usize> = BTreeMap::new();
    for r in &raws {
        *group_size.entry(r.run_tag.clone()).or_default() += 1;
    }
    let base = |p: &String| -> String {
        p.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(p)
            .to_string()
    };
    let is_claim_dir = |b: &str| {
        b.strip_prefix("claim-")
            .is_some_and(|i| !i.is_empty() && i.bytes().all(|ch| ch.is_ascii_digit()))
    };
    Ok(raws
        .into_iter()
        .map(|r| {
            let alone = group_size.get(&r.run_tag).copied().unwrap_or(1) == 1;
            let is_manifest = if r.paths.iter().any(|p| is_claim_dir(&base(p))) {
                false
            } else {
                alone || r.paths.iter().any(|p| base(p) == "commit")
            };
            SnapshotMeta {
                is_manifest,
                id: r.id,
                run_tag: r.run_tag,
                time: r.time,
                ended: r.ended,
                tags: r.tags,
            }
        })
        .collect())
}
