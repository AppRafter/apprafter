// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Backups, export, and restore IPC wire contracts (D.11 / WI-1207).
//!
//! Secret inputs (`passphrase`, `s3AccessKeyId`, `s3SecretAccessKey`, `s3Region`,
//! `credentialFile`) live inside [`BackupCredsInput`] which intentionally derives
//! [`Deserialize`] **only** (never [`Serialize`] or `TS`), is passed outside generated
//! form types as a separate command argument, and redacts every secret field in
//! [`fmt::Debug`]. They are never echoed in `*Prepared` responses or `PlanView`.

use std::fmt;

use apprafter_core::backup::{
    BackupRepoSource, BackupStagingMode, NoBackupCreate, NoBackupDisable, NoBackupEnable,
    NoBackupExport, NoBackupMaintenance, NoBackupPrune, NoBackupRestore, NoBackupRun, NoBackupSet,
    RestoreSchedulePolicy,
};
use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupCredsInput {
    pub passphrase: Option<String>,
    pub s3_access_key_id: Option<String>,
    pub s3_secret_access_key: Option<String>,
    pub s3_region: Option<String>,
    pub credential_file: Option<String>,
}

impl fmt::Debug for BackupCredsInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupCredsInput")
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "s3_access_key_id",
                &self.s3_access_key_id.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "s3_secret_access_key",
                &self.s3_secret_access_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("s3_region", &self.s3_region.as_ref().map(|_| "[REDACTED]"))
            .field(
                "credential_file",
                &self.credential_file.as_ref().map(|_| "[PATH]"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupListForm {
    pub target: String,
    pub source: BackupRepoSource,
    pub details: bool,
    pub all_clusters: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupShowForm {
    pub target: String,
    pub source: BackupRepoSource,
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupEnableForm {
    pub target: String,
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

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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
        plan: PlanView,
    },
    Refused {
        why: NoBackupEnable,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupDisableForm {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupDisablePrepared {
    Ready {
        bucket: Option<String>,
        plan: PlanView,
    },
    Refused {
        why: NoBackupDisable,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupSetForm {
    pub target: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupSetPrepared {
    Ready {
        key: String,
        value: String,
        plan: PlanView,
    },
    Refused {
        why: NoBackupSet,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupRunForm {
    pub target: String,
    pub wait: bool,
    pub timeout_minutes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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
        plan: PlanView,
    },
    Refused {
        why: NoBackupRun,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupCreateForm {
    pub target: String,
    pub namespaces: Vec<String>,
    pub select: bool,
    pub repo: Option<String>,
    pub staging_mode: BackupStagingMode,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCreatePrepared {
    Ready {
        repo: String,
        namespaces: Vec<String>,
        plan: PlanView,
    },
    Refused {
        why: NoBackupCreate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupExportForm {
    pub target: String,
    pub namespaces: Vec<String>,
    pub select: bool,
    pub out_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupExportPrepared {
    Ready {
        out_dir: String,
        namespaces: Vec<String>,
        plan: PlanView,
    },
    Refused {
        why: NoBackupExport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupCheckForm {
    pub target: String,
    pub source: BackupRepoSource,
    pub read_data: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupCheckPrepared {
    Ready {
        repo: String,
        read_data: bool,
        plan: PlanView,
    },
    Refused {
        why: NoBackupMaintenance,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupUnlockForm {
    pub target: String,
    pub source: BackupRepoSource,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupUnlockPrepared {
    Ready { repo: String, plan: PlanView },
    Refused { why: NoBackupMaintenance },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupPruneForm {
    pub target: String,
    pub source: BackupRepoSource,
    pub keep_daily: Option<u32>,
    pub keep_weekly: Option<u32>,
    pub keep_monthly: Option<u32>,
    pub timezone: Option<String>,
    pub cluster_uid_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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
        plan: PlanView,
    },
    Refused {
        why: NoBackupPrune,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupRestoreForm {
    pub target: String,
    pub source: BackupRepoSource,
    pub snapshot: Option<String>,
    pub data_only: bool,
    pub reprovision: bool,
    pub schedule_policy: Option<RestoreSchedulePolicy>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub dest_target: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub server_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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
        plan: PlanView,
    },
    Refused {
        why: NoBackupRestore,
    },
}
