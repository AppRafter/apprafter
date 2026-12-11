// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `restore` domain in `apprafter-core` (`PlanClass::Destructive`):
//! ordered replay of snapshots onto an active target (`RestoreMode::IntoRunning`,
//! full or `--data-only`) with `Event::Stage` progress, explicit schedule
//! inheritance choice (`keep` vs `discard`), and guaranteed helper-pod cleanup
//! on cancellation or error.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use backup_core::engine::{first_cnpg_image, read_helper_keep_alive};
use backup_core::extract::{
    jetstream_helper_pod_name, mgr_secret_name, nats_namespace_of_host, truncate_pod_name,
    NATS_MGR_PASSWORD_KEY, NATS_MGR_USER_KEY, PG_CONNECTION_PASSWORD_KEY,
};
use backup_core::helper_pod::{
    nats_pod_spec, pg_helper_pod_spec, shell_single_quote, volume_pod_spec, SecretKey,
};
use backup_core::images::{pg_helper_image, JETSTREAM_IMAGE, VOLUME_IMAGE};
use backup_core::manifest::{BackupManifest, MANIFEST_VERSION_CURRENT};
use backup_core::restic::{restic_restore_argv, restic_snapshots_argv};
use backup_core::restore::{resolve_run_snapshots, restore_steps, RestoreMode, RestoreStep};
use backup_core::{KubeExec, ResticRunner};
use base64::Engine as _;
use cli_core::CliError;
use cli_providers::k8s::sealing::{
    build_sealed_secret, controller_cert_raw_path, public_key_from_cert_pem,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::creds::{BackupCredentials, BackupRepoSource, CanonicalCreds};
use super::runner::{CoreKubeExec, CoreResticRunner};
use super::snapshots::{resolve_repo_and_creds_with_context, resolve_target_repo_and_creds};
use super::status::read_cluster_uid;
use super::{access_context, APPRAFTER_SYSTEM_NAMESPACE};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::kube::{KubeGet, KubeList, KubeScope};
use crate::lifecycle::{up_execute, up_prepare, NoUp, UpOptions, UpPayload, UpPrepared};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

const CLAIM_READY_ATTEMPTS: u32 = 90;
const CLAIM_READY_BACKOFF: Duration = Duration::from_secs(2);
const PG_REACHABLE_ATTEMPTS: u32 = 60;
const PG_REACHABLE_BACKOFF: Duration = Duration::from_secs(2);
const PRE_RESTORE_REPLICAS_ANNOTATION: &str = "apprafter.io/pre-restore-replicas";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RestoreSchedulePolicy {
    Keep,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreRequest {
    pub source: BackupRepoSource,
    pub snapshot: Option<String>,
    pub data_only: bool,
    pub reprovision: bool,
    pub schedule_policy: Option<RestoreSchedulePolicy>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub server_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoBackupRestore {
    ConflictingModes,
    ReprovisionDeferred,
    ReprovisionRefused { detail: String },
    RepoOrCredsMissing { detail: String },
    ScheduleChoiceRequired,
}

#[derive(Clone, PartialEq)]
pub struct BackupRestorePayload {
    pub target: TargetRef,
    pub repo: String,
    pub creds: CanonicalCreds,
    pub snapshot: String,
    pub data_only: bool,
    pub schedule_policy: RestoreSchedulePolicy,
    pub reprovision_up: Option<Plan<UpPayload>>,
}

impl fmt::Debug for BackupRestorePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupRestorePayload")
            .field("target", &self.target)
            .field("repo", &self.repo)
            .field("snapshot", &self.snapshot)
            .field("data_only", &self.data_only)
            .field("reprovision", &self.reprovision_up.is_some())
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
pub enum BackupRestorePrepared {
    Ready {
        repo: String,
        snapshot: String,
        data_only: bool,
        schedule_policy: RestoreSchedulePolicy,
        steps: Vec<String>,
        plan: Box<Plan<BackupRestorePayload>>,
    },
    Refused {
        why: NoBackupRestore,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupRestoreExecuted {
    Restored {
        repo: String,
        snapshot_id: String,
        data_only: bool,
        namespaces: Vec<String>,
        apps_resumed: usize,
        certs_restored: usize,
        schedule_note: String,
        warnings: Vec<String>,
    },
}

fn format_no_up(why: &NoUp) -> String {
    match why {
        NoUp::UnsupportedProvider { provider } => {
            format!("provider `{provider}` does not support reprovisioning")
        }
        NoUp::MissingCredentials { target } => {
            format!("target `{target}` has no provider credentials configured for reprovisioning")
        }
        NoUp::MissingServerType { target } => {
            format!("target `{target}` requires a server type (--server-type or default SKU) to reprovision")
        }
        NoUp::InvalidSshKey { message } => format!("invalid SSH key configuration: {message}"),
        NoUp::LostAgeKey { key_path, .. } => {
            format!("age identity key missing at {key_path}; replace or restore it before reprovisioning")
        }
    }
}

fn validate_restore_inputs(
    req: &BackupRestoreRequest,
    repo_and_creds: CoreResult<(String, CanonicalCreds)>,
) -> Result<(String, CanonicalCreds, RestoreSchedulePolicy, String), NoBackupRestore> {
    let (repo, creds) = repo_and_creds.map_err(|err| NoBackupRestore::RepoOrCredsMissing {
        detail: err.to_string(),
    })?;
    if creds
        .passphrase()
        .is_none_or(|p| p.expose().trim().is_empty())
    {
        return Err(NoBackupRestore::RepoOrCredsMissing {
            detail: "restic passphrase is required for restore".to_string(),
        });
    }
    let schedule_policy = if req.data_only {
        req.schedule_policy
            .unwrap_or(RestoreSchedulePolicy::Discard)
    } else {
        match req.schedule_policy {
            Some(p) => p,
            None => return Err(NoBackupRestore::ScheduleChoiceRequired),
        }
    };
    let snapshot = req
        .snapshot
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("latest")
        .to_string();
    Ok((repo, creds, schedule_policy, snapshot))
}

pub fn restore_prepare_with_context(
    ctx: &Context,
    source_target: &TargetRef,
    dest_target: &TargetRef,
    req: &BackupRestoreRequest,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupRestorePrepared> {
    cancel.check()?;
    if req.reprovision && req.data_only {
        return Ok(BackupRestorePrepared::Refused {
            why: NoBackupRestore::ConflictingModes,
        });
    }

    ctx.tools().resolve(ToolId::Restic)?;
    ctx.tools().resolve(ToolId::Kubectl)?;
    if req.reprovision {
        ctx.tools().resolve(ToolId::Helm)?;
    }

    let source_access = match &req.source {
        BackupRepoSource::Cluster => match ClusterAccess::open(ctx, source_target, cancel) {
            Ok(acc) => Some(acc),
            Err(err) => {
                return Ok(BackupRestorePrepared::Refused {
                    why: NoBackupRestore::RepoOrCredsMissing {
                        detail: err.to_string(),
                    },
                });
            }
        },
        BackupRepoSource::Custom { .. } => ClusterAccess::open(ctx, source_target, cancel).ok(),
        BackupRepoSource::Local => None,
    };

    let resolved = resolve_repo_and_creds_with_context(
        ctx,
        source_target,
        source_access.as_ref(),
        &req.source,
        creds_input,
        cancel,
    );
    let (repo, creds, schedule_policy, snapshot) = match validate_restore_inputs(req, resolved) {
        Ok(ok) => ok,
        Err(why) => return Ok(BackupRestorePrepared::Refused { why }),
    };

    if req.reprovision {
        let up = match up_prepare(
            ctx,
            dest_target,
            UpOptions {
                server_type: req.server_type.clone(),
                ..UpOptions::default()
            },
            cancel,
        )? {
            UpPrepared::Refused { why } => {
                return Ok(BackupRestorePrepared::Refused {
                    why: NoBackupRestore::ReprovisionRefused {
                        detail: format_no_up(&why),
                    },
                });
            }
            UpPrepared::Ready {
                region,
                server_type,
                plan,
                ..
            } => (region, server_type, *plan),
        };
        let (region, server_type, up_plan) = up;
        let step_list: Vec<String> = restore_steps(RestoreMode::Reprovision, false)
            .into_iter()
            .map(step_label)
            .map(str::to_string)
            .collect();
        let sku_label = server_type.as_deref().unwrap_or("configured SKU");
        return Ok(BackupRestorePrepared::Ready {
            repo: repo.clone(),
            snapshot: snapshot.clone(),
            data_only: false,
            schedule_policy,
            steps: step_list,
            plan: Box::new(Plan {
                class: PlanClass::Destructive,
                title: format!("Reprovision & restore · {}", dest_target.name()),
                changes: vec![
                    PlannedChange {
                        kind: "ClusterReprovision".to_string(),
                        object: format!("{} ({region}, {sku_label})", dest_target.name()),
                        action: ChangeAction::Replace,
                        detail: Some(
                            "Provision fresh Hetzner Cloud node, fetch kubeconfig, and bootstrap PlatformStack"
                                .to_string(),
                        ),
                    },
                    PlannedChange {
                        kind: "ClusterRestore".to_string(),
                        object: format!("{} <- {repo} ({snapshot})", dest_target.name()),
                        action: ChangeAction::Replace,
                        detail: Some(
                            "Replay CRs, secrets, certs, and native data onto freshly provisioned cluster"
                                .to_string(),
                        ),
                    },
                ],
                payload: BackupRestorePayload {
                    target: dest_target.clone(),
                    repo,
                    creds,
                    snapshot,
                    data_only: false,
                    schedule_policy,
                    reprovision_up: Some(up_plan),
                },
            }),
        });
    }

    let _dest_access = ClusterAccess::open(ctx, dest_target, cancel)?;
    let step_list: Vec<String> = restore_steps(RestoreMode::IntoRunning, req.data_only)
        .into_iter()
        .map(step_label)
        .map(str::to_string)
        .collect();

    Ok(BackupRestorePrepared::Ready {
        repo: repo.clone(),
        snapshot: snapshot.clone(),
        data_only: req.data_only,
        schedule_policy,
        steps: step_list,
        plan: Box::new(Plan {
            class: PlanClass::Destructive,
            title: format!(
                "{} restore · {}",
                if req.data_only { "Data-only" } else { "Full" },
                dest_target.name()
            ),
            changes: vec![PlannedChange {
                kind: "ClusterRestore".to_string(),
                object: format!("{} <- {repo} ({snapshot})", dest_target.name()),
                action: ChangeAction::Replace,
                detail: Some(format!(
                    "Quiesce workloads, replay {}, and resume workloads",
                    if req.data_only {
                        "database/volume/redis/jetstream data only"
                    } else {
                        "CRs, secrets, certs, and native data"
                    }
                )),
            }],
            payload: BackupRestorePayload {
                target: dest_target.clone(),
                repo,
                creds,
                snapshot,
                data_only: req.data_only,
                schedule_policy,
                reprovision_up: None,
            },
        }),
    })
}

pub fn restore_prepare(
    access: &ClusterAccess,
    req: &BackupRestoreRequest,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<BackupRestorePrepared> {
    if req.reprovision && req.data_only {
        return Ok(BackupRestorePrepared::Refused {
            why: NoBackupRestore::ConflictingModes,
        });
    }
    if req.reprovision {
        let ctx = access_context(access)?;
        return restore_prepare_with_context(
            ctx,
            access.target(),
            access.target(),
            req,
            creds_input,
            cancel,
        );
    }

    let ctx = access_context(access)?;
    ctx.tools().resolve(ToolId::Restic)?;
    ctx.tools().resolve(ToolId::Kubectl)?;

    let resolved = resolve_target_repo_and_creds(access, &req.source, creds_input, cancel);
    let (repo, creds, schedule_policy, snapshot) = match validate_restore_inputs(req, resolved) {
        Ok(ok) => ok,
        Err(why) => return Ok(BackupRestorePrepared::Refused { why }),
    };

    let step_list: Vec<String> = restore_steps(RestoreMode::IntoRunning, req.data_only)
        .into_iter()
        .map(step_label)
        .map(str::to_string)
        .collect();

    Ok(BackupRestorePrepared::Ready {
        repo: repo.clone(),
        snapshot: snapshot.clone(),
        data_only: req.data_only,
        schedule_policy,
        steps: step_list,
        plan: Box::new(Plan {
            class: PlanClass::Destructive,
            title: format!(
                "{} restore · {}",
                if req.data_only { "Data-only" } else { "Full" },
                access.target().name()
            ),
            changes: vec![PlannedChange {
                kind: "ClusterRestore".to_string(),
                object: format!("{} <- {repo} ({snapshot})", access.target().name()),
                action: ChangeAction::Replace,
                detail: Some(format!(
                    "Quiesce workloads, replay {}, and resume workloads",
                    if req.data_only {
                        "database/volume/redis/jetstream data only"
                    } else {
                        "CRs, secrets, certs, and native data"
                    }
                )),
            }],
            payload: BackupRestorePayload {
                target: access.target().clone(),
                repo,
                creds,
                snapshot,
                data_only: req.data_only,
                schedule_policy,
                reprovision_up: None,
            },
        }),
    })
}

pub fn restore_execute_with_context(
    ctx: &Context,
    mut plan: Plan<BackupRestorePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupRestoreExecuted> {
    cancel.check()?;
    let target = plan.payload.target.clone();
    if let Some(up_plan) = plan.payload.reprovision_up.take() {
        let steps = restore_steps(RestoreMode::Reprovision, false);
        let total_steps = u32::try_from(steps.len()).unwrap_or(u32::MAX);
        reporter.report(Event::Stage {
            index: 1,
            total: total_steps,
            title: step_label(RestoreStep::Reprovision).to_string(),
        });
        let _ = up_execute(ctx, &target, up_plan, reporter, cancel)?;
        let live_access = ClusterAccess::open(ctx, &target, cancel)?;
        return run_restore_replay_steps(
            &live_access,
            plan.payload,
            &steps[1..],
            1,
            total_steps,
            reporter,
            cancel,
        );
    }
    let access = ClusterAccess::open(ctx, &target, cancel)?;
    restore_execute(&access, plan, reporter, cancel)
}

pub fn restore_execute(
    access: &ClusterAccess,
    plan: Plan<BackupRestorePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupRestoreExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Err(CoreError::from(CliError::Other(
            "plan target mismatch".to_string(),
        )));
    }
    let steps = restore_steps(RestoreMode::IntoRunning, payload.data_only);
    let total_steps = u32::try_from(steps.len()).unwrap_or(u32::MAX);
    run_restore_replay_steps(access, payload, &steps, 0, total_steps, reporter, cancel)
}

fn run_restore_replay_steps(
    access: &ClusterAccess,
    payload: BackupRestorePayload,
    steps: &[RestoreStep],
    step_offset: u32,
    total_steps: u32,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupRestoreExecuted> {
    let pass = payload
        .creds
        .passphrase()
        .ok_or_else(|| CoreError::from(CliError::Other("missing restic passphrase".into())))?
        .expose()
        .to_string();
    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, payload.creds.restic_env(), cancel);
    let k = CoreKubeExec::new(access, cancel);

    let restore_root = cli_core::owner_only::temp_dir("apprafter-restore-")
        .map_err(|e| CoreError::from(CliError::Other(format!("create restore tempdir: {e}"))))?;

    let mut data_dir: Option<PathBuf> = None;
    let mut manifest: Option<BackupManifest> = None;
    let mut resolved_snapshot_id = payload.snapshot.clone();
    let mut app_replicas: Vec<((String, String), i64)> = Vec::new();
    let mut suspended_argo: Vec<(String, String)> = Vec::new();
    let mut certs_restored: usize = 0;
    let mut warnings: Vec<String> = Vec::new();
    let mut schedule_note = if payload.data_only {
        "Data-only restore leaves existing backup schedule untouched.".to_string()
    } else {
        match payload.schedule_policy {
            RestoreSchedulePolicy::Keep => "Replayed source backup schedule enabled.".to_string(),
            RestoreSchedulePolicy::Discard => {
                "Replayed source backup schedule with enabled=false.".to_string()
            }
        }
    };

    for (idx, step) in steps.iter().enumerate() {
        if cancel.is_cancelled() {
            let _ = k.cleanup_helpers();
            emit_interrupted_note(reporter, payload.data_only, &app_replicas);
            return Err(CoreError::Cancelled);
        }
        reporter.report(Event::Stage {
            index: step_offset + u32::try_from(idx + 1).unwrap_or(total_steps),
            total: total_steps,
            title: step_label(*step).to_string(),
        });

        let step_res: CoreResult<()> = (|| match step {
            RestoreStep::Reprovision => Ok(()),
            RestoreStep::RestoreArtifact => {
                let this_uid = read_cluster_uid(access.kube(), cancel).ok();
                let listing = runner
                    .run_stdout(&restic_snapshots_argv(&payload.repo), &pass)
                    .map_err(CoreError::from)?;
                let run = resolve_run_snapshots(&listing, &payload.snapshot, this_uid.as_deref())
                    .map_err(|msg| CoreError::from(CliError::Other(msg)))?;
                resolved_snapshot_id = run.commit.clone();
                if !run.passed_over.is_empty() {
                    warnings.push(format!(
                        "Resolved `{}` to latest complete snapshot {} (passed over {} newer unfinished run(s)).",
                        payload.snapshot,
                        &run.commit[..run.commit.len().min(8)],
                        run.passed_over.len()
                    ));
                }
                let argv = restic_restore_argv(
                    &payload.repo,
                    &run.commit,
                    &restore_root.path().to_string_lossy(),
                );
                runner.run(&argv, &pass).map_err(CoreError::from)?;
                let dd = find_data_dir(restore_root.path())?;
                for claim_snap in &run.claims {
                    cancel.check()?;
                    let claim_root = cli_core::owner_only::temp_dir("apprafter-restore-claim-")
                        .map_err(|e| {
                            CoreError::from(CliError::Other(format!(
                                "temp dir for sequential claim: {e}"
                            )))
                        })?;
                    let c_argv = restic_restore_argv(
                        &payload.repo,
                        claim_snap,
                        &claim_root.path().to_string_lossy(),
                    );
                    runner.run(&c_argv, &pass).map_err(CoreError::from)?;
                    if let Some(src) = find_claim_data_dir(claim_root.path()) {
                        merge_data_tree(&src, &dd)?;
                    }
                }
                let m = read_backup_manifest(&dd)?;
                if m.manifest_version > MANIFEST_VERSION_CURRENT {
                    return Err(CoreError::from(CliError::Other(format!(
                        "snapshot manifestVersion {} exceeds supported {}",
                        m.manifest_version, MANIFEST_VERSION_CURRENT
                    ))));
                }
                data_dir = Some(dd);
                manifest = Some(m);
                Ok(())
            }
            RestoreStep::ApplyImportedCerts => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let certs = read_imported_certs(dd)?;
                certs_restored = certs.len();
                for cert in &certs {
                    apply_restore_cr(access, cert, cancel)?;
                }
                Ok(())
            }
            RestoreStep::ApplyPlatformStack => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let crs = read_crs(dd)?;
                if let Some(ps) = crs.iter().find(|c| c.kind == "PlatformStack") {
                    let keep = matches!(payload.schedule_policy, RestoreSchedulePolicy::Keep);
                    let mut body = ps.cr.clone();
                    let was_enabled = body
                        .pointer("/spec/backup/enabled")
                        .and_then(Value::as_bool)
                        == Some(true);
                    if was_enabled && !keep {
                        if let Some(b) = body
                            .pointer_mut("/spec/backup")
                            .and_then(Value::as_object_mut)
                        {
                            b.insert("enabled".to_string(), Value::Bool(false));
                        }
                        schedule_note = "Replayed source backup configuration with enabled=false (use `backup set enabled true` to turn it back on).".to_string();
                    } else if was_enabled && keep {
                        schedule_note =
                            "Inherited source backup schedule enabled on this cluster.".to_string();
                    } else {
                        schedule_note =
                            "Source PlatformStack had no active backup schedule.".to_string();
                    }
                    apply_restore_cr(access, &body, cancel)?;
                }
                Ok(())
            }
            RestoreStep::EnsureNamespaces => {
                let m = manifest.as_ref().ok_or_else(missing_manifest)?;
                let mut ns_set = BTreeSet::new();
                for ns in m.namespaces.iter().chain(m.secret_namespaces.iter()) {
                    if !ns.is_empty() {
                        ns_set.insert(ns.clone());
                    }
                }
                for ns in ns_set {
                    let obj = json!({
                        "apiVersion": "v1",
                        "kind": "Namespace",
                        "metadata": { "name": ns }
                    });
                    apply_restore_cr(access, &obj, cancel)?;
                }
                Ok(())
            }
            RestoreStep::ApplySourceCredentials => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let crs = read_crs(dd)?;
                let scs: Vec<&LoadedCr> = crs
                    .iter()
                    .filter(|c| c.kind == "SourceCredential")
                    .collect();
                if scs.is_empty() {
                    return Ok(());
                }
                let cert_pem = fetch_target_cert_pem(access, cancel)?;
                let pub_key = public_key_from_cert_pem(&cert_pem).map_err(CoreError::from)?;
                let sc_dir = dd.join("secrets").join("sourcecred");
                for sc in scs {
                    apply_restore_cr(access, &sc.cr, cancel)?;
                    for (ns, name, path) in sourcecred_material_files(&sc.cr, &sc_dir) {
                        let (data, secret_type) = read_secret_file(&path)?;
                        let sealed = build_sealed_secret(&pub_key, &ns, &name, &data, &secret_type)
                            .map_err(CoreError::from)?;
                        apply_restore_cr(access, &sealed, cancel)?;
                    }
                }
                Ok(())
            }
            RestoreStep::ApplyAppsGated => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let crs = read_crs(dd)?;
                for sv in crs.iter().filter(|c| c.kind == "SharedVolume") {
                    apply_restore_cr(access, &sv.cr, cancel)?;
                }
                for app in crs.iter().filter(|c| c.kind == "Application") {
                    let ns = cr_str(&app.cr, "/metadata/namespace", "");
                    let name = cr_str(&app.cr, "/metadata/name", "");
                    let reps = app
                        .cr
                        .pointer("/spec/base/replicas")
                        .and_then(Value::as_i64)
                        .unwrap_or(1);
                    app_replicas.push(((ns, name), reps));
                    let gated = zero_replicas(&app.cr);
                    apply_restore_cr(access, &gated, cancel)?;
                }
                for argo in crs.iter().filter(|c| c.kind == "ArgoApplication") {
                    let ns = cr_str(&argo.cr, "/metadata/namespace", "argocd");
                    let name = cr_str(&argo.cr, "/metadata/name", "");
                    if !suspended_argo.contains(&(ns.clone(), name.clone())) {
                        suspended_argo.push((ns, name));
                    }
                    let stripped = strip_argo_automated(&argo.cr);
                    apply_restore_cr(access, &stripped, cancel)?;
                }
                Ok(())
            }
            RestoreStep::WaitClaimsBound => {
                let m = manifest.as_ref().ok_or_else(missing_manifest)?;
                wait_claims_bound(access, m, cancel)
            }
            RestoreStep::SuspendWorkloads => {
                let m = manifest.as_ref().ok_or_else(missing_manifest)?;
                suspend_workloads(access, m, &mut app_replicas, &mut suspended_argo, cancel)
            }
            RestoreStep::LoadData => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let m = manifest.as_ref().ok_or_else(missing_manifest)?;
                load_all_data(access, &k, dd, m, reporter, cancel)
            }
            RestoreStep::ReSealUserSecrets => {
                let dd = data_dir.as_ref().ok_or_else(missing_data_dir)?;
                let files = discover_user_secret_files(&dd.join("secrets"));
                if files.is_empty() {
                    return Ok(());
                }
                let cert_pem = fetch_target_cert_pem(access, cancel)?;
                let pub_key = public_key_from_cert_pem(&cert_pem).map_err(CoreError::from)?;
                for (ns, name, path) in files {
                    let (data, secret_type) = read_secret_file(&path)?;
                    let sealed = build_sealed_secret(&pub_key, &ns, &name, &data, &secret_type)
                        .map_err(CoreError::from)?;
                    apply_restore_cr(access, &sealed, cancel)?;
                }
                Ok(())
            }
            RestoreStep::ResumeWorkloads => {
                resume_workloads(access, &app_replicas, &suspended_argo, cancel)
            }
        })();

        if let Err(err) = step_res {
            let _ = k.cleanup_helpers();
            if cancel.is_cancelled() || matches!(err, CoreError::Cancelled) {
                emit_interrupted_note(reporter, payload.data_only, &app_replicas);
                return Err(CoreError::Cancelled);
            }
            return Err(err);
        }
    }

    let namespaces = manifest.map(|m| m.namespaces).unwrap_or_default();

    Ok(BackupRestoreExecuted::Restored {
        repo: payload.repo,
        snapshot_id: resolved_snapshot_id,
        data_only: payload.data_only,
        namespaces,
        apps_resumed: app_replicas.len(),
        certs_restored,
        schedule_note,
        warnings,
    })
}

fn step_label(step: RestoreStep) -> &'static str {
    match step {
        RestoreStep::Reprovision => "Reprovision target",
        RestoreStep::RestoreArtifact => "Fetch & unpack backup snapshot",
        RestoreStep::ApplyImportedCerts => "Restore imported TLS certificates",
        RestoreStep::ApplyPlatformStack => "Apply PlatformStack configuration",
        RestoreStep::EnsureNamespaces => "Ensure target namespaces",
        RestoreStep::ApplySourceCredentials => "Restore & re-seal SourceCredentials",
        RestoreStep::ApplyAppsGated => "Apply Applications gated (replicas=0)",
        RestoreStep::WaitClaimsBound => "Wait for ResourceClaims ready",
        RestoreStep::SuspendWorkloads => "Suspend workloads for data-only load",
        RestoreStep::LoadData => "Load database, volume, Redis & JetStream data",
        RestoreStep::ReSealUserSecrets => "Re-seal user Secrets",
        RestoreStep::ResumeWorkloads => "Resume workloads",
    }
}

fn emit_interrupted_note(
    reporter: &dyn Reporter,
    data_only: bool,
    app_replicas: &[((String, String), i64)],
) {
    if app_replicas.is_empty() {
        return;
    }
    let names: Vec<String> = app_replicas
        .iter()
        .map(|((ns, name), _)| format!("{ns}/{name}"))
        .collect();
    let hint = if data_only {
        format!(
            "Restore stopped while workloads were suspended: {} (pre-restore replica counts saved in {PRE_RESTORE_REPLICAS_ANNOTATION}). Re-run restore to resume.",
            names.join(", ")
        )
    } else {
        format!(
            "Restore stopped while workloads were gated at 0 replicas: {}. Re-run restore to complete and resume.",
            names.join(", ")
        )
    };
    reporter.report(Event::Warning { message: hint });
}

fn missing_data_dir() -> CoreError {
    CoreError::from(CliError::Other(
        "internal: restore artifact data directory unavailable".to_string(),
    ))
}

fn missing_manifest() -> CoreError {
    CoreError::from(CliError::Other(
        "internal: restore manifest unavailable".to_string(),
    ))
}

fn apply_restore_cr(
    access: &ClusterAccess,
    manifest: &Value,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let transport = access.kube().backup_transport().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "kubernetes backup transport unavailable".to_string(),
        ))
    })?;
    match transport.apply_server_side_restore(manifest, cancel)? {
        KubeDataApplied::Applied => Ok(()),
        KubeDataApplied::Refused { kind } => Err(CoreError::Kube {
            kind,
            detail: "restore apply refused by apiserver".to_string(),
        }),
        KubeDataApplied::Unknown => Err(CoreError::Kube {
            kind: crate::kube::KubeErrorKind::Other,
            detail: "restore apply outcome unknown".to_string(),
        }),
    }
}

