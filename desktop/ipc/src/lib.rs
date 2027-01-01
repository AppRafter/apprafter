// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The types AppRafter Desktop sends between Rust and the webview (ADR 0067 §3).
//!
//! Tauri-free on purpose: the TypeScript bindings are exported from this crate's tests,
//! which then run on any OS without WebKitGTK. The wire shape of every type here is the
//! contract with the frontend, and each module's tests pin it.

mod app_add;
mod app_info;
mod app_remove;
mod app_restart;
mod app_rollback;
mod app_rotate_credentials;
mod app_scaffold;
mod app_unpin;
mod auth;
mod backup_ops;
mod data_db;
mod data_repo_creds;
mod data_secret;
mod data_volume;
mod lifecycle;
mod lock;
mod migration_approve;
mod migration_reject;
mod networking;
mod notice_permission;
mod notifier;
mod ops;
mod platform_ops;
mod quit;
mod reads;
mod settings;
mod slots;
mod standalone_scaffold;
mod targets;
mod tray;
mod updater;

/// The command names. Plain Rust with no imports: `src-tauri/build.rs` `include!`s it.
pub mod commands;
pub mod errors;

pub use app_add::{AppAddForm, AppAddFormRefusal, AppAddPrepared};
pub use app_info::{AppInfo, Os, SecretsInfo, SessionEvents, STORE_CHANGED};
pub use app_remove::{AppRemoveForm, AppRemovePrepared, AppRemoveScope};
pub use app_restart::{AppRestartForm, AppRestartPrepared, AppRestartScope};
pub use app_rollback::{
    AppRollbackDestination, AppRollbackForm, AppRollbackPrepared, AppRollbackScope,
};
pub use app_rotate_credentials::{AppRotateCredentialsForm, AppRotateCredentialsPrepared};
pub use app_scaffold::{
    ExtraWhy, HeldLocalScaffold, LocalScaffoldArgs, LocalScaffoldConfidence,
    LocalScaffoldDetection, LocalScaffoldPlanned, LocalScaffoldRefusal, LocalScaffoldRuntimeChoice,
    LocalScaffoldSuggestions,
};
pub use app_unpin::{AppUnpinForm, AppUnpinPrepared};
pub use auth::{AuthInfo, AuthMethod, AuthOutcome, CancelledBy, UnavailableReason};
pub use backup_ops::{
    BackupCheckForm, BackupCheckPrepared, BackupCreateForm, BackupCreatePrepared, BackupCredsInput,
    BackupDisableForm, BackupDisablePrepared, BackupEnableForm, BackupEnablePrepared,
    BackupExportForm, BackupExportPrepared, BackupListForm, BackupPruneForm, BackupPrunePrepared,
    BackupRestoreForm, BackupRestorePrepared, BackupRunForm, BackupRunPrepared, BackupSetForm,
    BackupSetPrepared, BackupShowForm, BackupUnlockForm, BackupUnlockPrepared,
};
pub use commands::{ALLOWED_WHILE_LOCKED, COMMANDS};
pub use data_db::{DbCreateForm, DbCreatePrepared, DbRemoveForm, DbRemovePrepared};
pub use data_repo_creds::{
    RepoCredsAddForm, RepoCredsAddPrepared, RepoCredsRemoveForm, RepoCredsRemovePrepared,
    RepoCredsRotateForm, RepoCredsRotatePrepared,
};
pub use data_secret::{
    SecretRemoveForm, SecretRemovePrepared, SecretSealEntryForm, SecretSealForm, SecretSealPrepared,
};
pub use data_volume::{
    VolumeCreateForm, VolumeCreatePrepared, VolumeRemoveForm, VolumeRemovePrepared,
};
pub use lifecycle::{
    LifecycleApplyForm, LifecycleApplyPrepared, LifecycleArgocdCredsForm,
    LifecycleArgocdCredsOutcome, LifecycleBootstrapForm, LifecycleBootstrapPrepared,
    LifecycleDestroyForm, LifecycleDestroyPrepared, LifecycleImportForm, LifecycleImportPrepared,
    LifecycleKubeconfigForm, LifecycleKubeconfigOutcome, LifecycleOpenArgocdForm, LifecycleUpForm,
    LifecycleUpPrepared, NodePrepForm, NodePrepPrepared, TargetAccessForm,
};
pub use lock::{
    LockOffPlan, LockOnPlan, LockOnWayArg, LockOnWays, LockReason, LockSectionInfo, LockState,
    LOCK_CHANGED,
};
pub use migration_approve::{MigrationApproveForm, MigrationApprovePrepared};
pub use migration_reject::{MigrationRejectForm, MigrationRejectPrepared};
pub use networking::{
    CertImportForm, CertImportPrepared, DomainAddForm, DomainAddPrepared, DomainRemoveForm,
    DomainRemovePrepared, EgressSetForm, EgressSetPrepared, FirewallToggleForm,
    FirewallTogglePrepared,
};
pub use notice_permission::{
    NoticePermission, NoticePermissionIntroduction, NoticePermissionOutcome,
};
pub use notifier::{
    CheckGap, GapReason, InboxId, InboxItem, InboxKind, Navigate, NavigationSection, NotifierInfo,
    NotifierState, TargetPulse, WindowVisibility, INBOX_CHANGED, NAVIGATE, PULSE_CHANGED,
    WINDOW_VISIBILITY,
};
pub use ops::{
    Gesture, OpEvent, OpId, OpState, OpSummary, OutputStream, PlanView, Subscribed, SubscriptionId,
};
pub use platform_ops::{
    PlatformAutoscaleSetForm, PlatformAutoscaleSetPrepared, PlatformEnvSetForm,
    PlatformEnvSetPrepared, PlatformFreezeForm, PlatformFreezePrepared, PlatformRecheckArgs,
    PlatformRescueForm, PlatformRescuePrepared, PlatformUnfreezeForm, PlatformUnfreezePrepared,
    PlatformUpgradeForm, PlatformUpgradePrepared,
};
pub use quit::{Quitting, QUITTING};
pub use reads::{
    AddSourceManifest, AddSourceRead, LiveRead, ManifestReadUnavailable, NodeStatusOutcome, ReadId,
};
pub use settings::{AutoLock, Refresh, Settings, Theme};
pub use slots::{
    NewRecoveryKeyView, RotateAgain, RotateAnswered, RotatePlan, RotateQuestionView, SlotAddPlan,
};
pub use standalone_scaffold::{
    HeldStandaloneScaffold, StandaloneScaffoldArgs, StandaloneScaffoldIntent,
    StandaloneScaffoldPlanned, StandaloneScaffoldRefusal,
};
pub use targets::{CatalogueSourceArg, DraftId, TargetAddArgs, TokenVerified};
pub use tray::{
    TrayCapability, TrayCloseNotice, TrayInfo, TrayNoticeChoice, TrayNoticeRegistration,
    TRAY_CHANGED,
};
pub use updater::{UpdateCheck, UpdateInstallArgs, UpdateInstallResult};

