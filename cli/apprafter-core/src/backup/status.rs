// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Read-only `backup status` model and cluster query (`status_with`).

use serde::Serialize;
use serde_json::Value;

use super::{
    APPRAFTER_SYSTEM_NAMESPACE, BACKUP_CRONJOB_NAME, CHECK_CRONJOB_NAME, PLATFORMSTACK_NAME,
};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeGet, KubeList, KubeScope};

const MANUAL_JOB_PREFIX: &str = "apprafter-backup-manual-";
const LAST_PRUNE_ANNOTATION: &str = "apprafter.io/last-prune";
const BACKUP_CONDITIONS_SINCE: &str = "0.2.80";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum BackupJobKind {
    Backup,
    Check,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum BackupJobOutcomeKind {
    Succeeded,
    Running,
    Failed,
    PendingUnschedulable,
    Retrying,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupScheduleConfig {
    pub bucket: Option<String>,
    pub cluster_name: Option<String>,
    pub schedule: Option<String>,
    pub schedule_human: Option<String>,
    pub check_schedule: Option<String>,
    pub check_schedule_human: Option<String>,
    pub check_read_data: bool,
    pub check_read_data_subset: Option<String>,
    pub time_zone: Option<String>,
    pub staging_mode: Option<String>,
    pub staging_size_limit: Option<String>,
    pub credential_secret: Option<String>,
    pub keep_daily: Option<u32>,
    pub keep_weekly: Option<u32>,
    pub keep_monthly: Option<u32>,
    pub enforce: Option<String>,
    pub failure_webhook: Option<String>,
    pub active_deadline_seconds: Option<u64>,
    pub check_active_deadline_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupJobSummary {
    pub name: String,
    pub kind: BackupJobKind,
    pub outcome: BackupJobOutcomeKind,
    pub detail: Option<String>,
    pub start_time: Option<String>,
    pub completion_time: Option<String>,
    pub pod_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupRunnerStatus {
    pub last_success: Option<String>,
    pub last_failure: Option<String>,
    pub last_error: Option<String>,
    pub last_run_format: Option<String>,
    pub last_check: Option<String>,
    pub last_check_result: Option<String>,
    pub last_check_error: Option<String>,
    pub last_prune: Option<String>,
    pub last_prune_by: Option<String>,
    pub last_prune_result: Option<String>,
    pub last_prune_detail: Option<String>,
    pub repo_stats_at: Option<String>,
    pub repo_bytes: Option<u64>,
    pub repo_snapshots: Option<u64>,
    pub repo_blobs: Option<u64>,
    pub repo_prev_stats_at: Option<String>,
    pub repo_prev_bytes: Option<u64>,
    pub repo_prev_snapshots: Option<u64>,
    pub repo_prev_blobs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupConditionView {
    pub cond_type: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub last_transition_time: Option<String>,
    pub not_enforced_warning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupStatusReport {
    pub configured: bool,
    pub enabled: bool,
    pub config: Option<BackupScheduleConfig>,
    pub last_backup_job: Option<BackupJobSummary>,
    pub last_check_job: Option<BackupJobSummary>,
    pub active_job_name: Option<String>,
    pub runner_status: Option<BackupRunnerStatus>,
    pub last_external_prune: Option<String>,
    pub healthy_condition: Option<BackupConditionView>,
    pub retention_condition: Option<BackupConditionView>,
    pub cluster_uid: Option<String>,
}

pub fn status_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<BackupStatusReport> {
    let ps = kube.get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;

    let jobs_raw = kube.list(
        &KubeList {
            resource: "jobs",
            selector: "",
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    let runner_jobs: Vec<&Value> = jobs_raw
        .iter()
        .filter(|j| classify_runner_job(j).is_some())
        .collect();

    let any_active = runner_jobs.iter().any(|j| is_job_running(j));
    let pods = if any_active {
        kube.list(
            &KubeList {
                resource: "pods",
                selector: "",
                scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
            },
            cancel,
        )?
    } else {
        Vec::new()
    };

    let status_cm = kube.get(
        &KubeGet {
            resource: "configmap",
            name: Some("apprafter-backup-status"),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;

    let cluster_uid = read_cluster_uid(kube, cancel).ok();

    Ok(build_status_report(
        ps.as_ref(),
        &jobs_raw,
        &pods,
        status_cm.as_ref(),
        cluster_uid,
    ))
}

pub fn spec_backup_from_cluster(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> CoreResult<Option<Value>> {
    let ps = kube.get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(APPRAFTER_SYSTEM_NAMESPACE),
        },
        cancel,
    )?;
    Ok(ps.and_then(|p| p.pointer("/spec/backup").cloned()))
}

pub fn read_cluster_uid(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<String> {
    let ns = kube
        .get(
            &KubeGet {
                resource: "namespace",
                name: Some(backup_core::cluster::IDENTITY_NAMESPACE),
                scope: KubeScope::Default,
            },
            cancel,
        )?
        .ok_or_else(|| {
            CoreError::from(cli_core::CliError::Other(
                backup_core::cluster::identity_read_error("kube-system namespace not found"),
            ))
        })?;
    backup_core::cluster::cluster_uid_of(&ns).ok_or_else(|| {
        CoreError::from(cli_core::CliError::Other(
            backup_core::cluster::identity_read_error("kube-system namespace has no metadata.uid"),
        ))
    })
}

pub(crate) fn build_status_report(
    ps: Option<&Value>,
    jobs: &[Value],
    pods: &[Value],
    status_cm: Option<&Value>,
    cluster_uid: Option<String>,
) -> BackupStatusReport {
    let spec_backup = ps.and_then(|p| p.pointer("/spec/backup"));
    let configured = spec_backup.is_some();
    let enabled = spec_backup
        .and_then(|s| s.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let config = spec_backup.map(parse_schedule_config);

    let mut backup_jobs: Vec<(&Value, BackupJobKind)> = jobs
        .iter()
        .filter_map(|j| classify_runner_job(j).map(|k| (j, k)))
        .collect();
    backup_jobs.sort_by(|(a, _), (b, _)| job_start_time(b).cmp(job_start_time(a)));

    let last_backup_job = backup_jobs
        .iter()
        .find(|(_, k)| *k == BackupJobKind::Backup)
        .map(|(j, k)| summarize_job(j, *k, pods));
    let last_check_job = backup_jobs
        .iter()
        .find(|(_, k)| *k == BackupJobKind::Check)
        .map(|(j, k)| summarize_job(j, *k, pods));

    let active_job_name = backup_jobs
        .iter()
        .find(|(j, _)| is_job_running(j) && j.pointer("/metadata/deletionTimestamp").is_none())
        .map(|(j, _)| job_name(j).to_string())
        .filter(|n| !n.is_empty());

    let runner_status = status_cm.map(parse_runner_status);
    let last_external_prune = ps
        .and_then(|p| p.pointer("/metadata/annotations"))
        .and_then(Value::as_object)
        .and_then(|a| a.get(LAST_PRUNE_ANNOTATION))
        .and_then(Value::as_str)
        .map(str::to_string);

    let (healthy_condition, retention_condition) =
        parse_conditions(ps, enabled, runner_status.as_ref());

    BackupStatusReport {
        configured,
        enabled,
        config,
        last_backup_job,
        last_check_job,
        active_job_name,
        runner_status,
        last_external_prune,
        healthy_condition,
        retention_condition,
        cluster_uid,
    }
}

pub(crate) fn classify_runner_job(job: &Value) -> Option<BackupJobKind> {
    let owner = job
        .pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .and_then(|refs| {
            refs.iter()
                .find(|r| r.get("kind").and_then(Value::as_str) == Some("CronJob"))
        })
        .and_then(|r| r.get("name"))
        .and_then(Value::as_str);
    match owner {
        Some(BACKUP_CRONJOB_NAME) => Some(BackupJobKind::Backup),
        Some(CHECK_CRONJOB_NAME) => Some(BackupJobKind::Check),
        Some(_) => None,
        None => {
            let name = job_name(job);
            let manual = job
                .pointer("/metadata/labels")
                .and_then(Value::as_object)
                .and_then(|l| l.get("apprafter.io/manual"))
                .and_then(Value::as_str)
                == Some("true");
            (name.starts_with(MANUAL_JOB_PREFIX) && manual).then_some(BackupJobKind::Backup)
        }
    }
}

pub(crate) fn is_job_running(job: &Value) -> bool {
    if job.pointer("/metadata/deletionTimestamp").is_some() {
        return false;
    }
    if job
        .pointer("/status/succeeded")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        > 0
    {
        return false;
    }
    if let Some(conds) = job.pointer("/status/conditions").and_then(Value::as_array) {
        for c in conds {
            if c.get("status").and_then(Value::as_str) == Some("True")
                && matches!(
                    c.get("type").and_then(Value::as_str),
                    Some("Complete" | "Failed")
                )
            {
                return false;
            }
        }
    }
    true
}

fn parse_schedule_config(spec: &Value) -> BackupScheduleConfig {
    let get_str = |k: &str| spec.get(k).and_then(Value::as_str).map(|s| s.to_string());
    let tz = get_str("timeZone");
    let schedule = get_str("schedule");
    let check_schedule = get_str("checkSchedule");
    let ret = spec.get("retention");
    BackupScheduleConfig {
        bucket: get_str("bucket"),
        cluster_name: get_str("clusterName"),
        schedule_human: schedule
            .as_deref()
            .map(|s| describe_cron_daily(s, tz.as_deref())),
        schedule,
        check_schedule_human: check_schedule.as_deref().map(|s| {
            if s.is_empty() {
                "off".to_string()
            } else {
                describe_cron_weekly(s, tz.as_deref())
            }
        }),
        check_schedule,
        check_read_data: spec
            .get("checkReadData")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        check_read_data_subset: get_str("checkReadDataSubset").filter(|s| !s.is_empty()),
        time_zone: tz,
        staging_mode: get_str("stagingMode"),
        staging_size_limit: get_str("stagingSizeLimit").filter(|s| !s.is_empty()),
        credential_secret: spec
            .pointer("/credentialRef/name")
            .and_then(Value::as_str)
            .map(str::to_string),
        keep_daily: ret
            .and_then(|r| r.get("keepDaily"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        keep_weekly: ret
            .and_then(|r| r.get("keepWeekly"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        keep_monthly: ret
            .and_then(|r| r.get("keepMonthly"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        enforce: ret
            .and_then(|r| r.get("enforce"))
            .and_then(Value::as_str)
            .map(str::to_string),
        failure_webhook: get_str("failureWebhook").filter(|s| !s.is_empty()),
        active_deadline_seconds: spec.get("activeDeadlineSeconds").and_then(Value::as_u64),
        check_active_deadline_seconds: spec
            .get("checkActiveDeadlineSeconds")
            .and_then(Value::as_u64),
    }
}

fn summarize_job(job: &Value, kind: BackupJobKind, pods: &[Value]) -> BackupJobSummary {
    let name = job_name(job).to_string();
    let start_time = job
        .pointer("/status/startTime")
        .and_then(Value::as_str)
        .map(str::to_string);
    let completion_time = job
        .pointer("/status/completionTime")
        .and_then(Value::as_str)
        .map(str::to_string);

    let (outcome, detail, pod_hint) = resolve_job_outcome(job, &name, pods);
    BackupJobSummary {
        name,
        kind,
        outcome,
        detail,
        start_time,
        completion_time,
        pod_hint,
    }
}

fn resolve_job_outcome(
    job: &Value,
    job_name: &str,
    pods: &[Value],
) -> (BackupJobOutcomeKind, Option<String>, Option<String>) {
    if let Some(conds) = job.pointer("/status/conditions").and_then(Value::as_array) {
        for c in conds {
            if c.get("status").and_then(Value::as_str) != Some("True") {
                continue;
            }
            match c.get("type").and_then(Value::as_str) {
                Some("Complete") => return (BackupJobOutcomeKind::Succeeded, None, None),
                Some("Failed") => {
                    let reason = c.get("reason").and_then(Value::as_str).unwrap_or("Failed");
                    let msg = c.get("message").and_then(Value::as_str).unwrap_or("");
                    let detail = if msg.is_empty() {
                        reason.to_string()
                    } else {
                        format!("{reason}: {msg}")
                    };
                    return (BackupJobOutcomeKind::Failed, Some(detail), None);
                }
                _ => {}
            }
        }
    }

    let failed = job
        .pointer("/status/failed")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let active = job
        .pointer("/status/active")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let succeeded = job
        .pointer("/status/succeeded")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    if succeeded > 0 {
        return (BackupJobOutcomeKind::Succeeded, None, None);
    }

    if let Some(pod) = find_job_pod(job_name, pods) {
        if let Some((reason, msg)) = pod_unschedulable(pod) {
            return (
                BackupJobOutcomeKind::PendingUnschedulable,
                Some(reason),
                msg,
            );
        }
        if let Some(wait_reason) = pod_waiting_reason(pod) {
            return (BackupJobOutcomeKind::Running, Some(wait_reason), None);
        }
    }

    if active > 0 {
        (BackupJobOutcomeKind::Running, None, None)
    } else if failed > 0 {
        let backoff = job
            .pointer("/spec/backoffLimit")
            .and_then(Value::as_u64)
            .map(|b| b + 1);
        let detail = match backoff {
            Some(max) => format!("Retrying after {failed} failed attempt(s) ({max} max)"),
            None => format!("Retrying after {failed} failed attempt(s)"),
        };
        (BackupJobOutcomeKind::Retrying, Some(detail), None)
    } else {
        (BackupJobOutcomeKind::Unknown, None, None)
    }
}

fn find_job_pod<'a>(job_name: &str, pods: &'a [Value]) -> Option<&'a Value> {
    pods.iter()
        .filter(|p| {
            p.pointer("/metadata/labels")
                .and_then(Value::as_object)
                .and_then(|l| l.get("job-name"))
                .and_then(Value::as_str)
                == Some(job_name)
        })
        .max_by_key(|p| {
            p.pointer("/metadata/creationTimestamp")
                .and_then(Value::as_str)
                .unwrap_or("")
        })
}

fn pod_unschedulable(pod: &Value) -> Option<(String, Option<String>)> {
    let conds = pod.pointer("/status/conditions")?.as_array()?;
    let sched = conds.iter().find(|c| {
        c.get("type").and_then(Value::as_str) == Some("PodScheduled")
            && c.get("status").and_then(Value::as_str) == Some("False")
            && c.get("reason").and_then(Value::as_str) == Some("Unschedulable")
    })?;
    let msg = sched
        .get("message")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(("Pending, cannot be scheduled".to_string(), msg))
}

fn pod_waiting_reason(pod: &Value) -> Option<String> {
    let statuses = pod.pointer("/status/containerStatuses")?.as_array()?;
    for cs in statuses {
        if let Some(waiting) = cs.pointer("/state/waiting") {
            if let Some(reason) = waiting.get("reason").and_then(Value::as_str) {
                let message = waiting.get("message").and_then(Value::as_str).unwrap_or("");
                return Some(if message.is_empty() {
                    reason.to_string()
                } else {
                    format!("{reason}: {message}")
                });
            }
        }
    }
    None
}

fn parse_runner_status(cm: &Value) -> BackupRunnerStatus {
    let data = cm.get("data").filter(|d| d.is_object()).unwrap_or(cm);
    let get = |k: &str| {
        data.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let num = |k: &str| get(k).and_then(|s| s.parse::<u64>().ok());
    BackupRunnerStatus {
        last_success: get("lastSuccess"),
        last_failure: get("lastFailure"),
        last_error: get("lastError"),
        last_run_format: get("lastRunFormat"),
        last_check: get("lastCheck"),
        last_check_result: get("lastCheckResult"),
        last_check_error: get("lastCheckError"),
        last_prune: get("lastPrune"),
        last_prune_by: get("lastPruneBy"),
        last_prune_result: get("lastPruneResult"),
        last_prune_detail: get("lastPruneDetail"),
        repo_stats_at: get("repoStatsAt"),
        repo_bytes: num("repoBytes"),
        repo_snapshots: num("repoSnapshots"),
        repo_blobs: num("repoBlobs"),
        repo_prev_stats_at: get("repoPrevStatsAt"),
        repo_prev_bytes: num("repoPrevBytes"),
        repo_prev_snapshots: num("repoPrevSnapshots"),
        repo_prev_blobs: num("repoPrevBlobs"),
    }
}

fn parse_conditions(
    ps: Option<&Value>,
    enabled: bool,
    runner_status: Option<&BackupRunnerStatus>,
) -> (Option<BackupConditionView>, Option<BackupConditionView>) {
    if !enabled {
        return (None, None);
    }
    let Some(stack) = ps else {
        return (None, None);
    };
    let predates = operator_predates_conditions(stack);
    let conds = stack
        .pointer("/status/conditions")
        .and_then(Value::as_array);
    let find = |ty: &str| -> Option<BackupConditionView> {
        let c = conds?
            .iter()
            .find(|c| c.get("type").and_then(Value::as_str) == Some(ty))?;
        let status = c
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        let reason = c
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let message = c
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let last_transition_time = c
            .get("lastTransitionTime")
            .and_then(Value::as_str)
            .map(str::to_string);
        let not_enforced_warning = ty == "BackupRetention"
            && status == "False"
            && reason.as_deref() != Some("EnforcedOutsideCluster");
        Some(BackupConditionView {
            cond_type: ty.to_string(),
            status,
            reason,
            message,
            last_transition_time,
            not_enforced_warning,
        })
    };

    if predates {
        let fallback_ret = runner_status.and_then(|rs| {
            (rs.last_prune_result.as_deref() == Some("not-permitted")).then(|| {
                BackupConditionView {
                cond_type: "BackupRetention".to_string(),
                status: "False".to_string(),
                reason: Some("PruneNotPermitted".to_string()),
                message: Some(
                    "Retention is not enforced because the cluster key cannot delete snapshots."
                        .to_string(),
                ),
                last_transition_time: rs.last_prune.clone(),
                not_enforced_warning: true,
            }
            })
        });
        return (None, fallback_ret);
    }

    (find("BackupHealthy"), find("BackupRetention"))
}

fn operator_predates_conditions(ps: &Value) -> bool {
    let Some(cur) = ps.pointer("/status/currentVersion").and_then(Value::as_str) else {
        return false;
    };
    let Ok(cur_ver) = semver::Version::parse(cur.trim_start_matches('v')) else {
        return false;
    };
    let Ok(since) = semver::Version::parse(BACKUP_CONDITIONS_SINCE) else {
        return false;
    };
    cur_ver < since
}

fn job_name(j: &Value) -> &str {
    j.pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn job_start_time(j: &Value) -> &str {
    j.pointer("/status/startTime")
        .and_then(Value::as_str)
        .unwrap_or("")
}

pub(crate) fn cron_to_at(cron: &str) -> Option<(u32, u32)> {
    let f: Vec<&str> = cron.split_whitespace().collect();
    if f.len() != 5 || f[2] != "*" || f[3] != "*" {
        return None;
    }
    let m: u32 = f[0].parse().ok()?;
    let h: u32 = f[1].parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some((h, m))
}

pub(crate) fn describe_cron_daily(cron: &str, zone: Option<&str>) -> String {
    let z = zone.filter(|s| !s.is_empty()).unwrap_or("cluster timezone");
    match cron_to_at(cron) {
        Some((h, m)) => format!("daily at {h:02}:{m:02} {z}"),
        None => format!("{cron} {z}"),
    }
}

pub(crate) fn describe_cron_weekly(cron: &str, zone: Option<&str>) -> String {
    let z = zone.filter(|s| !s.is_empty()).unwrap_or("cluster timezone");
    let f: Vec<&str> = cron.split_whitespace().collect();
    if f.len() == 5 && f[2] == "*" && f[3] == "*" && f[4] == "0" {
        if let (Ok(m), Ok(h)) = (f[0].parse::<u32>(), f[1].parse::<u32>()) {
            if h < 24 && m < 60 {
                return format!("Sundays at {h:02}:{m:02} {z}");
            }
        }
    }
    format!("{cron} {z}")
}
