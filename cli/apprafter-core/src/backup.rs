// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.11 Backups, export, and restore domain in `apprafter-core`.
//!
//! Covers all 13 D.11 operations: `backup status`, `backup list`, `backup show`,
//! `backup enable`, `backup disable`, `backup set`, `backup run`, `backup create`,
//! `backup prune`, `backup check`, `backup unlock`, `export`, and `restore`.

pub mod creds;
pub mod ops;
pub mod restore;
pub mod runner;
pub mod schedule;
pub mod snapshots;
pub mod status;

#[cfg(test)]
mod tests;

pub use creds::{
    construct_repo_url, default_local_repo_path, normalize_s3_creds, parse_credential_dotenv,
    to_restic_env, BackupCredentials, BackupRepoSource,
};
pub use ops::{
    check_execute, check_prepare, create_execute, create_prepare, export_execute, export_prepare,
    prune_execute, prune_prepare, unlock_execute, unlock_prepare, BackupCheckExecuted,
    BackupCheckPayload, BackupCheckPrepared, BackupCreateExecuted, BackupCreatePayload,
    BackupCreatePrepared, BackupCreateRequest, BackupExportExecuted, BackupExportPayload,
    BackupExportPrepared, BackupExportRequest, BackupPruneExecuted, BackupPrunePayload,
    BackupPrunePrepared, BackupPruneRequest, BackupStagingMode, BackupUnlockExecuted,
    BackupUnlockPayload, BackupUnlockPrepared, NoBackupCreate, NoBackupExport, NoBackupMaintenance,
    NoBackupPrune,
};
pub use restore::{
    restore_execute, restore_execute_with_context, restore_prepare, restore_prepare_with_context,
    BackupRestoreExecuted, BackupRestorePayload, BackupRestorePrepared, BackupRestoreRequest,
    NoBackupRestore, RestoreSchedulePolicy,
};
pub use schedule::{
    disable_execute, disable_prepare, enable_execute, enable_prepare, parse_staging_size_limit,
    run_execute, run_prepare, set_execute, set_prepare, BackupDisableExecuted,
    BackupDisablePayload, BackupDisablePrepared, BackupEnableExecuted, BackupEnablePayload,
    BackupEnablePrepared, BackupEnableRequest, BackupRunExecuted, BackupRunPayload,
    BackupRunPrepared, BackupRunRequest, BackupSetExecuted, BackupSetPayload, BackupSetPrepared,
    NoBackupDisable, NoBackupEnable, NoBackupRun, NoBackupSet, BACKUP_SET_KEYS,
    DEFAULT_BACKUP_CREDENTIAL_NAME, DEFAULT_BACKUP_JOB_TIMEOUT_MINUTES,
    MIN_STAGING_SIZE_LIMIT_BYTES,
};
pub use snapshots::{
    list_snapshots, show_snapshot, BackupListReport, BackupListRequest, BackupSnapshotDetail,
    BackupSnapshotRow, BackupSnapshotSummaryMeta, SnapshotManifestResource, SnapshotOriginKind,
    SnapshotUnfinishedRun,
};
pub use status::{
    read_cluster_uid, spec_backup_from_cluster, status_with, BackupConditionView, BackupJobKind,
    BackupJobOutcomeKind, BackupJobSummary, BackupRunnerStatus, BackupScheduleConfig,
    BackupStatusReport,
};

pub const APPRAFTER_SYSTEM_NAMESPACE: &str = "apprafter-system";
pub const PLATFORMSTACK_NAME: &str = "default";
pub const BACKUP_CRONJOB_NAME: &str = "apprafter-backup";
pub const CHECK_CRONJOB_NAME: &str = "apprafter-backup-check";

pub(crate) fn access_context(
    access: &crate::cluster::ClusterAccess,
) -> crate::error::CoreResult<&crate::context::Context> {
    access
        .kube()
        .backup_transport()
        .map(|t| t.context())
        .ok_or_else(|| {
            crate::error::CoreError::from(cli_core::CliError::Other(
                "kubernetes backup transport unavailable".to_string(),
            ))
        })
}