fn fetch_target_cert_pem(access: &ClusterAccess, cancel: &CancellationToken) -> CoreResult<String> {
    let data_writes = access.kube().data_writes().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "data write transport unavailable".to_string(),
        ))
    })?;
    match data_writes.get_raw_text(&controller_cert_raw_path(), cancel)? {
        Ok(p) => Ok(p),
        Err((kind, detail)) => Err(CoreError::Kube { kind, detail }),
    }
}

fn wait_claims_bound(
    access: &ClusterAccess,
    manifest: &BackupManifest,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    for claim in manifest
        .resources
        .iter()
        .filter(|r| r.kind == "ResourceClaim")
    {
        let mut attempts = 0u32;
        loop {
            cancel.check()?;
            attempts += 1;
            let obj = access.kube().get(
                &KubeGet {
                    resource: "resourceclaims.apprafter.io",
                    name: Some(&claim.name),
                    scope: KubeScope::Namespace(&claim.namespace),
                },
                cancel,
            )?;
            let ready = obj
                .as_ref()
                .and_then(|c| c.pointer("/status/ready"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if ready {
                break;
            }
            if attempts >= CLAIM_READY_ATTEMPTS {
                return Err(CoreError::from(CliError::Other(format!(
                    "ResourceClaim {}/{} did not become ready during restore",
                    claim.namespace, claim.name
                ))));
            }
            thread::sleep(CLAIM_READY_BACKOFF);
        }
    }
    Ok(())
}

fn suspend_workloads(
    access: &ClusterAccess,
    manifest: &BackupManifest,
    app_replicas: &mut Vec<((String, String), i64)>,
    suspended_argo: &mut Vec<(String, String)>,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let mut ns_set = BTreeSet::new();
    for r in manifest
        .resources
        .iter()
        .filter(|r| r.kind == "ResourceClaim" && !r.no_data)
    {
        if !r.namespace.is_empty() {
            ns_set.insert(r.namespace.clone());
        }
    }
    let transport = access.kube().backup_transport().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "kubernetes backup transport unavailable".to_string(),
        ))
    })?;
    let all_argo = access
        .kube()
        .list(
            &KubeList {
                resource: "applications.argoproj.io",
                selector: "apprafter.io/managed-by=apprafter",
                scope: KubeScope::AllNamespaces,
            },
            cancel,
        )
        .unwrap_or_default();

    for ns in ns_set {
        let apps = access.kube().list(
            &KubeList {
                resource: "applications.apprafter.io",
                selector: "",
                scope: KubeScope::Namespace(&ns),
            },
            cancel,
        )?;
        for app in apps {
            cancel.check()?;
            let name = cr_str(&app, "/metadata/name", "");
            if name.is_empty() {
                continue;
            }
            let replicas = app
                .pointer("/metadata/annotations")
                .and_then(Value::as_object)
                .and_then(|a| a.get(PRE_RESTORE_REPLICAS_ANNOTATION))
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or_else(|| {
                    app.pointer("/spec/base/replicas")
                        .and_then(Value::as_i64)
                        .unwrap_or(1)
                });
            for argo in &all_argo {
                let target_ns = argo
                    .pointer("/spec/destination/namespace")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let argo_ns = cr_str(argo, "/metadata/namespace", "argocd");
                let argo_name = cr_str(argo, "/metadata/name", "");
                if target_ns == ns
                    && (argo_name == name || argo_name.starts_with(&format!("{name}-")))
                {
                    if !suspended_argo.contains(&(argo_ns.clone(), argo_name.clone())) {
                        let _ = transport.merge_patch_namespaced(
                            "applications.argoproj.io",
                            &argo_ns,
                            &argo_name,
                            &json!({"spec":{"syncPolicy":{"automated":null}}}),
                            cancel,
                        )?;
                        suspended_argo.push((argo_ns, argo_name));
                    }
                }
            }
            if !app_replicas
                .iter()
                .any(|((n, a), _)| n == &ns && a == &name)
            {
                app_replicas.push(((ns.clone(), name.clone()), replicas));
            }
            let patch = json!({
                "metadata": {
                    "annotations": {
                        PRE_RESTORE_REPLICAS_ANNOTATION: replicas.to_string()
                    }
                },
                "spec": { "base": { "replicas": 0 } }
            });
            let _ = transport.merge_patch_namespaced(
                "applications.apprafter.io",
                &ns,
                &name,
                &patch,
                cancel,
            )?;
        }
    }
    Ok(())
}

