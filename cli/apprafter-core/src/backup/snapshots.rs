// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Read operations for restic repositories: `backup list` and `backup show`.

use std::collections::BTreeMap;

use backup_core::cluster::{classify_snapshot, tag_cluster_uid, SnapshotOrigin};
use backup_core::listing::{group_backup_runs, raw_snapshot_meta_map};
use backup_core::manifest::BackupManifest;
use backup_core::restic::{
    restic_dump_argv, restic_ls_argv, restic_snapshots_argv, restic_stats_argv,
};
use backup_core::restore::resolve_latest_snapshot;
use backup_core::{ResticRunner, StagingMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::access_context;
use super::creds::{
    default_local_repo_path, resolve_offsite_creds, resolve_passphrase_only_or_s3,
    BackupCredentials, BackupRepoSource, CanonicalCreds,
};
use super::ops::BackupStagingMode;
use super::runner::CoreResticRunner;
use super::status::{read_cluster_uid, spec_backup_from_cluster};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::report::{Event, Reporter};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupListRequest {
    pub source: BackupRepoSource,
    pub details: bool,
    pub all_clusters: bool,
    #[serde(default)]
    pub raw: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SnapshotOriginKind {
    ThisCluster,
    OtherCluster,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupSnapshotSummaryMeta {
    pub platform_version: String,
    pub namespaces: Vec<String>,
    pub app_count: usize,
    pub claim_count: usize,
    pub uncaptured_claim_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupSnapshotRow {
    pub id: String,
    pub short_id: String,
    pub time: String,
    pub hostname: String,
    pub tags: Vec<String>,
    pub origin: SnapshotOriginKind,
    pub cluster_uid: Option<String>,
    pub staging_mode: BackupStagingMode,
    pub part_count: usize,
    pub complete: bool,
    pub details: Option<BackupSnapshotSummaryMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupListReport {
    pub repo: String,
    pub this_cluster_uid: Option<String>,
    pub all_clusters: bool,
    pub snapshots: Vec<BackupSnapshotRow>,
    pub hidden_other_cluster_count: usize,
    pub contains_legacy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SnapshotUnfinishedRun {
    pub tag: String,
    pub snapshots: usize,
    pub newest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SnapshotManifestResource {
    pub namespace: String,
    pub kind: String,
    pub name: String,
    pub claim_type: Option<String>,
    pub no_data: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupSnapshotDetail {
    pub repo: String,
    pub snapshot_id: String,
    pub short_id: String,
    pub time: Option<String>,
    pub size_bytes: Option<u64>,
    pub manifest_version: u32,
    pub cluster_id: String,
    pub created_at: String,
    pub platform_version: String,
    pub namespaces: Vec<String>,
    pub secret_namespaces: Vec<String>,
    pub secret_file_count: u64,
    pub resources: Vec<SnapshotManifestResource>,
    pub passed_over_unfinished: Vec<SnapshotUnfinishedRun>,
}

pub(crate) fn resolve_repo_and_creds_with_context(
    ctx: &crate::context::Context,
    source_target: &crate::target_ref::TargetRef,
    access_opt: Option<&ClusterAccess>,
    source: &BackupRepoSource,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<(String, CanonicalCreds)> {
    let spec_backup = match access_opt {
        Some(access) => spec_backup_from_cluster(access.kube(), cancel)
            .ok()
            .flatten(),
        None => None,
    };
    match source {
        BackupRepoSource::Cluster => {
            if access_opt.is_none() {
                return Err(CoreError::from(cli_core::CliError::Other(
                    "cluster unreachable or backup repository not configured; choose Local or Custom repo"
                        .to_string(),
                )));
            }
            let bucket = spec_backup
                .as_ref()
                .and_then(|s| s.get("bucket"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    CoreError::from(cli_core::CliError::Other(
                        "backup repository is not configured on this cluster; enable backup or choose Local / Custom repo".to_string(),
                    ))
                })?
                .to_string();
            let creds = resolve_offsite_creds(
                creds_input,
                access_opt.map(|a| a.kube()),
                spec_backup.as_ref(),
                cancel,
            )?;
            Ok((bucket, creds))
        }
        BackupRepoSource::Local => {
            let repo = default_local_repo_path(ctx, source_target.name())
                .to_string_lossy()
                .to_string();
            let creds = resolve_passphrase_only_or_s3(creds_input, None, None, cancel)?;
            Ok((repo, creds))
        }
        BackupRepoSource::Custom { repo } => {
            let repo_trimmed = repo.trim().to_string();
            if repo_trimmed.is_empty() {
                return Err(CoreError::from(cli_core::CliError::Other(
                    "custom repository path or URL cannot be empty".to_string(),
                )));
            }
            let creds = resolve_passphrase_only_or_s3(
                creds_input,
                access_opt.map(|a| a.kube()),
                spec_backup.as_ref(),
                cancel,
            )?;
            Ok((repo_trimmed, creds))
        }
    }
}

pub(crate) fn resolve_target_repo_and_creds(
    access: &ClusterAccess,
    source: &BackupRepoSource,
    creds_input: Option<&BackupCredentials>,
    cancel: &CancellationToken,
) -> CoreResult<(String, CanonicalCreds)> {
    let ctx = access_context(access)?;
    resolve_repo_and_creds_with_context(
        ctx,
        access.target(),
        Some(access),
        source,
        creds_input,
        cancel,
    )
}

fn to_backup_staging_mode(mode: StagingMode) -> BackupStagingMode {
    match mode {
        StagingMode::Monolithic => BackupStagingMode::Monolithic,
        StagingMode::Sequential => BackupStagingMode::Sequential,
    }
}

struct ListEntry<'a> {
    snap: &'a Value,
    id: String,
    staging_mode: BackupStagingMode,
    part_count: usize,
    complete: bool,
}

fn snapshot_id_string(snap: &Value) -> String {
    snap.get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub fn list_snapshots(
    access: &ClusterAccess,
    req: &BackupListRequest,
    creds_input: Option<&BackupCredentials>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupListReport> {
    let (repo, creds) = resolve_target_repo_and_creds(access, &req.source, creds_input, cancel)?;
    let pass = creds
        .passphrase()
        .ok_or_else(|| {
            CoreError::from(cli_core::CliError::Other(
                "missing restic passphrase".into(),
            ))
        })?
        .expose()
        .to_string();

    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, creds.restic_env(), cancel);
    runner.ensure_restic_present()?;
    let stage_total = if req.details { 2 } else { 1 };
    reporter.report(Event::Stage {
        index: 1,
        total: stage_total,
        title: "Listing snapshots from repository".to_string(),
    });
    reporter.report(Event::Notice {
        message: format!("Listing restic snapshots from {repo}"),
    });

    let raw_json = runner
        .run_stdout(&restic_snapshots_argv(&repo), &pass)
        .map_err(CoreError::from)?;
    let snapshots = parse_snapshots_array(&raw_json)?;
    let this_uid = read_cluster_uid(access.kube(), cancel).ok();
    let view = ClusterView {
        this: this_uid.as_deref(),
        all: req.all_clusters,
    };

    let (entries, hidden_count): (Vec<ListEntry<'_>>, usize) = if req.raw {
        let meta = raw_snapshot_meta_map(&snapshots);
        let mut pairs: Vec<(&Value, backup_core::listing::RawSnapshotMeta)> =
            snapshots.iter().zip(meta).collect();
        let mut hidden = 0usize;
        if let Some(uid) = view.this.filter(|_| !view.all) {
            pairs.retain(|(s, _)| {
                if classify_snapshot(&tags_of_snapshot(s), uid) == SnapshotOrigin::OtherCluster {
                    hidden += 1;
                    false
                } else {
                    true
                }
            });
        }
        pairs.sort_by(|(a, _), (b, _)| {
            let key = |s: &Value| {
                s.pointer("/time")
                    .and_then(Value::as_str)
                    .and_then(|t| str::parse::<jiff::Timestamp>(t).ok())
            };
            match (key(a), key(b)) {
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        });
        let entries = pairs
            .into_iter()
            .map(|(snap, m)| ListEntry {
                id: snapshot_id_string(snap),
                snap,
                staging_mode: to_backup_staging_mode(m.staging_mode),
                part_count: 1,
                complete: m.complete,
            })
            .collect();
        (entries, hidden)
    } else {
        let grouped = group_backup_runs(&snapshots);
        let mut shown = Vec::with_capacity(grouped.len());
        let mut hidden = 0usize;
        for run in grouped {
            if let Some(uid) = view.this.filter(|_| !view.all) {
                if classify_snapshot(&tags_of_snapshot(run.representative), uid)
                    == SnapshotOrigin::OtherCluster
                {
                    hidden += 1;
                    continue;
                }
            }
            shown.push(ListEntry {
                id: snapshot_id_string(run.representative),
                snap: run.representative,
                staging_mode: to_backup_staging_mode(run.staging_mode),
                part_count: run.part_count,
                complete: run.complete,
            });
        }
        (shown, hidden)
    };

    let inspectable_total = if req.details {
        entries
            .iter()
            .filter(|e| e.complete && !e.id.is_empty())
            .count() as u64
    } else {
        0
    };
    if req.details {
        reporter.report(Event::Stage {
            index: 2,
            total: 2,
            title: format!("Reading manifests ({inspectable_total} backup(s))"),
        });
        if inspectable_total > 0 {
            reporter.report(Event::Progress {
                done: 0,
                total: Some(inspectable_total),
                unit: "backups".to_string(),
            });
        }
    }

    let mut rows = Vec::with_capacity(entries.len());
    let mut contains_legacy = false;
    let mut inspected_done = 0u64;
    for entry in entries {
        cancel.check()?;
        let snap = entry.snap;
        let id = entry.id;
        let short_id = snap
            .get("short_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| id.chars().take(8).collect());
        let time = snap
            .get("time")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let hostname = snap
            .get("hostname")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let tags: Vec<String> = snap
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let (origin, cluster_uid) = match this_uid.as_deref() {
            Some(uid) => match classify_snapshot(&tags, uid) {
                SnapshotOrigin::ThisCluster => {
                    (SnapshotOriginKind::ThisCluster, Some(uid.to_string()))
                }
                SnapshotOrigin::OtherCluster => {
                    let other_uid = tags
                        .iter()
                        .find_map(|t| tag_cluster_uid(t))
                        .map(str::to_string);
                    (SnapshotOriginKind::OtherCluster, other_uid)
                }
                SnapshotOrigin::Legacy => {
                    contains_legacy = true;
                    (SnapshotOriginKind::Legacy, None)
                }
            },
            None => {
                let first_uid = tags
                    .iter()
                    .find_map(|t| tag_cluster_uid(t))
                    .map(str::to_string);
                if first_uid.is_none() {
                    contains_legacy = true;
                    (SnapshotOriginKind::Legacy, None)
                } else {
                    (SnapshotOriginKind::OtherCluster, first_uid)
                }
            }
        };

        let details = if req.details && entry.complete && !id.is_empty() {
            let res = read_snapshot_insides(&runner, &repo, &pass, &id)
                .ok()
                .map(|ins| summarize_manifest(&ins.manifest));
            inspected_done += 1;
            reporter.report(Event::Progress {
                done: inspected_done,
                total: Some(inspectable_total),
                unit: "backups".to_string(),
            });
            res
        } else {
            None
        };

        rows.push(BackupSnapshotRow {
            id,
            short_id,
            time,
            hostname,
            tags,
            origin,
            cluster_uid,
            staging_mode: entry.staging_mode,
            part_count: entry.part_count,
            complete: entry.complete,
            details,
        });
    }

    Ok(BackupListReport {
        repo,
        this_cluster_uid: this_uid,
        all_clusters: req.all_clusters,
        snapshots: rows,
        hidden_other_cluster_count: hidden_count,
        contains_legacy,
    })
}

pub fn show_snapshot(
    access: &ClusterAccess,
    source: &BackupRepoSource,
    snapshot: Option<&str>,
    creds_input: Option<&BackupCredentials>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<BackupSnapshotDetail> {
    let (repo, creds) = resolve_target_repo_and_creds(access, source, creds_input, cancel)?;
    let pass = creds
        .passphrase()
        .ok_or_else(|| {
            CoreError::from(cli_core::CliError::Other(
                "missing restic passphrase".into(),
            ))
        })?
        .expose()
        .to_string();

    let ctx = access_context(access)?;
    let runner = CoreResticRunner::new(ctx, creds.restic_env(), cancel);
    runner.ensure_restic_present()?;

    let this_uid = read_cluster_uid(access.kube(), cancel).ok();
    let requested = snapshot.map(str::trim).filter(|s| !s.is_empty());

    let listing_raw = runner
        .run_stdout(&restic_snapshots_argv(&repo), &pass)
        .map_err(CoreError::from)?;
    let (chosen_id, passed_over) = match requested {
        Some(id) if id != "latest" => (id.to_string(), Vec::new()),
        _ => {
            let latest = resolve_latest_snapshot(&listing_raw, this_uid.as_deref())
                .map_err(|msg| CoreError::from(cli_core::CliError::Other(msg)))?;
            (
                latest.id,
                latest
                    .passed_over
                    .into_iter()
                    .map(|u| SnapshotUnfinishedRun {
                        tag: u.tag,
                        snapshots: u.snapshots,
                        newest: u.newest,
                    })
                    .collect(),
            )
        }
    };

    reporter.report(Event::Notice {
        message: format!("Inspecting snapshot {chosen_id} in {repo}"),
    });
    let insides = read_snapshot_insides(&runner, &repo, &pass, &chosen_id)?;
    let stats_bytes = runner
        .run_stdout(&restic_stats_argv(&repo, Some(&chosen_id)), &pass)
        .ok()
        .and_then(|s| parse_stats_bytes(&s));

    let listing = parse_snapshots_array(&listing_raw).unwrap_or_default();
    let matched_row = listing.iter().find(|s| {
        let full = s.get("id").and_then(Value::as_str).unwrap_or("");
        let short = s.get("short_id").and_then(Value::as_str).unwrap_or("");
        full == chosen_id || short == chosen_id || full.starts_with(&chosen_id)
    });
    let full_id = matched_row
        .and_then(|s| s.get("id"))
        .and_then(Value::as_str)
        .unwrap_or(&chosen_id)
        .to_string();
    let short_id = matched_row
        .and_then(|s| s.get("short_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| full_id.chars().take(8).collect());
    let time = matched_row
        .and_then(|s| s.get("time"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let resources = insides
        .manifest
        .resources
        .iter()
        .map(|r| SnapshotManifestResource {
            namespace: r.namespace.clone(),
            kind: r.kind.clone(),
            name: r.name.clone(),
            claim_type: r.claim_type.clone(),
            no_data: r.no_data,
        })
        .collect();

    Ok(BackupSnapshotDetail {
        repo,
        snapshot_id: full_id,
        short_id,
        time,
        size_bytes: stats_bytes,
        manifest_version: insides.manifest.manifest_version,
        cluster_id: insides.manifest.cluster_id,
        created_at: insides.manifest.created_at,
        platform_version: insides.manifest.platform_version,
        namespaces: insides.manifest.namespaces,
        secret_namespaces: insides.manifest.secret_namespaces,
        secret_file_count: insides.secret_files,
        resources,
        passed_over_unfinished: passed_over,
    })
}

pub(crate) struct SnapshotInsides {
    pub manifest: BackupManifest,
    pub secret_files: u64,
}

pub(crate) fn read_snapshot_insides(
    runner: &dyn ResticRunner,
    repo: &str,
    pass: &str,
    snapshot: &str,
) -> CoreResult<SnapshotInsides> {
    let ls = runner
        .run_stdout(&restic_ls_argv(repo, snapshot), pass)
        .map_err(CoreError::from)?;
    let (manifest_path, secret_files) = scan_ls_json(&ls);
    let path = manifest_path.ok_or_else(|| {
        CoreError::from(cli_core::CliError::Other(format!(
            "snapshot {snapshot} carries no manifest.json and is not an AppRafter backup snapshot"
        )))
    })?;
    let raw = runner
        .run_stdout(&restic_dump_argv(repo, snapshot, &path), pass)
        .map_err(CoreError::from)?;
    let manifest: BackupManifest = serde_json::from_str(&raw).map_err(|e| {
        CoreError::from(cli_core::CliError::Other(format!(
            "parse manifest.json from snapshot {snapshot}: {e}"
        )))
    })?;
    Ok(SnapshotInsides {
        manifest,
        secret_files,
    })
}

pub(crate) fn parse_snapshots_array(raw: &str) -> CoreResult<Vec<Value>> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| {
        CoreError::from(cli_core::CliError::Other(format!(
            "parse restic snapshots JSON: {e}"
        )))
    })?;
    Ok(v.as_array().cloned().unwrap_or_default())
}

struct ClusterView<'a> {
    this: Option<&'a str>,
    all: bool,
}

fn tags_of_snapshot(s: &Value) -> Vec<String> {
    s.pointer("/tags")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn scan_ls_json(ls_output: &str) -> (Option<String>, u64) {
    let mut manifest_path = None;
    let mut secret_count = 0u64;
    for line in ls_output.lines() {
        let Ok(node) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if node.get("struct_type").and_then(Value::as_str) != Some("node") {
            continue;
        }
        let Some(path) = node.get("path").and_then(Value::as_str) else {
            continue;
        };
        if node.get("type").and_then(Value::as_str) != Some("file") {
            continue;
        }
        if path.ends_with("/manifest.json") || path == "manifest.json" {
            manifest_path = Some(path.to_string());
        }
        if path.contains("/secrets/") && path.ends_with(".json") {
            secret_count += 1;
        }
    }
    (manifest_path, secret_count)
}

fn parse_stats_bytes(raw: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    v.get("total_size").and_then(Value::as_u64)
}

fn summarize_manifest(m: &BackupManifest) -> BackupSnapshotSummaryMeta {
    let mut app_names = BTreeMap::<String, ()>::new();
    let mut claim_count = 0usize;
    let mut uncaptured_claim_count = 0usize;
    for r in &m.resources {
        if r.kind == "Application" {
            app_names.insert(format!("{}/{}", r.namespace, r.name), ());
        } else if r.kind == "ResourceClaim" {
            claim_count += 1;
            if r.no_data {
                uncaptured_claim_count += 1;
            }
        }
    }
    BackupSnapshotSummaryMeta {
        platform_version: m.platform_version.clone(),
        namespaces: m.namespaces.clone(),
        app_count: app_names.len(),
        claim_count,
        uncaptured_claim_count,
    }
}