/// What every failed command returns: the core's serialisable error projection.
pub use apprafter_core::UiError;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{ALLOWED_WHILE_LOCKED, COMMANDS};

    #[test]
    fn command_names_are_unique() {
        let unique: BTreeSet<_> = COMMANDS.iter().collect();
        assert_eq!(unique.len(), COMMANDS.len(), "{COMMANDS:?}");
    }

    #[test]
    fn what_a_locked_app_answers_is_a_unique_subset_of_the_commands() {
        let unique: BTreeSet<_> = ALLOWED_WHILE_LOCKED.iter().collect();
        assert_eq!(unique.len(), ALLOWED_WHILE_LOCKED.len());
        for name in ALLOWED_WHILE_LOCKED {
            assert!(COMMANDS.contains(name), "{name} is not a command");
        }
    }

    /// What src-tauri/build.rs does with the file. At module level: inside a function body
    /// `include!` parses an expression and rejects the `pub const` items.
    mod included_as_build_rs_does {
        include!("commands.rs");
    }

    #[test]
    fn commands_rs_compiles_when_included_elsewhere() {
        assert_eq!(included_as_build_rs_does::COMMANDS, COMMANDS);
        assert_eq!(
            included_as_build_rs_does::ALLOWED_WHILE_LOCKED,
            ALLOWED_WHILE_LOCKED
        );
    }
}