fn resume_workloads(
    access: &ClusterAccess,
    app_replicas: &[((String, String), i64)],
    suspended_argo: &[(String, String)],
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let transport = access.kube().backup_transport().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "kubernetes backup transport unavailable".to_string(),
        ))
    })?;
    for ((ns, name), reps) in app_replicas {
        cancel.check()?;
        let patch = json!({
            "metadata": {
                "annotations": {
                    PRE_RESTORE_REPLICAS_ANNOTATION: null
                }
            },
            "spec": { "base": { "replicas": reps } }
        });
        let _ = transport.merge_patch_namespaced(
            "applications.apprafter.io",
            ns,
            name,
            &patch,
            cancel,
        )?;
    }
    for (argo_ns, argo_name) in suspended_argo {
        cancel.check()?;
        let patch = json!({"spec":{"syncPolicy":{"automated":{"prune":true,"selfHeal":true}}}});
        let _ = transport.merge_patch_namespaced(
            "applications.argoproj.io",
            argo_ns,
            argo_name,
            &patch,
            cancel,
        )?;
    }
    Ok(())
}

fn load_all_data(
    access: &ClusterAccess,
    k: &CoreKubeExec<'_>,
    data_dir: &Path,
    manifest: &BackupManifest,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let transport = access.kube().backup_transport().ok_or_else(|| {
        CoreError::from(CliError::Other(
            "kubernetes backup transport unavailable".to_string(),
        ))
    })?;
    let keep_alive = read_helper_keep_alive(k).map_err(CoreError::from)?;

    // 1. PostgreSQL dumps
    let pg_dumps = discover_pg_dumps(data_dir);
    if !pg_dumps.is_empty() {
        let mut pg_ns: Vec<String> = pg_dumps.iter().map(|(ns, _, _)| ns.clone()).collect();
        pg_ns.dedup();
        let pg_image = pg_helper_image(first_cnpg_image(k, &pg_ns).as_deref());
        for (ns, claim, dump_path) in pg_dumps {
            cancel.check()?;
            let secret =
                resolve_claim_field(access, &ns, &claim, "/status/connectionSecretRef", cancel)?;
            let sec_data = read_secret_map(access, &ns, &secret, cancel)?;
            let user = secret_utf8(&sec_data, &ns, &secret, "user")?;
            let host = secret_utf8(&sec_data, &ns, &secret, "host")?;
            let port = secret_utf8(&sec_data, &ns, &secret, "port")?;
            let db = secret_utf8(&sec_data, &ns, &secret, "db")?;
            let _ = secret_utf8(&sec_data, &ns, &secret, PG_CONNECTION_PASSWORD_KEY)?;
            let pod_name = truncate_pod_name(&format!("ld-pg-{claim}"));
            let spec = pg_helper_pod_spec(
                &pod_name,
                &ns,
                &pg_image,
                SecretKey {
                    secret: &secret,
                    key: PG_CONNECTION_PASSWORD_KEY,
                },
                keep_alive,
            );
            k.apply_and_wait_pod_ready(&spec).map_err(CoreError::from)?;
            let probe_res =
                wait_pg_reachable(transport, &pod_name, &ns, &host, &port, &user, &db, cancel);
            if let Err(e) = probe_res {
                k.delete_pod_best_effort(&pod_name, &ns);
                return Err(e);
            }
            let argv = [
                "pg_restore",
                "--no-owner",
                "--clean",
                "--if-exists",
                "-h",
                &host,
                "-p",
                &port,
                "-U",
                &user,
                "-d",
                &db,
            ];
            let load_res =
                transport.exec_stream_from_file(&pod_name, &ns, &argv, &dump_path, cancel);
            k.delete_pod_best_effort(&pod_name, &ns);
            load_res?;
            reporter.report(Event::Notice {
                message: format!("Restored PostgreSQL claim {ns}/{claim}"),
            });
        }
    }

    // 2. Volume tars
    for (ns, claim, tar_path) in discover_nested_artifacts(data_dir, "volumes", "data.tar") {
        cancel.check()?;
        let pvc = resolve_claim_field(access, &ns, &claim, "/status/volumeClaimRef", cancel)?;
        let pod_name = truncate_pod_name(&format!("ld-vol-{claim}"));
        let spec = volume_pod_spec(&pod_name, &ns, VOLUME_IMAGE, &pvc, false, keep_alive);
        k.apply_and_wait_pod_ready(&spec).map_err(CoreError::from)?;
        let res = transport.exec_stream_from_file(
            &pod_name,
            &ns,
            &["tar", "x", "-C", "/data"],
            &tar_path,
            cancel,
        );
        k.delete_pod_best_effort(&pod_name, &ns);
        res?;
        reporter.report(Event::Notice {
            message: format!("Restored volume claim {ns}/{claim}"),
        });
    }

    // 3. Redis (Dragonfly) snapshots
    let mut done_redis = BTreeSet::new();
    const DFLY_LOAD_SCRIPT: &str = "set -e; \
     rm -rf /tmp/dfly-restore; mkdir -p /tmp/dfly-restore; \
     tar x -C /tmp/dfly-restore; \
     SNAP=$(ls -t /tmp/dfly-restore/*-summary.dfs 2>/dev/null | head -n1); \
     [ -n \"$SNAP\" ] || { echo 'no snapshot summary found in dump.tar' >&2; exit 1; }; \
     PASS_FILE=\"${APPRAFTER_DFLY_PASS_FILE:-/run/redis-pass/password}\"; \
     PASS=$(cat \"$PASS_FILE\" 2>/dev/null || true); \
     redis-cli -a \"$PASS\" DFLY LOAD \"$SNAP\" >/dev/null";
    for (ns, claim, tar_path) in discover_nested_artifacts(data_dir, "redis", "dump.tar") {
        cancel.check()?;
        let instance = resolve_claim_field(access, &ns, &claim, "/status/instance", cancel)?;
        if !done_redis.insert(instance.clone()) {
            continue;
        }
        let pod_name = format!("{instance}-0");
        transport.exec_stream_from_file(
            &pod_name,
            &APPRAFTER_SYSTEM_NAMESPACE,
            &["sh", "-c", DFLY_LOAD_SCRIPT],
            &tar_path,
            cancel,
        )?;
        reporter.report(Event::Notice {
            message: format!("Restored Redis instance {instance}"),
        });
    }

    // 4. JetStream streams
    let js_artifacts = discover_stream_artifacts(data_dir);
    if !js_artifacts.is_empty() {
        let mut by_claim: BTreeMap<(String, String), Vec<(String, PathBuf)>> = BTreeMap::new();
        for (ns, claim, stream, path) in js_artifacts {
            by_claim
                .entry((ns, claim))
                .or_default()
                .push((stream, path));
        }
        for ((ns, claim), streams) in by_claim {
            cancel.check()?;
            let secret =
                resolve_claim_field(access, &ns, &claim, "/status/connectionSecretRef", cancel)?;
            let sec_data = read_secret_map(access, &ns, &secret, cancel)?;
            let host = secret_utf8(&sec_data, &ns, &secret, "host")?;
            let port = secret_utf8(&sec_data, &ns, &secret, "port")?;
            let nats_ns = nats_namespace_of_host(&host).ok_or_else(|| {
                CoreError::from(CliError::Other(format!(
                    "cannot determine NATS namespace from host '{host}'"
                )))
            })?;
            let mgr_secret = mgr_secret_name(&ns);
            let pod_name = jetstream_helper_pod_name("rs-js", &ns, &claim, None);
            let spec = nats_pod_spec(
                &pod_name,
                &nats_ns,
                JETSTREAM_IMAGE,
                &format!("nats://{host}:{port}"),
                SecretKey {
                    secret: &mgr_secret,
                    key: NATS_MGR_USER_KEY,
                },
                SecretKey {
                    secret: &mgr_secret,
                    key: NATS_MGR_PASSWORD_KEY,
                },
                keep_alive,
            );
            k.apply_and_wait_pod_ready(&spec).map_err(CoreError::from)?;
            for (stream, path) in streams {
                let q = shell_single_quote(&stream);
                let script = format!(
                    "set -e; rm -rf /tmp/bk; mkdir -p /tmp/bk; tar x -C /tmp/bk; nats stream rm {q} -f >/dev/null 2>&1 || true; nats stream restore /tmp/bk --no-progress"
                );
                if let Err(e) = transport.exec_stream_from_file(
                    &pod_name,
                    &nats_ns,
                    &["sh", "-c", &script],
                    &path,
                    cancel,
                ) {
                    k.delete_pod_best_effort(&pod_name, &nats_ns);
                    return Err(e);
                }
            }
            k.delete_pod_best_effort(&pod_name, &nats_ns);
            reporter.report(Event::Notice {
                message: format!("Restored JetStream claim {ns}/{claim}"),
            });
        }
    }

    let _ = manifest;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn wait_pg_reachable(
    transport: &dyn crate::kube::KubeBackup,
    pod: &str,
    ns: &str,
    host: &str,
    port: &str,
    user: &str,
    db: &str,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let mut last_err = String::new();
    for attempt in 0..PG_REACHABLE_ATTEMPTS {
        cancel.check()?;
        match transport.exec_probe(
            pod,
            ns,
            &[
                "psql", "-h", host, "-p", port, "-U", user, "-d", db, "-tAc", "SELECT 1",
            ],
            cancel,
        )? {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
        if attempt + 1 < PG_REACHABLE_ATTEMPTS {
            thread::sleep(PG_REACHABLE_BACKOFF);
        }
    }
    Err(CoreError::from(CliError::Other(format!(
        "pg database {db} on {host}:{port} not reachable during restore: {}",
        last_err.trim()
    ))))
}

fn resolve_claim_field(
    access: &ClusterAccess,
    ns: &str,
    claim: &str,
    pointer: &str,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    let obj = access
        .kube()
        .get(
            &KubeGet {
                resource: "resourceclaims.apprafter.io",
                name: Some(claim),
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        )?
        .ok_or_else(|| {
            CoreError::from(CliError::Other(format!(
                "claim {ns}/{claim} not found during data restore"
            )))
        })?;
    obj.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            CoreError::from(CliError::Other(format!(
                "claim {ns}/{claim} missing field {pointer}"
            )))
        })
}

fn read_secret_map(
    access: &ClusterAccess,
    ns: &str,
    secret_name: &str,
    cancel: &CancellationToken,
) -> CoreResult<BTreeMap<String, Vec<u8>>> {
    let obj = access
        .kube()
        .get(
            &KubeGet {
                resource: "secret",
                name: Some(secret_name),
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        )?
        .ok_or_else(|| {
            CoreError::from(CliError::Other(format!(
                "connection Secret {ns}/{secret_name} not found"
            )))
        })?;
    let mut out = BTreeMap::new();
    if let Some(data) = obj.pointer("/data").and_then(Value::as_object) {
        for (k, v) in data {
            if let Some(b64) = v.as_str() {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                    out.insert(k.clone(), bytes);
                }
            }
        }
    }
    Ok(out)
}

fn secret_utf8(
    map: &BTreeMap<String, Vec<u8>>,
    ns: &str,
    secret: &str,
    key: &str,
) -> CoreResult<String> {
    map.get(key)
        .and_then(|b| String::from_utf8(b.clone()).ok())
        .ok_or_else(|| {
            CoreError::from(CliError::Other(format!(
                "Secret {ns}/{secret} missing or invalid UTF-8 key '{key}'"
            )))
        })
}

// ---------------------------------------------------------------------------
// On-disk restored artifact readers
// ---------------------------------------------------------------------------

struct LoadedCr {
    kind: String,
    cr: Value,
}

fn find_data_dir(restore_root: &Path) -> CoreResult<PathBuf> {
    fn search(dir: &Path) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut subdirs = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                subdirs.push(p);
            } else if p.file_name().and_then(|n| n.to_str()) == Some("manifest.json") {
                return Some(dir.to_path_buf());
            }
        }
        for sd in subdirs {
            if let Some(found) = search(&sd) {
                return Some(found);
            }
        }
        None
    }
    search(restore_root).ok_or_else(|| {
        CoreError::from(CliError::Other(format!(
            "restored snapshot under {} has no manifest.json",
            restore_root.display()
        )))
    })
}

fn find_claim_data_dir(claim_root: &Path) -> Option<PathBuf> {
    fn search(dir: &Path) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut subdirs = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if matches!(name, "pg" | "volumes" | "redis" | "jetstream") {
                    return Some(dir.to_path_buf());
                }
                subdirs.push(p);
            }
        }
        for sd in subdirs {
            if let Some(found) = search(&sd) {
                return Some(found);
            }
        }
        None
    }
    search(claim_root)
}

fn merge_data_tree(src: &Path, dst: &Path) -> CoreResult<()> {
    fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy_dir(&entry.path(), &target)?;
            } else {
                std::fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }
    copy_dir(src, dst)
        .map_err(|e| CoreError::from(CliError::Other(format!("merge claim snapshot: {e}"))))
}

fn read_backup_manifest(data_dir: &Path) -> CoreResult<BackupManifest> {
    let body = std::fs::read(data_dir.join("manifest.json"))
        .map_err(|e| CoreError::from(CliError::Other(format!("read manifest.json: {e}"))))?;
    serde_json::from_slice(&body)
        .map_err(|e| CoreError::from(CliError::Other(format!("parse manifest.json: {e}"))))
}

fn read_crs(data_dir: &Path) -> CoreResult<Vec<LoadedCr>> {
    let crs_dir = data_dir.join("crs");
    let Ok(entries) = std::fs::read_dir(&crs_dir) else {
        return Ok(Vec::new());
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let kind = stem.split('-').nth(1).unwrap_or("").to_string();
        let body = std::fs::read(&path).map_err(|e| {
            CoreError::from(CliError::Other(format!("read CR {}: {e}", path.display())))
        })?;
        let mut cr: Value = serde_json::from_slice(&body).map_err(|e| {
            CoreError::from(CliError::Other(format!("parse CR {}: {e}", path.display())))
        })?;
        stamp_cr_type(&mut cr, &kind);
        out.push(LoadedCr { kind, cr });
    }
    Ok(out)
}

fn stamp_cr_type(cr: &mut Value, kind_tag: &str) {
    let (api, kind) = match kind_tag {
        "ArgoApplication" => ("argoproj.io/v1alpha1", "Application"),
        "Application" | "PlatformStack" | "SharedVolume" | "SourceCredential" => {
            ("apprafter.io/v1alpha1", kind_tag)
        }
        _ => return,
    };
    if let Some(obj) = cr.as_object_mut() {
        obj.entry("apiVersion")
            .or_insert_with(|| Value::String(api.to_string()));
        obj.entry("kind")
            .or_insert_with(|| Value::String(kind.to_string()));
    }
}

fn read_imported_certs(data_dir: &Path) -> CoreResult<Vec<Value>> {
    let dir = data_dir.join(backup_core::engine::CERTS_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let body = std::fs::read(&path).map_err(|e| {
            CoreError::from(CliError::Other(format!(
                "read cert {}: {e}",
                path.display()
            )))
        })?;
        let mut cert: Value = serde_json::from_slice(&body).map_err(|e| {
            CoreError::from(CliError::Other(format!(
                "parse cert {}: {e}",
                path.display()
            )))
        })?;
        if let Some(obj) = cert.as_object_mut() {
            obj.entry("apiVersion").or_insert_with(|| json!("v1"));
            obj.entry("kind").or_insert_with(|| json!("Secret"));
        }
        out.push(cert);
    }
    Ok(out)
}

fn read_secret_file(path: &Path) -> CoreResult<(BTreeMap<String, Vec<u8>>, String)> {
    let body = std::fs::read(path).map_err(|e| {
        CoreError::from(CliError::Other(format!(
            "read secret {}: {e}",
            path.display()
        )))
    })?;
    let envelope: Value = serde_json::from_slice(&body).map_err(|e| {
        CoreError::from(CliError::Other(format!(
            "parse secret {}: {e}",
            path.display()
        )))
    })?;
    let (secret_type, data_map) =
        if let Some(data_obj) = envelope.get("data").and_then(Value::as_object) {
            let t = envelope
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("Opaque")
                .to_string();
            let mut map = BTreeMap::new();
            for (k, v) in data_obj {
                map.insert(k.clone(), v.as_str().unwrap_or("").to_string());
            }
            (t, map)
        } else {
            let flat: BTreeMap<String, String> = serde_json::from_value(envelope).map_err(|e| {
                CoreError::from(CliError::Other(format!(
                    "parse legacy secret {}: {e}",
                    path.display()
                )))
            })?;
            ("Opaque".to_string(), flat)
        };
    let mut data = BTreeMap::new();
    for (k, b64) in data_map {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| CoreError::from(CliError::Other(format!("decode secret key {k}: {e}"))))?;
        data.insert(k, bytes);
    }
    Ok((data, secret_type))
}

fn sourcecred_material_files(sc: &Value, sourcecred_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let own_ns = sc
        .pointer("/metadata/namespace")
        .and_then(Value::as_str)
        .unwrap_or(APPRAFTER_SYSTEM_NAMESPACE);
    let mut refs = Vec::new();
    for ptr in [
        "/spec/git/backend/sealedSecretRef",
        "/spec/registry/backend/sealedSecretRef",
    ] {
        if let Some(r) = sc.pointer(ptr) {
            if let Some(name) = r.get("name").and_then(Value::as_str) {
                let ns = r
                    .get("namespace")
                    .and_then(Value::as_str)
                    .unwrap_or(own_ns)
                    .to_string();
                refs.push((ns, name.to_string()));
            }
        }
    }
    refs.sort();
    refs.dedup();
    refs.into_iter()
        .map(|(ns, name)| {
            (
                ns,
                name.clone(),
                sourcecred_dir.join(format!("{name}.json")),
            )
        })
        .filter(|(_, _, p)| p.exists())
        .collect()
}

fn discover_user_secret_files(secrets_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(secrets_dir) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let ns_path = ns_entry.path();
        let ns = ns_entry.file_name().to_string_lossy().into_owned();
        if !ns_path.is_dir() || ns == "sourcecred" {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&ns_path) else {
            continue;
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().and_then(|s| s.to_str()) == Some("json") {
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    out.push((ns.clone(), name.to_string(), path));
                }
            }
        }
    }
    out.sort();
    out
}

fn discover_pg_dumps(data_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(data_dir.join("pg")) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let ns_path = ns_entry.path();
        if !ns_path.is_dir() {
            continue;
        }
        let ns = ns_entry.file_name().to_string_lossy().into_owned();
        let Ok(files) = std::fs::read_dir(&ns_path) else {
            continue;
        };
        for path in files.flatten().map(|e| e.path()) {
            if path.extension().and_then(|s| s.to_str()) == Some("dump") {
                if let Some(claim) = path.file_stem().and_then(|s| s.to_str()) {
                    out.push((ns.clone(), claim.to_string(), path));
                }
            }
        }
    }
    out.sort();
    out
}

fn discover_nested_artifacts(
    data_dir: &Path,
    kind: &str,
    file: &str,
) -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(data_dir.join(kind)) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let ns_path = ns_entry.path();
        if !ns_path.is_dir() {
            continue;
        }
        let ns = ns_entry.file_name().to_string_lossy().into_owned();
        let Ok(name_entries) = std::fs::read_dir(&ns_path) else {
            continue;
        };
        for name_entry in name_entries.flatten() {
            let dir = name_entry.path();
            let payload = dir.join(file);
            if dir.is_dir() && payload.exists() {
                out.push((
                    ns.clone(),
                    name_entry.file_name().to_string_lossy().into_owned(),
                    payload,
                ));
            }
        }
    }
    out.sort();
    out
}

fn discover_stream_artifacts(data_dir: &Path) -> Vec<(String, String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(data_dir.join("jetstream")) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let ns_path = ns_entry.path();
        if !ns_path.is_dir() {
            continue;
        }
        let ns = ns_entry.file_name().to_string_lossy().into_owned();
        let Ok(claim_entries) = std::fs::read_dir(&ns_path) else {
            continue;
        };
        for claim_entry in claim_entries.flatten() {
            let claim_dir = claim_entry.path();
            if !claim_dir.is_dir() {
                continue;
            }
            let claim = claim_entry.file_name().to_string_lossy().into_owned();
            let Ok(files) = std::fs::read_dir(&claim_dir) else {
                continue;
            };
            for file in files.flatten().map(|e| e.path()) {
                if file.extension().and_then(|s| s.to_str()) == Some("tar") {
                    if let Some(stream) = file.file_stem().and_then(|s| s.to_str()) {
                        out.push((ns.clone(), claim.clone(), stream.to_string(), file));
                    }
                }
            }
        }
    }
    out.sort();
    out
}

fn cr_str(cr: &Value, pointer: &str, default: &str) -> String {
    cr.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

fn zero_replicas(app: &Value) -> Value {
    let mut out = app.clone();
    if let Some(base) = out.pointer_mut("/spec/base").and_then(Value::as_object_mut) {
        base.insert("replicas".to_string(), Value::from(0));
    }
    out
}

fn strip_argo_automated(argo: &Value) -> Value {
    let mut out = argo.clone();
    if let Some(sp) = out
        .pointer_mut("/spec/syncPolicy")
        .and_then(Value::as_object_mut)
    {
        sp.remove("automated");
    }
    out
}
