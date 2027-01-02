// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Writes `desktop/src/ipc/generated/`: the TypeScript declarations of every type that crosses
//! IPC (ts-rs), the command, error-code and event names (`commands.ts`, `errors.ts`,
//! `events.ts`) from this crate's constants, the core's error codes and target constants
//! (`core-errors.ts`, `target.ts`), the lock's constants (`lock.ts`),
//! `fixtures/target-names.json`, the core's own answers to the target-name rule, and
//! `fixtures/ui-errors.json`, the core's own projections of the errors the UI maps to actions.
//! `fixtures/d5-reports.json` and `fixtures/d5-reports.ts` are the D.5 fixture pack
//! (WI-663): one serialized `Value`'s pretty body, cut twice — the JSON artifact's own
//! terminating newline stays outside the TS literal, whose `satisfies` attaches to the
//! value. `fixtures/h1-access.json` and `fixtures/h1-access.ts` are the H1 access-state
//! pack (WI-665): the same one-`Value`-cut-twice discipline for the nine access scenes.
//! `fixtures/h1-screens.json` and `fixtures/h1-screens.ts` are the H1 screen pack
//! (WI-670): the same discipline for the fifty family answers the H1 screens read, with
//! the access pack's own target and fence sample. `fixtures/d5-matrix.json` and
//! `fixtures/d5-matrix.ts` are the strict Core read-screen matrix pack (WI-685): the
//! same discipline for the twenty-two landed matrix cases. `fixtures/d5-reach.json`
//! and `fixtures/d5-reach.ts` are the owned-input reach pack (WI-689): the same
//! discipline for the two genuine disk-backed cases (WI-688's producers) — the
//! failed-open status read and the `target show` server-type projection.
//!
//! Running it IS the regeneration: `just desktop-ipc-types`. The output is committed, and
//! `scripts/check-desktop-ipc-types.sh` (CI, `just desktop-check`) fails when a fresh export
//! differs from the git index.
//!
//! Everything is written to a temporary directory first and copied over the committed one at the
//! end. ts-rs merges a second type into an existing file by seeking past its own first line, so
//! it must never see a committed file that carries the SPDX line in front of that one.
//!
//! The rendering half is [`render_into`] with [`ts_config`]: an explicit output root in, the
//! generated files out — no knowledge of the committed destination. [`preview_d5_bindings_manifest`]
//! renders it into two owned tempdirs and pins the D.5 contract without touching the committed
//! tree; only `export_the_typescript_bindings` ever removes or copies over the committed one.
#![cfg(feature = "ts")]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use apprafter_core::apps::add_hints::{AddHints, DefaultEnvironmentHint, NamespaceHint};
use apprafter_core::apps::remove::execute::{RemovalReceipt, RemoveApplied};
use apprafter_core::apps::remove::prepare::NoRemovePlan;
use apprafter_core::apps::restart::execute::RestartApplied;
use apprafter_core::apps::restart::prepare::NoRestartPlan;
use apprafter_core::apps::rollback::execute::RollbackExecuted;
use apprafter_core::apps::rollback::prepare::NoRollbackPlan;
use apprafter_core::apps::rotate_credentials::{
    NoRotateCredentialsPlan, RotateClaimOutcome, RotateClaimReceipt, RotateCredentialsExecuted,
    RotationClaimTarget,
};
use apprafter_core::apps::scaffold::{
    GitignoreDone, GitignorePlan, LegacyCleanupDone, LegacyModuleCleanup, LocalScaffoldGenerated,
    LocalScaffoldOutcome, LocalScaffoldReview, ManifestDone, NoLocalManifest, NoStandaloneScaffold,
    ReplacedManifest, StandaloneScaffoldGenerated, StandaloneScaffoldOutcome,
    StandaloneScaffoldReview,
};
use apprafter_core::apps::unpin::execute::UnpinExecuted;
use apprafter_core::apps::unpin::NoUnpinPlan;
use apprafter_core::apps::validate::SelectedValidation;
use apprafter_core::apps::{
    AppListRow, AppLogs, AppOpen, NamedRegistration, RegistrationApplied, UnhealthyAck,
};
use apprafter_core::backup::{
    BackupCheckExecuted, BackupConditionView, BackupCreateExecuted, BackupDisableExecuted,
    BackupEnableExecuted, BackupExportExecuted, BackupJobKind, BackupJobOutcomeKind,
    BackupJobSummary, BackupListReport, BackupPruneExecuted, BackupRepoSource,
    BackupRestoreExecuted, BackupRunExecuted, BackupRunnerStatus, BackupScheduleConfig,
    BackupSetExecuted, BackupSnapshotDetail, BackupSnapshotRow, BackupSnapshotSummaryMeta,
    BackupStagingMode, BackupStatusReport, BackupUnlockExecuted, NoBackupCreate, NoBackupDisable,
    NoBackupEnable, NoBackupExport, NoBackupMaintenance, NoBackupPrune, NoBackupRestore,
    NoBackupRun, NoBackupSet, RestoreSchedulePolicy, SnapshotManifestResource, SnapshotOriginKind,
    SnapshotUnfinishedRun,
};
use apprafter_core::cluster::ClusterReach;
use apprafter_core::data::db::{
    DbCreateExecuted, DbRemoveExecuted, NamedSharedDatabase, NoDbCreate, NoDbRemove,
    SharedDatabaseDetail, SharedDatabaseRow,
};
use apprafter_core::data::repo_creds::{
    NamedSourceCredential, NoRepoCredsAdd, NoRepoCredsRemove, NoRepoCredsRotate,
    RepoCredsAddExecuted, RepoCredsRemoveExecuted, RepoCredsRotateExecuted,
    SourceCredentialCondition, SourceCredentialDetail, SourceCredentialRow,
};
use apprafter_core::data::secret::{
    NoSecretRemove, NoSecretSeal, SealedSecretRow, SecretRemoveExecuted, SecretSealExecuted,
};
use apprafter_core::data::volume::{
    NamedSharedVolume, NoVolumeCreate, NoVolumeRemove, SharedVolumeDetail, SharedVolumeRow,
    VolumeCreateExecuted, VolumeRemoveExecuted,
};
use apprafter_core::data::BoundClaimRef;
use apprafter_core::doctor::{
    Check, CheckFix, CheckGroup, CheckId, CheckStatus, DoctorReport, GroupId, RenewWhy,
};
use apprafter_core::error::codes;
use apprafter_core::kube::{KubeErrorKind, KubeVersion};
use apprafter_core::lifecycle::{
    ApplyExecuted, ArgocdOpenOutcome, ClusterAccessStatus, ClusterBootstrapExecuted,
    DestroyExecuted, DestroyResourceSummary, ImportExecuted, NoApply, NoDestroy, NoImport,
    NoNodePrep, NoUp, NodePrepExecuted, SecretFetchSource, UpExecuted,
};
use apprafter_core::lock::{
    DropWhy, DroppedCache, DroppedSlot, FinishWhat, HelloKeyDeleted, HelloKeyGone, HolderBase,
    HolderBaseSource, HolderHardening, HolderUnavailableReason, KeyChangeFinished, KeysRotated,
    LockOnWay, LockReport, MachineLimit, PasswordAdvice, RotateKind, RotateRow, SlotAdded,
    SlotFate, SlotRef, SlotRefusalView, SlotRemoved, SlotView, StoreKeyLine, UnlockWindow,
    WayFallback, RECOMMENDED_PASSWORD_CHARS,
};
use apprafter_core::machine::{
    DeprecationView, MachineCatalogue, MachineOfferView, RegionLatency, RegionView,
};
use apprafter_core::migration::{
    MigrationApprovalFact, MigrationApproveExecuted, MigrationPlanRow, MigrationRejectExecuted,
    MigrationRejectionFact, NamedPlan, NoMigrationApproval, NoMigrationApprovalExecution,
    NoMigrationRejection, NoMigrationRejectionExecution,
};
use apprafter_core::networking::{
    CertExpiryKind, CertImportExecuted, DomainAddExecuted, DomainRemoveExecuted, DomainRow,
    EgressProfile, EgressSetExecuted, EgressStatus, FirewallPosture, FirewallToggleOutcome,
    ImportedCertRow, NetworkingDomainsReport, NoCertImport, NoDomainAdd, NoDomainRemove,
    NoFirewallToggle, TargetPublicIpReport, TargetPublicIpState,
};
use apprafter_core::node::NodeStatus;
use apprafter_core::platform::{
    AutoscaleMode, PlatformAutoscaleExecuted, PlatformEnvExecuted, PlatformFreezeExecuted,
    PlatformRecheckExecuted, PlatformReport, PlatformUnfreezeExecuted, PlatformUpgradeExecuted,
    RecheckOutcome, RescueExecuted,
};
use apprafter_core::provider::{SkipReason, TokenCheck, Verification, SUPPORTED_PROVIDERS};
use apprafter_core::secrets::{CacheKeyView, LockSlotKind, SecretsMode, SlotInfo};
use apprafter_core::session::{CliDefaultTarget, Identity, WhoamiReport, WhoamiTarget};
use apprafter_core::ssh::{SshKeyCandidate, SshKeyInfo};
use apprafter_core::status::{Health, StatusReport};
use apprafter_core::target::{
    validate_name, CliDefaultPointer, MachineSet, ProvisionedServer, ProvisionedState,
    PublicAddress, SkuCheck, TargetAdded, TargetListReport, TargetRemoved, TargetRenamed,
    TargetRenewed, TargetReport, TargetSummary, TargetUsed, TokenPresence, UnreadableTarget,
};
use apprafter_core::tools::{
    HintOs, InstallHint, ToolId, ToolProblem, ToolStatus, ToolchainReport,
};
use apprafter_core::top::{Line, LineView, TopRead};
use apprafter_core::{
    ActivePointerChange, ChangeAction, CoreError, Outcome, PathSource, PlanClass, PlannedChange,
};
use apprafter_desktop_ipc::{
    errors, AddSourceManifest, AddSourceRead, AppAddForm, AppAddFormRefusal, AppAddPrepared,
    AppInfo, AppRemoveForm, AppRemovePrepared, AppRemoveScope, AppRestartForm, AppRestartPrepared,
    AppRestartScope, AppRollbackDestination, AppRollbackForm, AppRollbackPrepared,
    AppRollbackScope, AppRotateCredentialsForm, AppRotateCredentialsPrepared, AppUnpinForm,
    AppUnpinPrepared, AuthInfo, AuthMethod, AuthOutcome, AutoLock, BackupCheckForm,
    BackupCheckPrepared, BackupCreateForm, BackupCreatePrepared, BackupDisableForm,
    BackupDisablePrepared, BackupEnableForm, BackupEnablePrepared, BackupExportForm,
    BackupExportPrepared, BackupListForm, BackupPruneForm, BackupPrunePrepared, BackupRestoreForm,
    BackupRestorePrepared, BackupRunForm, BackupRunPrepared, BackupSetForm, BackupSetPrepared,
    BackupShowForm, BackupUnlockForm, BackupUnlockPrepared, CancelledBy, CatalogueSourceArg,
    CertImportForm, CertImportPrepared, CheckGap, DbCreateForm, DbCreatePrepared, DbRemoveForm,
    DbRemovePrepared, DomainAddForm, DomainAddPrepared, DomainRemoveForm, DomainRemovePrepared,
    DraftId, EgressSetForm, EgressSetPrepared, ExtraWhy, FirewallToggleForm,
    FirewallTogglePrepared, GapReason, Gesture, HeldLocalScaffold, HeldStandaloneScaffold, InboxId,
    InboxItem, InboxKind, LifecycleApplyForm, LifecycleApplyPrepared, LifecycleArgocdCredsForm,
    LifecycleArgocdCredsOutcome, LifecycleBootstrapForm, LifecycleBootstrapPrepared,
    LifecycleDestroyForm, LifecycleDestroyPrepared, LifecycleImportForm, LifecycleImportPrepared,
    LifecycleKubeconfigForm, LifecycleKubeconfigOutcome, LifecycleOpenArgocdForm, LifecycleUpForm,
    LifecycleUpPrepared, LiveRead, LocalScaffoldArgs, LocalScaffoldConfidence,
    LocalScaffoldDetection, LocalScaffoldPlanned, LocalScaffoldRefusal, LocalScaffoldRuntimeChoice,
    LocalScaffoldSuggestions, LockOffPlan, LockOnPlan, LockOnWayArg, LockOnWays, LockReason,
    LockSectionInfo, LockState, MigrationApproveForm, MigrationApprovePrepared,
    MigrationRejectForm, MigrationRejectPrepared, Navigate, NavigationSection, NewRecoveryKeyView,
    NodePrepForm, NodePrepPrepared, NoticePermission, NoticePermissionIntroduction,
    NoticePermissionOutcome, NotifierInfo, NotifierState, OpEvent, OpId, OpState, OpSummary, Os,
    OutputStream, PlanView, PlatformAutoscaleSetForm, PlatformAutoscaleSetPrepared,
    PlatformEnvSetForm, PlatformEnvSetPrepared, PlatformFreezeForm, PlatformFreezePrepared,
    PlatformRecheckArgs, PlatformRescueForm, PlatformRescuePrepared, PlatformUnfreezeForm,
    PlatformUnfreezePrepared, PlatformUpgradeForm, PlatformUpgradePrepared, Quitting, ReadId,
    Refresh, RepoCredsAddForm, RepoCredsAddPrepared, RepoCredsRemoveForm, RepoCredsRemovePrepared,
    RepoCredsRotateForm, RepoCredsRotatePrepared, RotateAgain, RotateAnswered, RotatePlan,
    RotateQuestionView, SecretRemoveForm, SecretRemovePrepared, SecretSealEntryForm,
    SecretSealForm, SecretSealPrepared, SecretsInfo, SessionEvents, Settings, SlotAddPlan,
    StandaloneScaffoldArgs, StandaloneScaffoldIntent, StandaloneScaffoldPlanned,
    StandaloneScaffoldRefusal, Subscribed, SubscriptionId, TargetAccessForm, TargetAddArgs,
    TargetPulse, Theme, TokenVerified, TrayCapability, TrayCloseNotice, TrayInfo, TrayNoticeChoice,
    TrayNoticeRegistration, UiError, UnavailableReason, UpdateCheck, UpdateInstallArgs,
    UpdateInstallResult, VolumeCreateForm, VolumeCreatePrepared, VolumeRemoveForm,
    VolumeRemovePrepared, WindowVisibility, ALLOWED_WHILE_LOCKED, COMMANDS, INBOX_CHANGED,
    LOCK_CHANGED, NAVIGATE, PULSE_CHANGED, QUITTING, STORE_CHANGED, TRAY_CHANGED,
    WINDOW_VISIBILITY,
};
use cli_core::Tier;
use ts_rs::TS;

/// The D.5 UI fixture pack (WI-663): the sixteen fixed-epoch live reads and their paired
/// JSON/TS artifacts, built from the core's committed fixture producers.
#[path = "support/d5_fixtures.rs"]
mod d5_fixtures;

/// The H1 access-state pack (WI-665): the nine access scenes' reaches at the core
/// fixtures' fixed epoch plus the separate fence sample, built from the core's own
/// fixture producers and error projections, with their paired JSON/TS artifacts.
#[path = "support/h1_access_fixtures.rs"]
mod h1_access_fixtures;

/// The H1 screen pack (WI-670): the fifty fixed-epoch family answers the H1 screens
/// read — the D.5 pack's sixteen cases moved unchanged, the core's seventeen richer
/// scenes through the real envelope constructors, the explicit constructor-only error
/// projections, and the access pack's own target and fence — with their paired JSON/TS
/// artifacts.
#[path = "support/h1_screen_fixtures.rs"]
mod h1_screen_fixtures;

/// The strict Core read-screen matrix pack (WI-685): the twenty-two typed matrix cases
/// the landed core producers (`fixtures::report::matrix`, WI-683) answer — one `status`,
/// three `top` and eighteen `node status` — through the desktop's real envelope
/// constructors, with their paired JSON/TS artifacts.
#[path = "support/d5_matrix_fixtures.rs"]
mod d5_matrix_fixtures;

/// The owned-input reach pack (WI-689): the two genuine disk-backed cases the landed
/// core producers (`fixtures::report::reach`, WI-688) answer over a store they seed
/// inside their own scratch root — the failed-open `status` read of an unprovisioned
/// target and the `target show` server-type projection — through the desktop's real
/// envelope constructor, with their paired JSON/TS artifacts.
#[path = "support/d5_reach_fixtures.rs"]
mod d5_reach_fixtures;

const SPDX: &str = "// SPDX-License-Identifier: FSL-1.1-Apache-2.0\n";
/// The prefix every code in [`errors::ALL`] carries; the rest, upper-cased, is its key.
const ERROR_PREFIX: &str = "apprafter::desktop::";
/// desktop/biome.json `lineWidth`: an array that fits stays on one line, as Biome writes it.
const LINE_WIDTH: usize = 100;

/// Exports each type with its dependencies (`export_all`): `UiError.fields` pulls in ts-rs's
/// `JsonValue` (`serde_json/JsonValue.ts`), `OpEvent` the core's `Outcome`.
macro_rules! export_all {
    ($cfg:expr; $($ty:ty),+ $(,)?) => {
        $(
            <$ty as TS>::export_all($cfg)
                .unwrap_or_else(|e| panic!("exporting {}: {e}", stringify!($ty)));
        )+
    };
}

/// The committed-tree writers take this one lock: `export_the_typescript_bindings`
/// removes and rewrites the whole committed directory while
/// `export_d5_reach_fixtures_selective` checks the very same tree. Held for each
/// test's whole body, it makes the delete/rewrite window and the existence checks
/// meet only serially — the two once raced under libtest's parallelism, failing
/// "neither a new output nor an existing committed file" on a file the rewrite had
/// just removed. The preview test renders into owned tempdirs alone and stays
/// concurrent.
static WRITES: Mutex<()> = Mutex::new(());

/// The lock, poisoned-holder-proof like every other mutex here.
fn writes() -> MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn export_the_typescript_bindings() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    if dest.exists() {
        fs::remove_dir_all(&dest).unwrap();
    }
    for file in &files {
        let to = dest.join(file);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(tmp.path().join(file), &to).unwrap();
    }
}

/// Renders the whole current surface into two independent owned tempdirs and pins the D.5
/// contract: the same exact file set, byte-identical renders, a sorted FNV1a64 manifest
/// sidecar inside the retained second root, and the required D.5 files, id aliases and
/// event names. The preview is self-contained — it performs no product reads or writes, so
/// it may run concurrently with the installer test; the coordinator's manifest comparison
/// against the committed tree guards exact old-output compatibility, byte for byte.
#[test]
fn preview_d5_bindings_manifest() {
    let root1 = tempfile::tempdir().unwrap();
    let root2 = tempfile::tempdir().unwrap();
    let files1 = render_into(root1.path());
    let files2 = render_into(root2.path());

    // The manifest sidecar — one `path ⇥ bytes ⇥ fnv1a64` line per generated file, sorted
    // by path. It lives inside the second root and is not part of the generated set. The
    // root is kept before any assertion can panic: the parent hashes the retained bytes.
    let manifest = manifest_lines(root2.path(), &files2);
    fs::write(root2.path().join("preview-manifest.txt"), &manifest).unwrap();
    let kept_root = root2.keep();
    println!("preview kept root: {}", kept_root.display());
    println!("--- preview-manifest.txt ---");
    print!("{manifest}");

    // Determinism: two renders of one surface agree exactly, set and bytes.
    assert_eq!(files1, files2, "two renders disagree on the file set");
    for file in &files2 {
        let left = fs::read(root1.path().join(file)).unwrap();
        let right = fs::read(kept_root.join(file)).unwrap();
        assert_eq!(left, right, "{}: renders differ", file.display());
    }

    // Self-contained render: no product reads or writes here. The command surfaces are
    // pinned at the source and the coordinator's manifest comparison guards exact old
    // compatibility with the committed tree. WI-951 added the two tray commands, and the
    // correction v2 made them answered while locked (the allowlist grew 8 to 10); WI-953 added
    // the three readiness commands, answered while locked too (57 / 13); WI-993 added
    // the two foreground authorization commands, unlocked-only (59 / 13); WI-997 added
    // the one introduction take (60 / 13). D.6 adds two unlocked-only reads: the
    // app list (WI-1053) and the app status (WI-1057) — 62 / 13. The app-logs
    // operation (WI-1065) adds one more unlocked-only command — 63 / 13. The
    // app-open operation (WI-1070) adds one more unlocked-only command — 64 / 13.
    // The Add wizard's one local source inspection (WI-1081) adds one more
    // unlocked-only command — 65 / 13. The Add wizard's registration
    // prepare (WI-1085) adds one more unlocked-only command — 66 / 13. The
    // Add wizard's LOCAL Generate surface (WI-1089) adds two more
    // unlocked-only commands — 68 / 13. The Remove confirmation's prepare
    // (WI-1099) adds one more unlocked-only command — 69 / 13. The Restart
    // confirmation's prepare (WI-1106) adds one more unlocked-only
    // command — 70 / 13. The Rollback confirmation's prepare (WI-1116)
    // adds one more unlocked-only command — 71 / 13. The Unpin
    // confirmation's prepare (WI-1123) adds one more unlocked-only
    // command — 72 / 13. The Validate door's one local read (WI-1131) adds
    // one more unlocked-only command — 73 / 13. The STANDALONE scaffold's
    // one prepare (WI-1134) adds one more unlocked-only command — 74 / 13.
    // The Add form's one target-hints read (WI-1163) adds one more
    // unlocked-only command — 77 / 13. The MigrationPlan approval's
    // prepare (WI-1185) adds one more unlocked-only command — 78 / 13.
    // The platform-scope rejection prepare (WI-1182) adds one more — 79 / 13.
    // D.8a (WI-1194) adds four unlocked-only SharedDatabase commands — 83 / 13.
    // D.8b (WI-1195) adds four unlocked-only SharedVolume commands — 87 / 13.
    // D.8c (WI-1196) adds three unlocked-only SealedSecret commands — 90 / 13.
    // D.8d (WI-1197) adds five unlocked-only SourceCredential commands — 95 / 13.
    // D.9 (WI-1200) adds eight unlocked-only Networking commands — 103 / 13.
    // D.10 (WI-1203) adds seven unlocked-only Platform commands — 110 / 13.
    // D.11 (WI-1207) adds thirteen unlocked-only Backup/Export/Restore commands — 123 / 13.
    // D.12 (WI-440 / WI-1210) adds eleven unlocked-only Lifecycle & Node Prep commands — 134 / 13.
    // D.4b-g1b (WI-509) adds one unlocked-only slot remove plan command — 135 / 13.
    // D.4b-g2b (WI-511) adds three unlocked-only Protect ways / slot add commands — 138 / 13.
    // D.4b-g3b (WI-513) adds four unlocked-only key-change commands — 142 / 13.
    // D.6 (WI-1253) adds one unlocked-only app rotate-credentials prepare command — 145 / 13.
    assert_eq!(COMMANDS.len(), 145);
    assert_eq!(ALLOWED_WHILE_LOCKED.len(), 13);
    assert!(COMMANDS.contains(&"app_list") && !ALLOWED_WHILE_LOCKED.contains(&"app_list"));
    assert!(COMMANDS.contains(&"app_status") && !ALLOWED_WHILE_LOCKED.contains(&"app_status"));
    assert!(
        COMMANDS.contains(&"op_start_app_logs")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_logs")
    );
    assert!(
        COMMANDS.contains(&"op_start_app_open")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_open")
    );
    assert!(
        COMMANDS.contains(&"add_source_inspect")
            && !ALLOWED_WHILE_LOCKED.contains(&"add_source_inspect")
    );
    assert!(
        COMMANDS.contains(&"op_start_app_add_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_add_prepare")
    );
    // The Remove confirmation's prepare (WI-1099): unlocked-only, like every
    // command beside it.
    assert!(
        COMMANDS.contains(&"op_start_app_remove_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_remove_prepare")
    );
    // The Restart confirmation's prepare (WI-1106): unlocked-only, like every
    // command beside it.
    assert!(
        COMMANDS.contains(&"op_start_app_restart_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_restart_prepare")
    );
    assert!(
        COMMANDS.contains(&"op_start_app_rotate_credentials_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_rotate_credentials_prepare")
    );
    // The Rollback confirmation's prepare (WI-1116): unlocked-only, like
    // every command beside it.
    assert!(
        COMMANDS.contains(&"op_start_app_rollback_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_rollback_prepare")
    );
    // The Unpin confirmation's prepare (WI-1123): unlocked-only, like
    // every command beside it.
    assert!(
        COMMANDS.contains(&"op_start_app_unpin_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_app_unpin_prepare")
    );
    // The MigrationPlan approval's prepare (WI-1185): unlocked-only, like
    // every command beside it — an approval is one user decision, never
    // answered while locked.
    assert!(
        COMMANDS.contains(&"op_start_migration_approve_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_migration_approve_prepare")
    );
    // The platform-scope MigrationPlan rejection's prepare (WI-1182): unlocked-only,
    // OS-confirmed via op_execute, never allowed while locked.
    assert!(
        COMMANDS.contains(&"op_start_migration_reject_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"op_start_migration_reject_prepare")
    );
    // The Add wizard's LOCAL Generate surface (WI-1089): both unlocked-only,
    // like every command beside them.
    assert!(
        COMMANDS.contains(&"add_scaffold_suggest")
            && !ALLOWED_WHILE_LOCKED.contains(&"add_scaffold_suggest")
    );
    assert!(
        COMMANDS.contains(&"add_scaffold_prepare")
            && !ALLOWED_WHILE_LOCKED.contains(&"add_scaffold_prepare")
    );
    for name in [
        "AppListRow.ts",
        "AppListHealth.ts",
        "BundleHealth.ts",
        "Health.ts",
        // WI-1057: the named registration's whole answer and its dependency closure.
        "NamedRegistration.ts",
        "RegistrationStatus.ts",
        // WI-1157: the registration's own diagnostics ride the same answer — each
        // condition/history/resource fact renders into its own file through the closure.
        "RegistrationCondition.ts",
        "RegistrationConditions.ts",
        "RegistrationHistoryEntry.ts",
        "TrackedResourceRow.ts",
        "WorkloadRef.ts",
        "WorkloadDetail.ts",
        "CrFacts.ts",
        "PodFacts.ts",
        "NoPodRead.ts",
        "SiblingFacts.ts",
        "SelectedWorkload.ts",
        // WI-1161: the bundle overview rides the same answer — the overview state, the
        // two bulk reads' state, and the per-workload row and pod-count facts.
        "BundleSummary.ts",
        "SummaryListRead.ts",
        "WorkloadPodCounts.ts",
        "WorkloadSummaryRow.ts",
        // WI-1065: the application-logs outcome and its dependency closure.
        "AppLogs.ts",
        "NoLogsRead.ts",
        "LogsEnd.ts",
        "LogsCounts.ts",
        // WI-1070: the application-open outcome and its dependency closure, the
        // readiness fact riding OpEvent's Ready arm, and the typed unhealthy
        // acknowledgment the command's arguments carry.
        "AppOpen.ts",
        "NoOpenRead.ts",
        "OpenResolution.ts",
        "ForwardEnd.ts",
        "ServiceInfo.ts",
        "OpenReady.ts",
        "UnhealthyAck.ts",
        // WI-1081: the local source inspection's report and its dependency
        // closure — the two halves and everything they carry.
        "AddSourceRead.ts",
        "AddSourceManifest.ts",
        "ManifestReadUnavailable.ts",
        "CheckoutSource.ts",
        "SourceSuggestion.ts",
        "SourceUnavailable.ts",
        "SelectedManifestRead.ts",
        "UnreadableWhy.ts",
        "ManifestFacts.ts",
        // WI-1085: the Add wizard's registration wire — the form the page
        // fills, its typed refusals, the prepare answer and its dependency
        // closure (the gate and probe enums, the core prepare's refusal and
        // the confirmed execution's outcome).
        "AppAddForm.ts",
        "AppAddFormRefusal.ts",
        "AppAddPrepared.ts",
        "CoverageGate.ts",
        "NoRegistration.ts",
        "ProbeUnavailable.ts",
        "RegistrationApplied.ts",
        "RegistrationNotice.ts",
        // WI-1165: the notice's concrete provider-specific setup — the remedy
        // (safe PAT page, read scopes, suggested name and org-level prefix)
        // riding the post-write coverage notice.
        "RegistrationCoverageSetup.ts",
        // WI-1163: the Add form's two best-effort target hints — the typed
        // answer and its two halves with their honest arms.
        "AddHints.ts",
        "DefaultEnvironmentHint.ts",
        "NamespaceHint.ts",
        // WI-1099: the Remove wire — the four-choice form, the scope choice,
        // the prepare answer and its dependency closure (the core review's
        // typed refusals and the missing identity fact), and the confirmed
        // execution's outcome with its per-member receipts.
        "AppRemoveForm.ts",
        "AppRemoveScope.ts",
        "AppRemovePrepared.ts",
        "NoRemovePlan.ts",
        "MissingIdentity.ts",
        "NoRemoveExecution.ts",
        "RemoveApplied.ts",
        "RemovalReceipt.ts",
        "FinalizersFact.ts",
        "DeleteFact.ts",
        // WI-1110: the Restart wire — the three-choice form, the scope
        // choice, the prepare answer and its dependency closure (the core
        // prepare's typed refusals, the restart review and its
        // per-workload facts), and the confirmed execution's typed
        // outcome with its per-workload receipts (the roll and record
        // facts).
        "AppRestartForm.ts",
        "AppRestartScope.ts",
        "AppRestartPrepared.ts",
        "AppRotateCredentialsForm.ts",
        "AppRotateCredentialsPrepared.ts",
        "RotationClaimTarget.ts",
        "NoRotateCredentialsPlan.ts",
        "RotateClaimOutcome.ts",
        "RotateClaimReceipt.ts",
        "RotateCredentialsExecuted.ts",
        "NoRestartPlan.ts",
        "RestartObject.ts",
        "RestartReview.ts",
        "WorkloadRestart.ts",
        "RestartApplied.ts",
        "NoRestartExecution.ts",
        "RestartReceipt.ts",
        "RollFact.ts",
        "RecordFact.ts",
        // WI-1116: the Rollback wire — the four-choice form (with both
        // choices' own files), the prepare answer and its dependency
        // closure (the core prepare's typed refusals, the object and the
        // widen causes they name), and the confirmed execution's typed
        // receipt with the ONE write's facts (the patch and the pin
        // apply).
        "AppRollbackForm.ts",
        "AppRollbackScope.ts",
        "AppRollbackDestination.ts",
        "AppRollbackPrepared.ts",
        "NoRollbackPlan.ts",
        "RollbackObject.ts",
        "WidenedBy.ts",
        "RollbackExecuted.ts",
        "NoRollbackExecution.ts",
        "RevisionPatchFact.ts",
        "PinApplyFact.ts",
        // WI-1123: the Unpin wire — the three-choice form (the workload
        // REQUIRED, unknown fields refused at the form), the prepare answer
        // and its dependency closure (the core prepare's typed refusals,
        // with the object they name), and the confirmed execution's typed
        // receipt with the ONE write's release fact.
        "AppUnpinForm.ts",
        "AppUnpinPrepared.ts",
        "NoUnpinPlan.ts",
        "UnpinExecuted.ts",
        "UnpinReleaseFact.ts",
        "NoUnpinExecution.ts",
        // WI-1185: the MigrationPlan approval wire — the three-choice form
        // (the exact row address, unknown fields refused at the form), the
        // prepare answer (the whole typed detail beside the held review,
        // the OS gesture pinned on the wire) and its dependency closure
        // (the core prepare's typed refusals), and the confirmed
        // execution's typed receipt with the ONE write's fact and the
        // stale-review refusal.
        "MigrationApproveForm.ts",
        "MigrationApprovePrepared.ts",
        "NoMigrationApproval.ts",
        "MigrationApproveExecuted.ts",
        "MigrationApprovalFact.ts",
        "NoMigrationApprovalExecution.ts",
        "MigrationRejectForm.ts",
        "MigrationRejectPrepared.ts",
        "NoMigrationRejection.ts",
        "MigrationRejectExecuted.ts",
        "MigrationRejectionFact.ts",
        "NoMigrationRejectionExecution.ts",
        "BoundClaimRef.ts",
        "SharedDatabaseRow.ts",
        "SharedDatabaseDetail.ts",
        "NamedSharedDatabase.ts",
        "DbCreateForm.ts",
        "DbCreatePrepared.ts",
        "DbCreateExecuted.ts",
        "NoDbCreate.ts",
        "DbRemoveForm.ts",
        "DbRemovePrepared.ts",
        "DbRemoveExecuted.ts",
        "NoDbRemove.ts",
        // D.8b (WI-1195): SharedVolume wire
        "SharedVolumeRow.ts",
        "SharedVolumeDetail.ts",
        "NamedSharedVolume.ts",
        "VolumeCreateForm.ts",
        "VolumeCreatePrepared.ts",
        "VolumeCreateExecuted.ts",
        "NoVolumeCreate.ts",
        "VolumeRemoveForm.ts",
        "VolumeRemovePrepared.ts",
        "VolumeRemoveExecuted.ts",
        "NoVolumeRemove.ts",
        // D.8c (WI-1196): SealedSecret wire
        "SealedSecretRow.ts",
        "SecretSealEntryForm.ts",
        "SecretSealForm.ts",
        "SecretSealPrepared.ts",
        "SecretSealExecuted.ts",
        "NoSecretSeal.ts",
        "SecretRemoveForm.ts",
        "SecretRemovePrepared.ts",
        "SecretRemoveExecuted.ts",
        "NoSecretRemove.ts",
        // D.8d (WI-1197): SourceCredential wire
        "SourceCredentialCondition.ts",
        "SourceCredentialRow.ts",
        "SourceCredentialDetail.ts",
        "NamedSourceCredential.ts",
        "RepoCredsAddForm.ts",
        "RepoCredsAddPrepared.ts",
        "RepoCredsAddExecuted.ts",
        "NoRepoCredsAdd.ts",
        "RepoCredsRotateForm.ts",
        "RepoCredsRotatePrepared.ts",
        "RepoCredsRotateExecuted.ts",
        "NoRepoCredsRotate.ts",
        "RepoCredsRemoveForm.ts",
        "RepoCredsRemovePrepared.ts",
        "RepoCredsRemoveExecuted.ts",
        "NoRepoCredsRemove.ts",
        // D.9 (WI-1200): Networking wire
        "CertExpiryKind.ts",
        "DomainRow.ts",
        "ImportedCertRow.ts",
        "FirewallPosture.ts",
        "NetworkingDomainsReport.ts",
        "DomainAddForm.ts",
        "DomainAddPrepared.ts",
        "DomainAddExecuted.ts",
        "NoDomainAdd.ts",
        "DomainRemoveForm.ts",
        "DomainRemovePrepared.ts",
        "DomainRemoveExecuted.ts",
        "NoDomainRemove.ts",
        "CertImportForm.ts",
        "CertImportPrepared.ts",
        "CertImportExecuted.ts",
        "NoCertImport.ts",
        "EgressProfile.ts",
        "EgressStatus.ts",
        "EgressSetForm.ts",
        "EgressSetPrepared.ts",
        "EgressSetExecuted.ts",
        "TargetPublicIpState.ts",
        "TargetPublicIpReport.ts",
        "FirewallToggleForm.ts",
        "FirewallTogglePrepared.ts",
        "FirewallToggleOutcome.ts",
        "NoFirewallToggle.ts",
        // D.10 (WI-1203): Platform operations & rescue wire contracts.
        "AutoscaleMode.ts",
        "RecheckOutcome.ts",
        "PlatformRecheckArgs.ts",
        "PlatformRecheckExecuted.ts",
        "PlatformUpgradeForm.ts",
        "PlatformUpgradePrepared.ts",
        "PlatformUpgradeExecuted.ts",
        "PlatformFreezeForm.ts",
        "PlatformFreezePrepared.ts",
        "PlatformFreezeExecuted.ts",
        "PlatformUnfreezeForm.ts",
        "PlatformUnfreezePrepared.ts",
        "PlatformUnfreezeExecuted.ts",
        "PlatformRescueForm.ts",
        "PlatformRescuePrepared.ts",
        "RescueExecuted.ts",
        "PlatformAutoscaleSetForm.ts",
        "PlatformAutoscaleSetPrepared.ts",
        "PlatformAutoscaleExecuted.ts",
        "PlatformEnvSetForm.ts",
        "PlatformEnvSetPrepared.ts",
        "PlatformEnvExecuted.ts",
        // D.11 (WI-1207): Backups, export, and restore wire contracts.
        "BackupJobKind.ts",
        "BackupJobOutcomeKind.ts",
        "BackupScheduleConfig.ts",
        "BackupJobSummary.ts",
        "BackupRunnerStatus.ts",
        "BackupConditionView.ts",
        "BackupStatusReport.ts",
        "BackupRepoSource.ts",
        "BackupListForm.ts",
        "SnapshotOriginKind.ts",
        "BackupSnapshotSummaryMeta.ts",
        "BackupSnapshotRow.ts",
        "BackupListReport.ts",
        "BackupShowForm.ts",
        "SnapshotUnfinishedRun.ts",
        "SnapshotManifestResource.ts",
        "BackupSnapshotDetail.ts",
        "BackupEnableForm.ts",
        "BackupEnablePrepared.ts",
        "BackupEnableExecuted.ts",
        "NoBackupEnable.ts",
        "BackupDisableForm.ts",
        "BackupDisablePrepared.ts",
        "BackupDisableExecuted.ts",
        "NoBackupDisable.ts",
        "BackupSetForm.ts",
        "BackupSetPrepared.ts",
        "BackupSetExecuted.ts",
        "NoBackupSet.ts",
        "BackupRunForm.ts",
        "BackupRunPrepared.ts",
        "BackupRunExecuted.ts",
        "NoBackupRun.ts",
        "BackupStagingMode.ts",
        "BackupCreateForm.ts",
        "BackupCreatePrepared.ts",
        "BackupCreateExecuted.ts",
        "NoBackupCreate.ts",
        "BackupExportForm.ts",
        "BackupExportPrepared.ts",
        "BackupExportExecuted.ts",
        "NoBackupExport.ts",
        "BackupCheckForm.ts",
        "BackupCheckPrepared.ts",
        "BackupCheckExecuted.ts",
        "NoBackupMaintenance.ts",
        "BackupUnlockForm.ts",
        "BackupUnlockPrepared.ts",
        "BackupUnlockExecuted.ts",
        "BackupPruneForm.ts",
        "BackupPrunePrepared.ts",
        "BackupPruneExecuted.ts",
        "NoBackupPrune.ts",
        "RestoreSchedulePolicy.ts",
        "BackupRestoreForm.ts",
        "BackupRestorePrepared.ts",
        "BackupRestoreExecuted.ts",
        "NoBackupRestore.ts",
        // WI-1089: the Add wizard's LOCAL Generate wire — the request, the
        // suggestions DTO and its closure, the held ready answer and its
        // typed refusals over the CORE's own review/refusal types, and the
        // execute outcome with its gitignore effects.
        "LocalScaffoldArgs.ts",
        "LocalScaffoldSuggestions.ts",
        "LocalScaffoldDetection.ts",
        "LocalScaffoldConfidence.ts",
        "LocalScaffoldRuntimeChoice.ts",
        "LocalScaffoldPlanned.ts",
        "HeldLocalScaffold.ts",
        "LocalScaffoldRefusal.ts",
        "LocalScaffoldReview.ts",
        "NoLocalManifest.ts",
        "GitignorePlan.ts",
        "LocalScaffoldGenerated.ts",
        "LocalScaffoldOutcome.ts",
        "GitignoreDone.ts",
        "UpdateCheck.ts",
        "UpdateInstallArgs.ts",
        "UpdateInstallResult.ts",
    ] {
        assert!(files2.contains(Path::new(name)), "{name} missing");
    }
    assert!(
        files2.contains(Path::new("commands.ts")),
        "commands.ts missing"
    );
    assert!(
        files2.contains(Path::new("Outcome.ts")),
        "Outcome.ts missing"
    );

    // Every concrete `Outcome<T>` renders the one generic declaration: the JSON-value root
    // and the node lifecycle's typed outcome agree byte for byte.
    let outcome_cfg = ts_config(&kept_root);
    assert_eq!(
        Outcome::<serde_json::Value>::decl(&outcome_cfg),
        Outcome::<NodeStatus>::decl(&outcome_cfg),
    );
    let outcome = fs::read_to_string(kept_root.join("Outcome.ts")).unwrap();
    assert!(outcome.contains("export type Outcome<T>"), "{outcome}");
    assert!(outcome.contains("result: T"), "{outcome}");

    // The required D.5 files: the ten read/health shapes and the eleven notifier DTOs, as
    // this crate's and the core's own modules declare them, plus both Line wire files:
    // Line.ts renders through the `ts(as)` view inline, and LineView.ts exists because
    // LineView is an explicit root (the `ts(as)` dependency is transitive only, never the
    // view itself). No total count is asserted and no generic-instantiation file is named.
    let required = [
        "ReadId.ts",
        "LiveRead.ts",
        "Section.ts",
        "StatusReport.ts",
        "TopRead.ts",
        "NodeStatus.ts",
        "PlatformReport.ts",
        "ClusterReach.ts",
        "Health.ts",
        "Line.ts",
        "LineView.ts",
        "CheckGap.ts",
        "GapReason.ts",
        "InboxId.ts",
        "InboxItem.ts",
        "InboxKind.ts",
        "Navigate.ts",
        "NavigationSection.ts",
        "NotifierInfo.ts",
        "NotifierState.ts",
        "TargetPulse.ts",
        "WindowVisibility.ts",
    ];
    for name in required {
        assert!(
            files2.contains(Path::new(name)),
            "D.5 preview is missing {name}"
        );
    }

    // The fixture pack (WI-663): the pack type renders, both paired artifacts land in
    // `fixtures/`, and the pack's receipt field stays a plain `number` — the semantic
    // declaration the `satisfies` check later pins. The exact new-output closure is the
    // parent's preview business; no total file count is asserted here.
    for name in [
        "D5FixturePack.ts",
        "fixtures/d5-reports.json",
        "fixtures/d5-reports.ts",
    ] {
        assert!(
            files2.contains(Path::new(name)),
            "the D.5 fixture pack is missing {name}"
        );
    }
    let pack_type = fs::read_to_string(kept_root.join("D5FixturePack.ts")).unwrap();
    assert!(pack_type.contains("at: number"), "{pack_type}");

    // The H1 access-state pack (WI-665): the pack type renders, both paired artifacts
    // land in `fixtures/`, and the receipt field stays a plain `number` — the semantic
    // declaration the `satisfies` check later pins. Presence and shape only: the exact
    // new-output closure is the parent's preview business; no total count is asserted.
    for name in [
        "H1AccessFixtures.ts",
        "fixtures/h1-access.json",
        "fixtures/h1-access.ts",
    ] {
        assert!(
            files2.contains(Path::new(name)),
            "the H1 access-state pack is missing {name}"
        );
    }
    let h1_type = fs::read_to_string(kept_root.join("H1AccessFixtures.ts")).unwrap();
    assert!(h1_type.contains("at: number"), "{h1_type}");

    // The H1 screen pack (WI-670): the pack type renders, both paired artifacts land in
    // `fixtures/`, and the receipt field stays a plain `number` — the semantic
    // declaration the `satisfies` check later pins. Presence and shape only: the exact
    // new-output closure is the parent's preview business; no total count is asserted.
    for name in [
        "H1ScreenFixtures.ts",
        "fixtures/h1-screens.json",
        "fixtures/h1-screens.ts",
    ] {
        assert!(
            files2.contains(Path::new(name)),
            "the H1 screen pack is missing {name}"
        );
    }
    let h1_screen_type = fs::read_to_string(kept_root.join("H1ScreenFixtures.ts")).unwrap();
    assert!(h1_screen_type.contains("at: number"), "{h1_screen_type}");

    // The strict Core matrix pack (WI-685): the pack type renders, both paired artifacts
    // land in `fixtures/`, and the receipt field stays a plain `number`. Presence and
    // shape only: the exact new-output closure is the parent's preview business; no
    // total count is asserted.
    for name in [
        "D5MatrixFixtures.ts",
        "fixtures/d5-matrix.json",
        "fixtures/d5-matrix.ts",
    ] {
        assert!(
            files2.contains(Path::new(name)),
            "the strict Core matrix pack is missing {name}"
        );
    }
    let matrix_type = fs::read_to_string(kept_root.join("D5MatrixFixtures.ts")).unwrap();
    assert!(matrix_type.contains("at: number"), "{matrix_type}");

    // The owned-input reach pack (WI-689): the pack type renders, both paired artifacts
    // land in `fixtures/`, the receipt field stays a plain `number`, and the pack's
    // `server_type` map is projected to the camelCase `serverType` the wire carries.
    // Presence and shape only: the exact new-output closure is the parent's preview
    // business; no total count is asserted here.
    for name in [
        "D5ReachFixtures.ts",
        "fixtures/d5-reach.json",
        "fixtures/d5-reach.ts",
    ] {
        assert!(
            files2.contains(Path::new(name)),
            "the owned-input reach pack is missing {name}"
        );
    }
    let reach_type = fs::read_to_string(kept_root.join("D5ReachFixtures.ts")).unwrap();
    assert!(reach_type.contains("at: number"), "{reach_type}");
    assert!(reach_type.contains("serverType:"), "{reach_type}");

    // The id pins, in the old aliases' own format (`export type OpId = number;`).
    let inbox_id = fs::read_to_string(kept_root.join("InboxId.ts")).unwrap();
    assert!(
        inbox_id.contains("export type InboxId = string;"),
        "{inbox_id}"
    );
    let read_id = fs::read_to_string(kept_root.join("ReadId.ts")).unwrap();
    assert!(
        read_id.contains("export type ReadId = number;"),
        "{read_id}"
    );
    let op_id = fs::read_to_string(kept_root.join("OpId.ts")).unwrap();
    assert!(op_id.contains("export type OpId = number;"), "{op_id}");
    // The application-logs outcome (WI-1065): the wire tags and the fields the UI
    // reads — the two outcome arms, the no-launch why, the child's own end against
    // the stop, and the per-stream counts as plain numbers (never a bigint).
    let app_logs = fs::read_to_string(kept_root.join("AppLogs.ts")).unwrap();
    assert!(app_logs.contains("export type AppLogs ="), "{app_logs}");
    assert!(app_logs.contains(r#""logs": "refused""#), "{app_logs}");
    assert!(app_logs.contains(r#""logs": "ran""#), "{app_logs}");
    assert!(app_logs.contains("end: LogsEnd,"), "{app_logs}");
    let no_logs = fs::read_to_string(kept_root.join("NoLogsRead.ts")).unwrap();
    assert!(no_logs.contains(r#"{ "why": "missing" }"#), "{no_logs}");
    let logs_end = fs::read_to_string(kept_root.join("LogsEnd.ts")).unwrap();
    assert!(logs_end.contains(r#""end": "exited""#), "{logs_end}");
    assert!(logs_end.contains(r#""end": "stopped""#), "{logs_end}");
    assert!(logs_end.contains("exit: number | null,"), "{logs_end}");
    let logs_counts = fs::read_to_string(kept_root.join("LogsCounts.ts")).unwrap();
    assert!(
        logs_counts.contains("stdoutEvents: number,"),
        "{logs_counts}"
    );
    assert!(
        logs_counts.contains("stderrEvents: number,"),
        "{logs_counts}"
    );
    // The generic envelope: nullable report, epoch-millisecond `at` — `check` already
    // refuses a bigint in every file.
    let live_read = fs::read_to_string(kept_root.join("LiveRead.ts")).unwrap();
    assert!(live_read.contains("report: T | null"), "{live_read}");
    assert!(live_read.contains("at: number"), "{live_read}");
    // Both Line wire files must carry the same six-field LineView shape — the four
    // raw/derived facts typed `number`, the two measured ones nullable (never a bigint:
    // `check` refuses it in every file). Line.ts renders it through the `ts(as)` view
    // inline; LineView.ts comes from the explicit root.
    for file in ["Line.ts", "LineView.ts"] {
        let line_view = fs::read_to_string(kept_root.join(file)).unwrap();
        for fact in [
            "capacity: number",
            "allocatable: number",
            "requested: number",
            "schedulable: number",
            "inUse: number | null",
            "free: number | null",
        ] {
            assert!(
                line_view.contains(fact),
                "{file} lacks {fact}:\n{line_view}"
            );
        }
    }
    // Eight event declarations, exact: the three old ones, the four dormant
    // notifier/shell names stage B adds to `events_ts` (frozen; nothing emits
    // them yet) and the dormant tray hint (WI-905; no publisher exists yet).
    // Set equality refuses a ninth name; the counted declarations refuse a
    // duplicate.
    let events = fs::read_to_string(kept_root.join("events.ts")).unwrap();
    let expected: BTreeSet<&str> = BTreeSet::from([
        "export const LOCK_CHANGED = 'lock-changed' as const;",
        "export const STORE_CHANGED = 'store-changed' as const;",
        "export const QUITTING = 'quitting' as const;",
        "export const PULSE_CHANGED = 'pulse-changed' as const;",
        "export const INBOX_CHANGED = 'inbox-changed' as const;",
        "export const WINDOW_VISIBILITY = 'window-visibility' as const;",
        "export const NAVIGATE = 'navigate' as const;",
        "export const TRAY_CHANGED = 'tray-changed' as const;",
    ]);
    let declarations: Vec<&str> = events
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("export const "))
        .collect();
    assert_eq!(
        declarations.len(),
        8,
        "events.ts does not declare exactly eight events:\n{events}"
    );
    let observed: BTreeSet<&str> = declarations.into_iter().collect();
    assert_eq!(observed, expected);
}

/// The selective committed writer for the owned-input reach pack (WI-689) — the safe
/// seam that must never be replaced by the unfiltered suite:
/// `export_the_typescript_bindings` removes the whole committed directory first, so
/// running it to land one new pack would rewrite every old output (G469). This test
/// renders into an owned tempdir and copies ONLY the pack's three new outputs over the
/// committed tree: an output that already exists is compared, never overwritten — not
/// even when its bytes match — and afterwards the whole committed set is proved
/// byte-identical to the fresh render, so the old outputs stay frozen and exactly the
/// new three were added. Every written byte is a rendered byte; nothing is
/// hand-authored.
#[test]
fn export_d5_reach_fixtures_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let new_files = [
        Path::new("D5ReachFixtures.ts"),
        Path::new("fixtures/d5-reach.json"),
        Path::new("fixtures/d5-reach.ts"),
    ];

    // The writer adds, never rewrites: every rendered file is either one of the new
    // three (below) or an old output the committed tree already holds.
    for file in &files {
        assert!(
            new_files.contains(&file.as_path()) || dest.join(file).exists(),
            "{}: neither a new output nor an existing committed file",
            file.display()
        );
    }
    // A new output is copied only when absent; an existing one is checked byte-for-byte
    // below and never touched again.
    for file in &new_files {
        let to = dest.join(file);
        if to.exists() {
            continue;
        }
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(tmp.path().join(file), &to).unwrap();
    }

    // The whole committed set is exactly the fresh render's: no old output lost, no
    // stray, and every committed byte — old and new — identical to the render's.
    let committed = files_under(&dest);
    assert_eq!(
        committed, files,
        "the committed set drifted from the render"
    );
    for file in &files {
        let rendered = fs::read(tmp.path().join(file)).unwrap();
        let written = fs::read(dest.join(file)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            file.display()
        );
    }
}

/// The selective committed writer for the tray contracts (WI-905) — the same
/// safe seam as `export_d5_reach_fixtures_selective`, never the unfiltered
/// suite: it renders the whole surface into an owned tempdir and copies ONLY the
/// four new tray outputs plus the one regenerated constant file (`events.ts`)
/// over the committed tree. `events.ts` may be written because its whole
/// intended diff is checked first: the committed file declares exactly the old
/// seven (the update is still to do) or exactly those seven plus the dormant
/// `TRAY_CHANGED` (a previous run already landed it), the render exactly the
/// eight, and its bytes are written only when they differ. The four new outputs
/// are copied only when absent, never overwritten; afterwards the whole
/// committed set is proved byte-identical to
/// the fresh render, so the old outputs stay frozen and exactly the new files
/// were added. Every written byte is a rendered byte; nothing is hand-authored.
#[test]
fn export_tray_types_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let new_files = [
        Path::new("TrayCapability.ts"),
        Path::new("TrayInfo.ts"),
        Path::new("TrayCloseNotice.ts"),
        Path::new("TrayNoticeChoice.ts"),
    ];
    // The one regenerated existing output; its permission to change is the
    // declaration check below, and no other old output may differ at all.
    let events = Path::new("events.ts");

    // The writer adds, never surprises: every rendered file is one of the new
    // four, the regenerated events.ts, or an old output the committed tree
    // already holds.
    for file in &files {
        assert!(
            new_files.contains(&file.as_path()) || *file == events || dest.join(file).exists(),
            "{}: neither a new output nor an existing committed file",
            file.display()
        );
    }

    // events.ts's whole intended diff is one dormant line: the committed file
    // declares exactly the old seven, the render exactly those plus
    // TRAY_CHANGED.
    let old_seven: BTreeSet<String> = [
        "export const LOCK_CHANGED = 'lock-changed' as const;",
        "export const STORE_CHANGED = 'store-changed' as const;",
        "export const QUITTING = 'quitting' as const;",
        "export const PULSE_CHANGED = 'pulse-changed' as const;",
        "export const INBOX_CHANGED = 'inbox-changed' as const;",
        "export const WINDOW_VISIBILITY = 'window-visibility' as const;",
        "export const NAVIGATE = 'navigate' as const;",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let mut with_tray = old_seven.clone();
    with_tray.insert("export const TRAY_CHANGED = 'tray-changed' as const;".to_string());
    let declarations = |path: &Path| -> BTreeSet<String> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("export const "))
            .map(String::from)
            .collect()
    };
    let committed_declarations = declarations(&dest.join(events));
    assert!(
        committed_declarations == old_seven || committed_declarations == with_tray,
        "the committed events.ts drifted: {committed_declarations:?}"
    );
    assert_eq!(
        declarations(&tmp.path().join(events)),
        with_tray,
        "the rendered events.ts is not the seven plus TRAY_CHANGED"
    );

    // A new output is copied only when absent; an existing one is checked
    // byte-for-byte below and never touched again.
    for file in &new_files {
        let to = dest.join(file);
        if to.exists() {
            continue;
        }
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(tmp.path().join(file), &to).unwrap();
    }
    // events.ts is the one regenerated existing output: the declaration-checked
    // one-line diff above is the whole permission to write it, and only when
    // its bytes differ.
    if fs::read(tmp.path().join(events)).unwrap() != fs::read(dest.join(events)).unwrap() {
        fs::copy(tmp.path().join(events), dest.join(events)).unwrap();
    }

    // The whole committed set is exactly the fresh render's: no old output lost,
    // no stray, and every committed byte — old and new — identical to the
    // render's.
    let committed = files_under(&dest);
    assert_eq!(
        committed, files,
        "the committed set drifted from the render"
    );
    for file in &files {
        let rendered = fs::read(tmp.path().join(file)).unwrap();
        let written = fs::read(dest.join(file)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            file.display()
        );
    }
}

/// The names inside one `export const NAME = [...] as const;` array of a generated
/// constant file (single-quoted entries, `ts_array`'s layout).
fn constants_of(text: &str, name: &str) -> Vec<String> {
    let marker = format!("export const {name} = [");
    let start = text
        .find(&marker)
        .unwrap_or_else(|| panic!("{name} is missing from the generated file"))
        + marker.len();
    let end = text[start..]
        .find("] as const;")
        .unwrap_or_else(|| panic!("{name} is not a closed array"))
        + start;
    text[start..end]
        .split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The selective committed writer for the tray commands (WI-951) — the
/// same safe seam as `export_tray_types_selective`, never the unfiltered
/// suite: it renders the whole surface into an owned tempdir and copies
/// ONLY the one regenerated constant file (`commands.ts`) over the
/// committed tree. That file's whole intended diff is checked first: the
/// committed COMMANDS are exactly the old registry, exactly the registry
/// with the two new tray commands (WI-951 landed, WI-953 still to do) or
/// exactly the registry with the two tray AND the three readiness
/// commands (both landed — this test's own work is done), the render is
/// exactly the last, the locked allowlist gains exactly those names, and
/// every other rendered file must already exist committed, unchanged.
/// commands.ts is written only when its bytes differ; afterwards the
/// whole committed set is proved byte-identical to the fresh render, so
/// the old outputs stay frozen and exactly this one file moved. Every
/// written byte is a rendered byte; nothing is hand-authored.
#[test]
fn export_tray_commands_selective() {
    const NEW_TRAY_COMMANDS: [&str; 2] = ["tray_notice_reply", "tray_info"];
    const LATER_READINESS_COMMANDS: [&str; 3] = [
        "tray_notice_prepare",
        "tray_notice_ready",
        "tray_notice_revoke",
    ];
    const LATER_AUTHORIZATION_COMMANDS: [&str; 2] =
        ["notice_permission_read", "notice_permission_request"];
    const LATER_INTRODUCTION_COMMANDS: [&str; 1] = ["notice_permission_introduction_take"];
    const LATER_APP_STATUS_COMMANDS: [&str; 1] = ["app_status"];
    const LATER_APP_LOGS_COMMANDS: [&str; 1] = ["op_start_app_logs"];
    const LATER_APP_OPEN_COMMANDS: [&str; 1] = ["op_start_app_open"];
    const LATER_APP_ADD_COMMANDS: [&str; 1] = ["op_start_app_add_prepare"];
    const LATER_APP_SCAFFOLD_COMMANDS: [&str; 2] = ["add_scaffold_suggest", "add_scaffold_prepare"];
    const LATER_APP_REMOVE_COMMANDS: [&str; 1] = ["op_start_app_remove_prepare"];
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");

    // The writer changes, never surprises: every rendered file is the
    // regenerated commands.ts or an old output the committed tree holds.
    for file in &files {
        assert!(
            file.as_path() == commands_ts || dest.join(file).exists(),
            "{}: neither a new output nor an existing committed file",
            file.display()
        );
    }

    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));

    // The locked allowlist's whole intended diff: the committed file is
    // either still the old eight without the tray names, or exactly the
    // render's ten/thirteen once the additive steps landed (WI-951's own
    // two, then WI-953's three). Nothing else about the locked list may
    // move.
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    let without_tray = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !NEW_TRAY_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let without_readiness = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_READINESS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let without_authorization = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_AUTHORIZATION_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(committed_locked.len(), committed_locked_set.len());
    assert!(NEW_TRAY_COMMANDS
        .iter()
        .all(|command| rendered_locked_set.contains(*command)));
    let locked_still_to_do = committed_locked_set == without_tray(&rendered_locked_set);
    let locked_readiness_to_do = committed_locked_set == without_readiness(&rendered_locked_set);
    let locked_landed = committed_locked_set == rendered_locked_set;
    assert!(
        locked_still_to_do || locked_readiness_to_do || locked_landed,
        "the committed locked allowlist drifted: {committed_locked:?}"
    );
    assert_eq!(
        rendered_locked.len(),
        rendered_locked_set.len(),
        "a rendered locked command twice: {rendered_locked:?}"
    );

    // The intended diff: the committed registry is either still the old
    // one, or the registry with the tray commands (readiness still to
    // do), or the registry with both steps landed — in every state the
    // render is exactly the committed registry plus the missing additive
    // names, once each, and the crate's own registry is exactly the
    // render.
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert!(NEW_TRAY_COMMANDS
        .iter()
        .all(|command| rendered_set.contains(*command)));
    assert!(LATER_READINESS_COMMANDS
        .iter()
        .all(|command| rendered_set.contains(*command)));
    let still_to_do = committed_set == without_tray(&rendered_set);
    let readiness_to_do = committed_set == without_readiness(&rendered_set);
    let authorization_to_do = committed_set == without_authorization(&rendered_set);
    let without_introduction = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_INTRODUCTION_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let introduction_to_do = committed_set == without_introduction(&rendered_set);
    let without_app_status = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_STATUS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_status_to_do = committed_set == without_app_status(&rendered_set);
    let without_app_logs = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_LOGS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_logs_to_do = committed_set == without_app_logs(&rendered_set);
    let without_app_open = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_OPEN_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_open_to_do = committed_set == without_app_open(&rendered_set);
    let without_app_add = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_ADD_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_add_to_do = committed_set == without_app_add(&rendered_set);
    let without_app_scaffold = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_SCAFFOLD_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_scaffold_to_do = committed_set == without_app_scaffold(&rendered_set);
    let without_app_remove = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_REMOVE_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_remove_to_do = committed_set == without_app_remove(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        still_to_do
            || readiness_to_do
            || authorization_to_do
            || introduction_to_do
            || app_status_to_do
            || app_logs_to_do
            || app_open_to_do
            || app_add_to_do
            || app_scaffold_to_do
            || app_remove_to_do
            || landed,
        "the committed registry drifted: {committed_commands:?}"
    );
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );

    // The source of truth agrees: the crate's own registry is exactly the
    // render's; the Restart prepare is unlocked-only. The approval
    // prepare's one command (WI-1185) and reject prepare (WI-1182) ride the same rule.
    assert_eq!(COMMANDS.len(), 145, "{COMMANDS:?}");
    for d9 in [
        "network_ip",
        "network_domains_list",
        "network_egress_show",
        "op_start_domain_add_prepare",
        "op_start_domain_remove_prepare",
        "op_start_cert_import_prepare",
        "op_start_firewall_toggle_prepare",
        "op_start_egress_set_prepare",
        "op_start_platform_recheck",
        "op_start_platform_upgrade_prepare",
        "op_start_platform_freeze_prepare",
        "op_start_platform_unfreeze_prepare",
        "op_start_platform_rescue_prepare",
        "op_start_platform_autoscale_set_prepare",
        "op_start_platform_env_set_prepare",
        "backup_status",
        "op_start_backup_list",
        "op_start_backup_show",
        "op_start_backup_enable_prepare",
        "op_start_backup_disable_prepare",
        "op_start_backup_set_prepare",
        "op_start_backup_run_prepare",
        "op_start_backup_create_prepare",
        "op_start_backup_export_prepare",
        "op_start_backup_check_prepare",
        "op_start_backup_unlock_prepare",
        "op_start_backup_prune_prepare",
        "op_start_backup_restore_prepare",
        "target_access_status",
        "op_start_lifecycle_up_prepare",
        "op_start_lifecycle_apply_prepare",
        "op_start_lifecycle_destroy_prepare",
        "op_start_lifecycle_import_prepare",
        "op_start_lifecycle_bootstrap_prepare",
        "op_start_lifecycle_kubeconfig",
        "op_start_lifecycle_argocd_creds",
        "op_start_lifecycle_open_argocd",
        "op_start_node_prep_prepare",
        "clear_secret_clipboard",
    ] {
        assert!(COMMANDS.contains(&d9), "missing {d9}");
        assert!(!ALLOWED_WHILE_LOCKED.contains(&d9), "locked leak {d9}");
    }
    assert_eq!(
        rendered_set,
        COMMANDS.iter().map(|command| command.to_string()).collect(),
        "commands.ts is not the crate's own registry"
    );

    // commands.ts is the one regenerated existing output, written only
    // when its bytes differ.
    if fs::read(tmp.path().join(commands_ts)).unwrap() != fs::read(dest.join(commands_ts)).unwrap()
    {
        fs::copy(tmp.path().join(commands_ts), dest.join(commands_ts)).unwrap();
    }

    // The whole committed set is exactly the fresh render's: no old
    // output lost, no stray, and every committed byte — the regenerated
    // commands.ts included — identical to the render's.
    let committed = files_under(&dest);
    assert_eq!(
        committed, files,
        "the committed set drifted from the render"
    );
    for file in &files {
        let rendered = fs::read(tmp.path().join(file)).unwrap();
        let written = fs::read(dest.join(file)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            file.display()
        );
    }
}

/// The selective committed writer for the readiness handshake (WI-953)
/// — the same safe seam as `export_tray_commands_selective`, never the
/// unfiltered suite: it renders the whole surface into an owned tempdir
/// and copies ONLY the regenerated constant file (`commands.ts`) and the
/// ONE new type file (`TrayNoticeRegistration.ts`) over the committed
/// tree. The whole intended diff is checked first: the committed COMMANDS
/// are exactly the old registry, exactly the registry with the two tray
/// commands (WI-951 landed, WI-953 still to do) or exactly the render's
/// registry with all three readiness names (this test's own work is
/// done); the locked allowlist follows the same steps; the render's
/// `TrayNoticeRegistration.ts` exists and is the render's own bytes; and
/// every OTHER rendered file is byte-compared against the committed tree
/// BEFORE anything is copied. Each approved output is written only when
/// its bytes differ; afterwards the whole committed set is proved
/// byte-identical to the fresh render, so the old outputs stay frozen
/// and exactly these two files moved. Every written byte is a rendered
/// byte; nothing is hand-authored.
#[test]
fn export_notice_readiness_selective() {
    const NEW_READINESS_COMMANDS: [&str; 3] = [
        "tray_notice_prepare",
        "tray_notice_ready",
        "tray_notice_revoke",
    ];
    const LATER_AUTHORIZATION_COMMANDS: [&str; 2] =
        ["notice_permission_read", "notice_permission_request"];
    const LATER_INTRODUCTION_COMMANDS: [&str; 1] = ["notice_permission_introduction_take"];
    const LATER_APP_STATUS_COMMANDS: [&str; 1] = ["app_status"];
    const LATER_APP_LOGS_COMMANDS: [&str; 1] = ["op_start_app_logs"];
    const LATER_APP_OPEN_COMMANDS: [&str; 1] = ["op_start_app_open"];
    const LATER_APP_ADD_COMMANDS: [&str; 1] = ["op_start_app_add_prepare"];
    const LATER_APP_SCAFFOLD_COMMANDS: [&str; 2] = ["add_scaffold_suggest", "add_scaffold_prepare"];
    const LATER_APP_REMOVE_COMMANDS: [&str; 1] = ["op_start_app_remove_prepare"];
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let registration_ts = Path::new("TrayNoticeRegistration.ts");
    let approved = |file: &Path| file == commands_ts || file == registration_ts;

    // The writer changes, never surprises: every rendered file is one of
    // the two approved outputs or an old output the committed tree holds.
    for file in &files {
        assert!(
            approved(file.as_path()) || dest.join(file).exists(),
            "{}: neither an approved output nor an existing committed file",
            file.display()
        );
    }

    // The one new type file is the render's own, never hand-edited.
    assert!(
        files.contains(registration_ts),
        "TrayNoticeRegistration.ts missing from the render"
    );
    let rendered_registration = fs::read(tmp.path().join(registration_ts)).unwrap();
    assert!(
        rendered_registration.windows(6).any(|w| w == b"number"),
        "TrayNoticeRegistration.ts renders a bare number: {}",
        String::from_utf8_lossy(&rendered_registration)
    );

    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));

    // The locked allowlist's whole intended diff: the committed file is
    // exactly the render's thirteen WITHOUT the three readiness names
    // (WI-951 landed, WI-953 still to do) or exactly the render's
    // thirteen once this test's own work landed. Nothing else about the
    // locked list may move.
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    let without_readiness = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !NEW_READINESS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(committed_locked.len(), committed_locked_set.len());
    assert!(NEW_READINESS_COMMANDS
        .iter()
        .all(|command| rendered_locked_set.contains(*command)));
    let locked_still_to_do = committed_locked_set == without_readiness(&rendered_locked_set);
    let locked_landed = committed_locked_set == rendered_locked_set;
    assert!(
        locked_still_to_do || locked_landed,
        "the committed locked allowlist drifted: {committed_locked:?}"
    );

    // The intended registry diff, state for state: the committed registry
    // is exactly the render's registry WITHOUT the three readiness names
    // AND the two WI-993 authorization names (WI-951 landed, the later
    // steps still to do), exactly the render's (readiness landed, the
    // authorization pair still to do), or exactly the render's once
    // everything landed; the same equality recognizes each later additive
    // round by name — the introduction take (WI-997), the app status read
    // (WI-1057), the app-logs operation (WI-1065) and the app-open
    // operation (WI-1070, sixty-four) — in every state the render is the
    // committed registry plus exactly the missing additive names, once
    // each, and the crate's own registry is exactly the render.
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert!(NEW_READINESS_COMMANDS
        .iter()
        .all(|command| rendered_set.contains(*command)));
    let without_authorization = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_AUTHORIZATION_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let still_to_do = committed_set == without_authorization(&without_readiness(&rendered_set));
    let authorization_to_do = committed_set == without_authorization(&rendered_set);
    let without_introduction = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_INTRODUCTION_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let introduction_to_do = committed_set == without_introduction(&rendered_set);
    let without_app_status = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_STATUS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_status_to_do = committed_set == without_app_status(&rendered_set);
    let without_app_logs = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_LOGS_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_logs_to_do = committed_set == without_app_logs(&rendered_set);
    let without_app_open = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_OPEN_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_open_to_do = committed_set == without_app_open(&rendered_set);
    let without_app_add = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_ADD_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_add_to_do = committed_set == without_app_add(&rendered_set);
    let without_app_scaffold = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_SCAFFOLD_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_scaffold_to_do = committed_set == without_app_scaffold(&rendered_set);
    let without_app_remove = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !LATER_APP_REMOVE_COMMANDS.contains(&name.as_str()))
            .cloned()
            .collect()
    };
    let app_remove_to_do = committed_set == without_app_remove(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        still_to_do
            || authorization_to_do
            || introduction_to_do
            || app_status_to_do
            || app_logs_to_do
            || app_open_to_do
            || app_add_to_do
            || app_scaffold_to_do
            || app_remove_to_do
            || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The source of truth agrees: the crate's own registry is exactly the
    // render's; the Restart prepare is unlocked-only. The approval
    // prepare's one command (WI-1185) and reject prepare (WI-1182) ride the same rule.
    assert_eq!(COMMANDS.len(), 145, "{COMMANDS:?}");
    for d9 in [
        "network_ip",
        "network_domains_list",
        "network_egress_show",
        "op_start_domain_add_prepare",
        "op_start_domain_remove_prepare",
        "op_start_cert_import_prepare",
        "op_start_firewall_toggle_prepare",
        "op_start_egress_set_prepare",
        "op_start_platform_recheck",
        "op_start_platform_upgrade_prepare",
        "op_start_platform_freeze_prepare",
        "op_start_platform_unfreeze_prepare",
        "op_start_platform_rescue_prepare",
        "op_start_platform_autoscale_set_prepare",
        "op_start_platform_env_set_prepare",
        "backup_status",
        "op_start_backup_list",
        "op_start_backup_show",
        "op_start_backup_enable_prepare",
        "op_start_backup_disable_prepare",
        "op_start_backup_set_prepare",
        "op_start_backup_run_prepare",
        "op_start_backup_create_prepare",
        "op_start_backup_export_prepare",
        "op_start_backup_check_prepare",
        "op_start_backup_unlock_prepare",
        "op_start_backup_prune_prepare",
        "op_start_backup_restore_prepare",
        "target_access_status",
        "op_start_lifecycle_up_prepare",
        "op_start_lifecycle_apply_prepare",
        "op_start_lifecycle_destroy_prepare",
        "op_start_lifecycle_import_prepare",
        "op_start_lifecycle_bootstrap_prepare",
        "op_start_lifecycle_kubeconfig",
        "op_start_lifecycle_argocd_creds",
        "op_start_lifecycle_open_argocd",
        "op_start_node_prep_prepare",
        "clear_secret_clipboard",
    ] {
        assert!(COMMANDS.contains(&d9), "missing {d9}");
        assert!(!ALLOWED_WHILE_LOCKED.contains(&d9), "locked leak {d9}");
    }
    assert_eq!(
        rendered_set,
        COMMANDS.iter().map(|command| command.to_string()).collect(),
        "commands.ts is not the crate's own registry"
    );

    // Every non-approved rendered file already exists committed with the
    // render's exact bytes — proved BEFORE anything is copied.
    for file in &files {
        if approved(file.as_path()) {
            continue;
        }
        let rendered = fs::read(tmp.path().join(file)).unwrap();
        let committed_bytes = fs::read(dest.join(file)).unwrap();
        assert_eq!(
            rendered,
            committed_bytes,
            "{}: the render differs from the committed file before the copy",
            file.display()
        );
    }

    // The two approved outputs are written only when they differ from the
    // committed bytes — the new type file may not exist committed yet, in
    // which case it is simply written.
    for output in [commands_ts, registration_ts] {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // The whole committed set is exactly the fresh render's: no old
    // output lost, no stray, and every committed byte — the two approved
    // outputs included — identical to the render's.
    let committed = files_under(&dest);
    assert_eq!(
        committed, files,
        "the committed set drifted from the render"
    );
    for file in &files {
        let rendered = fs::read(tmp.path().join(file)).unwrap();
        let written = fs::read(dest.join(file)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            file.display()
        );
    }
}

/// The selective committed writer for the Remove wire (WI-1099) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders
/// the whole surface into an owned tempdir and writes ONLY the regenerated
/// constant file (`commands.ts`) and the Remove wire's own new type files
/// over the committed tree, then verifies exactly those files against the
/// render. commands.ts's whole intended diff is checked first: the committed
/// COMMANDS are exactly the render's registry WITHOUT the Remove prepare
/// command (still to do) or exactly the render's (landed), and the locked
/// allowlist does not move. Every written byte is a rendered byte; nothing
/// is hand-authored, and no other working file is read for comparison or
/// written.
#[test]
fn export_app_remove_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("AppRemoveForm.ts"),
        Path::new("AppRemoveScope.ts"),
        Path::new("AppRemovePrepared.ts"),
        Path::new("NoRemovePlan.ts"),
        Path::new("MissingIdentity.ts"),
        Path::new("NoRemoveExecution.ts"),
        Path::new("RemoveApplied.ts"),
        Path::new("RemovalReceipt.ts"),
        Path::new("FinalizersFact.ts"),
        Path::new("DeleteFact.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("op_start_app_remove_prepare"),
        "{rendered_set:?}"
    );
    let without_remove = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_app_remove_prepare")
            .cloned()
            .collect()
    };
    let remove_to_do = committed_set == without_remove(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        remove_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the status readback's widened facts (WI-1120,
/// extended by WI-1161) — the same safe seam as the writers above, never the unfiltered
/// suite: it renders the whole surface into an owned tempdir and writes ONLY the files
/// the readback's projection touches — the two widened answers (`RegistrationStatus.ts`,
/// `CrFacts.ts`), the two pin/image types their closure renders (`ImagePin.ts`,
/// `ImageStatus.ts`), and the bundle overview's four type files the composed read now
/// carries (`BundleSummary.ts`, `SummaryListRead.ts`, `WorkloadPodCounts.ts`,
/// `WorkloadSummaryRow.ts`) — over the committed tree, then verifies exactly those files
/// against the render. No command registry file is approved: the readback adds no
/// command, provider, read or query, so `commands.ts` must not move. Every written byte
/// is a rendered byte; nothing is hand-authored, and no other working file is read for
/// comparison or written.
#[test]
fn export_app_status_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let approved: &[&Path] = &[
        Path::new("RegistrationStatus.ts"),
        // WI-1161: the row projection gained the registration's OWN Argo verdict beside
        // the fold — a status-answer fact (the primary's row) and the sibling rows'
        // per-environment health, derived from the same listed objects.
        Path::new("AppListRow.ts"),
        Path::new("CrFacts.ts"),
        Path::new("ImagePin.ts"),
        Path::new("ImageStatus.ts"),
        Path::new("BundleSummary.ts"),
        Path::new("SummaryListRead.ts"),
        Path::new("WorkloadPodCounts.ts"),
        Path::new("WorkloadSummaryRow.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the D.7 Approvals wire (WI-1180) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders the whole
/// surface into an owned tempdir and writes ONLY the files the Approvals reads
/// touch — the command registry (the two new read-only commands) and the new type
/// files the two roots render (`MigrationPlanRow.ts`, `NamedPlan.ts`, and their
/// closure `MigrationPlanDetail.ts`, `PlanScopeFacts.ts`, `PlanAppRef.ts`,
/// `PlanRef.ts`, `PlanTriggerFacts.ts`, `PlanRiskFacts.ts`, `PlanChange.ts`,
/// `PlanStep.ts`) — over the committed tree, then verifies exactly those files
/// against the render. No write command exists in the slice: the rendered registry's
/// only new entries are `migration_plans` and `migration_plan`, reads both.
#[test]
fn export_d7_approvals_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("MigrationPlanRow.ts"),
        Path::new("NamedPlan.ts"),
        Path::new("MigrationPlanDetail.ts"),
        Path::new("PlanScopeFacts.ts"),
        Path::new("PlanAppRef.ts"),
        Path::new("PlanRef.ts"),
        Path::new("PlanTriggerFacts.ts"),
        Path::new("PlanRiskFacts.ts"),
        Path::new("PlanChange.ts"),
        Path::new("PlanStep.ts"),
        // WI-1185: the approval wire's own files, beside the reads'.
        Path::new("MigrationApproveForm.ts"),
        Path::new("MigrationApprovePrepared.ts"),
        Path::new("NoMigrationApproval.ts"),
        Path::new("MigrationApproveExecuted.ts"),
        Path::new("MigrationApprovalFact.ts"),
        Path::new("NoMigrationApprovalExecution.ts"),
        // WI-1182: the platform rejection wire's own files.
        Path::new("MigrationRejectForm.ts"),
        Path::new("MigrationRejectPrepared.ts"),
        Path::new("NoMigrationRejection.ts"),
        Path::new("MigrationRejectExecuted.ts"),
        Path::new("MigrationRejectionFact.ts"),
        Path::new("NoMigrationRejectionExecution.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // The registry's intended diff is the two D.7 read commands plus the
    // prepare commands (`op_start_migration_approve_prepare` and
    // `op_start_migration_reject_prepare`). There is still no DIRECT
    // decision write anywhere — neither `migration_approve` nor
    // `migration_reject`.
    let rendered_commands = constants_of(
        &fs::read_to_string(tmp.path().join(commands_ts)).unwrap(),
        "COMMANDS",
    );
    for command in [
        "migration_plans",
        "migration_plan",
        "op_start_migration_approve_prepare",
        "op_start_migration_reject_prepare",
    ] {
        assert!(
            rendered_commands.iter().any(|c| c == command),
            "{command}: missing from the rendered registry"
        );
    }
    assert!(
        rendered_commands
            .iter()
            .all(|c| c != "migration_approve" && c != "migration_reject"),
        "a direct decision write leaked into the registry: {rendered_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the MigrationPlan approval wire
/// (WI-1185) — the same safe seam as the writers above, never the
/// unfiltered suite: it renders the whole surface into an owned tempdir
/// and writes ONLY the regenerated constant file (`commands.ts`) and the
/// approval wire's own new type files over the committed tree, then
/// verifies exactly those files against the render. commands.ts's whole
/// intended diff is checked first: the committed COMMANDS are exactly the
/// render's registry WITHOUT the approval prepare command (still to do) or
/// exactly the render's (landed), and the locked allowlist does not move.
/// Every written byte is a rendered byte; nothing is hand-authored, and no
/// other working file is read for comparison or written.
#[test]
fn export_migration_approve_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("MigrationApproveForm.ts"),
        Path::new("MigrationApprovePrepared.ts"),
        Path::new("NoMigrationApproval.ts"),
        Path::new("MigrationApproveExecuted.ts"),
        Path::new("MigrationApprovalFact.ts"),
        Path::new("NoMigrationApprovalExecution.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do)
    // or exactly the render's (landed). Nothing else about the registry or
    // the locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("op_start_migration_approve_prepare"),
        "{rendered_set:?}"
    );
    let without_approve = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_migration_approve_prepare")
            .cloned()
            .collect()
    };
    let approve_to_do = committed_set == without_approve(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        approve_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// Selective committed writer for the platform-scope MigrationPlan rejection wire (WI-1182).
#[test]
fn export_migration_reject_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("MigrationRejectForm.ts"),
        Path::new("MigrationRejectPrepared.ts"),
        Path::new("NoMigrationRejection.ts"),
        Path::new("MigrationRejectExecuted.ts"),
        Path::new("MigrationRejectionFact.ts"),
        Path::new("NoMigrationRejectionExecution.ts"),
    ];
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(committed_locked_set, rendered_locked_set);
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert!(rendered_set.contains("op_start_migration_reject_prepare"));
    let without_reject = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_migration_reject_prepare")
            .cloned()
            .collect()
    };
    assert!(committed_set == without_reject(&rendered_set) || committed_set == rendered_set);

    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(rendered, written, "{}", output.display());
    }
}

/// The selective committed writer for the workload resources wire (WI-1160) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders the whole
/// surface into an owned tempdir and writes ONLY the files the workload-resources
/// projection touches — the widened drill-in detail (`WorkloadDetail.ts`) and the new
/// types its closure renders (`ServiceFact.ts`, `ServiceFacts.ts`,
/// `ResourceClaimFact.ts`, `ClaimNotReady.ts`, `ClaimFacts.ts`, `SecretRefFact.ts`) —
/// over the committed tree, then verifies exactly those files against the render. No
/// command registry file is approved: the resources add no command, provider, read or
/// query, so `commands.ts` must not move. Every written byte is a rendered byte;
/// nothing is hand-authored, and no other working file is read for comparison or
/// written.
#[test]
fn export_workload_resources_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let approved: &[&Path] = &[
        Path::new("WorkloadDetail.ts"),
        Path::new("ServiceFact.ts"),
        Path::new("ServiceFacts.ts"),
        Path::new("ResourceClaimFact.ts"),
        Path::new("ClaimNotReady.ts"),
        Path::new("ClaimAdvisory.ts"),
        Path::new("ReconcileTimeoutFact.ts"),
        Path::new("ClaimFacts.ts"),
        Path::new("SecretRefFact.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the workload diagnostics wire (WI-1159) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders the whole
/// surface into an owned tempdir and writes ONLY the files the diagnostics projection
/// touches — the two widened answers (`CrFacts.ts`, `PodFact.ts`, `ImageStatus.ts`), the
/// new diagnostics types their closure renders (`CrDiagnostics.ts`, `ProbeFact.ts`,
/// `RecommendationFact.ts`, `RecommendationEntry.ts`, `ConfigFreshness.ts`) and the two
/// roll-up facts the diagnostics carry (`HeldReconcile.ts`, `LedgerProblem.ts`) — over
/// the committed tree, then verifies exactly those files against the render. No command
/// registry file is approved: the diagnostics add no command, provider, read or query,
/// so `commands.ts` must not move. Every written byte is a rendered byte; nothing is
/// hand-authored, and no other working file is read for comparison or written.
#[test]
fn export_workload_diagnostics_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let approved: &[&Path] = &[
        Path::new("CrFacts.ts"),
        Path::new("PodFact.ts"),
        Path::new("ImageStatus.ts"),
        Path::new("CrDiagnostics.ts"),
        Path::new("ProbeFact.ts"),
        Path::new("RecommendationFact.ts"),
        Path::new("RecommendationEntry.ts"),
        Path::new("ConfigFreshness.ts"),
        Path::new("HeldReconcile.ts"),
        Path::new("LedgerProblem.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the Restart wire (WI-1110) — the same
/// safe seam as the writer above, never the unfiltered suite: it renders
/// the whole surface into an owned tempdir and writes ONLY the regenerated
/// constant file (`commands.ts`) and the Restart wire's own new type files
/// over the committed tree, then verifies exactly those files against the
/// render. commands.ts's whole intended diff is checked first: the committed
/// COMMANDS are exactly the render's registry WITHOUT the Restart prepare
/// command (still to do) or exactly the render's (landed), and the locked
/// allowlist does not move. Every written byte is a rendered byte; nothing
/// is hand-authored, and no other working file is read for comparison or
/// written.
#[test]
fn export_app_restart_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("AppRestartForm.ts"),
        Path::new("AppRestartScope.ts"),
        Path::new("AppRestartPrepared.ts"),
        Path::new("NoRestartPlan.ts"),
        Path::new("RestartObject.ts"),
        Path::new("RestartReview.ts"),
        Path::new("WorkloadRestart.ts"),
        Path::new("RestartApplied.ts"),
        Path::new("NoRestartExecution.ts"),
        Path::new("RestartReceipt.ts"),
        Path::new("RollFact.ts"),
        Path::new("RecordFact.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("op_start_app_restart_prepare"),
        "{rendered_set:?}"
    );
    let without_restart = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_app_restart_prepare")
            .cloned()
            .collect()
    };
    let restart_to_do = committed_set == without_restart(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        restart_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the Rollback wire (WI-1116) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders
/// the whole surface into an owned tempdir and writes ONLY the regenerated
/// constant file (`commands.ts`) and the Rollback wire's own new type files
/// over the committed tree, then verifies exactly those files against the
/// render. commands.ts's whole intended diff is checked first: the committed
/// COMMANDS are exactly the render's registry WITHOUT the Rollback prepare
/// command (still to do) or exactly the render's (landed), and the locked
/// allowlist does not move. Every written byte is a rendered byte; nothing
/// is hand-authored, and no other working file is read for comparison or
/// written.
#[test]
fn export_app_rollback_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("AppRollbackForm.ts"),
        Path::new("AppRollbackScope.ts"),
        Path::new("AppRollbackDestination.ts"),
        Path::new("AppRollbackPrepared.ts"),
        Path::new("NoRollbackPlan.ts"),
        Path::new("RollbackObject.ts"),
        Path::new("WidenedBy.ts"),
        Path::new("RollbackExecuted.ts"),
        Path::new("NoRollbackExecution.ts"),
        Path::new("RevisionPatchFact.ts"),
        Path::new("PinApplyFact.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("op_start_app_rollback_prepare"),
        "{rendered_set:?}"
    );
    let without_rollback = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_app_rollback_prepare")
            .cloned()
            .collect()
    };
    let rollback_to_do = committed_set == without_rollback(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        rollback_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the Unpin wire (WI-1123) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders
/// the whole surface into an owned tempdir and writes ONLY the regenerated
/// constant file (`commands.ts`) and the Unpin wire's own new type files
/// over the committed tree, then verifies exactly those files against the
/// render. commands.ts's whole intended diff is checked first: the committed
/// COMMANDS are exactly the render's registry WITHOUT the Unpin prepare
/// command (still to do) or exactly the render's (landed), and the locked
/// allowlist does not move. Every written byte is a rendered byte; nothing
/// is hand-authored, and no other working file is read for comparison or
/// written.
#[test]
fn export_app_unpin_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("AppUnpinForm.ts"),
        Path::new("AppUnpinPrepared.ts"),
        Path::new("NoUnpinPlan.ts"),
        Path::new("UnpinExecuted.ts"),
        Path::new("UnpinReleaseFact.ts"),
        Path::new("NoUnpinExecution.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("op_start_app_unpin_prepare"),
        "{rendered_set:?}"
    );
    let without_unpin = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "op_start_app_unpin_prepare")
            .cloned()
            .collect()
    };
    let unpin_to_do = committed_set == without_unpin(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        unpin_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

/// The selective committed writer for the Validate wire (WI-1131) — the same
/// safe seam as the writers above, never the unfiltered suite: it renders the
/// whole surface into an owned tempdir and writes ONLY the regenerated
/// constant file (`commands.ts`) and the Validate wire's own type files (the
/// verdict and its scope/roster closure, beside the Add read's shared
/// `UnreadableWhy`) over the committed tree, then verifies exactly those
/// files against the render. commands.ts's whole intended diff is checked
/// first: the committed COMMANDS are exactly the render's registry WITHOUT
/// the validate command (still to do) or exactly the render's (landed), and
/// the locked allowlist does not move. Every written byte is a rendered
/// byte; nothing is hand-authored, and no other working file is read for
/// comparison or written.
#[test]
fn export_app_validate_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("SelectedValidation.ts"),
        Path::new("ValidationScope.ts"),
        Path::new("ValidationScopeKind.ts"),
        Path::new("ValidationWorkload.ts"),
        Path::new("UnreadableWhy.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(rendered_set.contains("app_validate"), "{rendered_set:?}");
    let without_validate = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "app_validate")
            .cloned()
            .collect()
    };
    let validate_to_do = committed_set == without_validate(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        validate_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}
/// The selective committed writer for the STANDALONE scaffold wire (WI-1134)
/// — the same safe seam as the writers above, never the unfiltered suite: it
/// renders the whole surface into an owned tempdir and writes ONLY the
/// regenerated constant file (`commands.ts`) and the standalone wire's own
/// type files (the request with its closed intent, the held ready answer and
/// the typed refusals, beside the core's own review, its reviewed
/// replacement and legacy module, and the confirmed execution's outcome
/// closure) over the committed tree, then verifies exactly those files
/// against the render. commands.ts's whole intended diff is checked first:
/// the committed COMMANDS are exactly the render's registry WITHOUT the
/// standalone prepare (still to do) or exactly the render's (landed), and
/// the locked allowlist does not move. Every written byte is a rendered
/// byte; nothing is hand-authored, and no other working file is read for
/// comparison or written.
#[test]
fn export_standalone_scaffold_wire_selective() {
    let _serial = writes();
    let tmp = tempfile::tempdir().unwrap();
    let files = render_into(tmp.path());

    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("src/ipc/generated");
    let commands_ts = Path::new("commands.ts");
    let approved: &[&Path] = &[
        commands_ts,
        Path::new("StandaloneScaffoldArgs.ts"),
        Path::new("StandaloneScaffoldIntent.ts"),
        Path::new("StandaloneScaffoldRefusal.ts"),
        Path::new("StandaloneScaffoldPlanned.ts"),
        Path::new("HeldStandaloneScaffold.ts"),
        Path::new("NoStandaloneScaffold.ts"),
        Path::new("StandaloneScaffoldReview.ts"),
        Path::new("ReplacedManifest.ts"),
        Path::new("LegacyModuleCleanup.ts"),
        Path::new("StandaloneScaffoldGenerated.ts"),
        Path::new("StandaloneScaffoldOutcome.ts"),
        Path::new("ManifestDone.ts"),
        Path::new("LegacyCleanupDone.ts"),
    ];
    // The render carries every approved output.
    for output in approved {
        assert!(
            files.contains(*output),
            "{}: missing from the render",
            output.display()
        );
    }

    // commands.ts's whole intended diff is the one new command: the
    // committed registry is exactly the render's WITHOUT it (still to do) or
    // exactly the render's (landed). Nothing else about the registry or the
    // locked allowlist may move.
    let registry = |path: &Path| -> (Vec<String>, Vec<String>) {
        let text = fs::read_to_string(path).unwrap();
        (
            constants_of(&text, "COMMANDS"),
            constants_of(&text, "ALLOWED_WHILE_LOCKED"),
        )
    };
    let (committed_commands, committed_locked) = registry(&dest.join(commands_ts));
    let (rendered_commands, rendered_locked) = registry(&tmp.path().join(commands_ts));
    let committed_locked_set: BTreeSet<String> = committed_locked.iter().cloned().collect();
    let rendered_locked_set: BTreeSet<String> = rendered_locked.iter().cloned().collect();
    assert_eq!(rendered_locked.len(), 13, "{rendered_locked:?}");
    assert_eq!(
        committed_locked_set, rendered_locked_set,
        "the locked allowlist drifted"
    );
    let committed_set: BTreeSet<String> = committed_commands.iter().cloned().collect();
    let rendered_set: BTreeSet<String> = rendered_commands.iter().cloned().collect();
    assert_eq!(committed_commands.len(), committed_set.len());
    assert_eq!(
        rendered_commands.len(),
        rendered_set.len(),
        "a rendered command twice: {rendered_commands:?}"
    );
    assert!(
        rendered_set.contains("scaffold_prepare"),
        "{rendered_set:?}"
    );
    let without_standalone = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| *name != "scaffold_prepare")
            .cloned()
            .collect()
    };
    let standalone_to_do = committed_set == without_standalone(&rendered_set);
    let landed = committed_set == rendered_set;
    assert!(
        standalone_to_do || landed,
        "the committed registry drifted: {committed_commands:?}"
    );

    // The approved outputs are written only when they differ from the
    // committed bytes — a new type file may not exist yet, in which case it
    // is simply written; an existing one is never rewritten when it already
    // matches. Every other working file is left exactly as it is.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let committed = fs::read(dest.join(output)).unwrap_or_default();
        if rendered != committed {
            if let Some(parent) = dest.join(output).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(tmp.path().join(output), dest.join(output)).unwrap();
        }
    }

    // Exactly the approved files are verified against the render, and
    // nothing else is asserted about the tree.
    for output in approved {
        let rendered = fs::read(tmp.path().join(output)).unwrap();
        let written = fs::read(dest.join(output)).unwrap();
        assert_eq!(
            rendered,
            written,
            "{}: committed bytes differ from the render",
            output.display()
        );
    }
}

fn ts_config(dir: &Path) -> ts_rs::Config {
    ts_rs::Config::new()
        .with_out_dir(dir)
        .with_large_int("number")
}

/// Renders the whole current surface into `dir` and returns the generated files, relative
/// to `dir`, after [`check`] and the SPDX prefix: the ts-rs export of every type, the six
/// hand-written constant files and the two fixture JSONs. It knows nothing about the
/// committed destination — every write lands under the `dir` it is given; removing and
/// copying over the committed tree is `export_the_typescript_bindings`'s job alone.
fn render_into(dir: &Path) -> BTreeSet<PathBuf> {
    let cfg = ts_config(dir);
    export_all!(&cfg;
        // settings.rs
        Settings, Theme, AutoLock, Refresh,
        // lock.rs + slots.rs (D.4a + D.4b WI-503)
        LockState, LockReason, LockOnWayArg, LockOnWays, LockOnPlan, LockSectionInfo, LockOffPlan,
        SlotAddPlan, RotatePlan, RotateQuestionView, RotateAnswered, RotateAgain, NewRecoveryKeyView,
        // D.4b core lock exports (WI-503)
        SlotRef, SlotAdded, SlotRemoved, LockOnWay, WayFallback, HelloKeyDeleted, HelloKeyGone,
        DroppedCache, RotateKind, DropWhy, SlotFate, RotateRow, StoreKeyLine, KeysRotated,
        DroppedSlot, FinishWhat, KeyChangeFinished,
        // auth.rs
        AuthInfo, AuthOutcome, AuthMethod, CancelledBy, UnavailableReason,
        // app_info.rs
        AppInfo, Os, SecretsInfo, SessionEvents,
        // ops.rs
        OpId, OpEvent, OutputStream, PlanView, Gesture, OpSummary, OpState, Subscribed, SubscriptionId,
        // quit.rs
        Quitting,
        // targets.rs
        DraftId, TokenVerified, TargetAddArgs, CatalogueSourceArg,
        // apprafter-core, as OpEvent and PlanView carry them
        UiError, PlanClass, PlannedChange, ChangeAction, Outcome<serde_json::Value>,
        // apprafter-core, D.3 (overview §3.5–§3.9)
        ActivePointerChange, PathSource, TargetSummary, UnreadableTarget, CliDefaultPointer,
        TargetListReport, ProvisionedServer, ProvisionedState, TokenPresence, TargetReport,
        PublicAddress, SkuCheck, TargetAdded, TargetRenewed, TargetUsed, TargetRenamed, TargetRemoved,
        MachineSet, TokenCheck, Verification, SkipReason, RegionView, DeprecationView,
        MachineOfferView, MachineCatalogue, RegionLatency, SshKeyInfo, SshKeyCandidate, Identity,
        WhoamiTarget, CliDefaultTarget, WhoamiReport, ToolId, HintOs, InstallHint, ToolProblem,
        ToolStatus, ToolchainReport, GroupId, CheckStatus, CheckId, RenewWhy, CheckFix, Check,
        CheckGroup, DoctorReport, KubeErrorKind, KubeVersion,
        // apprafter-core, D.4a (overview §3.4, §3.5, §3.9, §3.13, §3.14): the type freeze —
        // every lock type the overview gives a `ts` derive
        SecretsMode, LockSlotKind, SlotInfo, CacheKeyView, LockReport, SlotView, SlotRefusalView,
        UnlockWindow, HolderHardening, HolderUnavailableReason, MachineLimit, HolderBase,
        HolderBaseSource, PasswordAdvice,
        // apprafter-core + this crate, D.5 (overview §4.12, §4.6): the live-read and notifier
        // contracts. Core reports as read dependencies, the envelope's concrete reads, the node
        // lifecycle's typed outcome, and the notifier/inbox/shell DTOs. `Section<T>` arrives
        // through the dependency closure. `Line` renders LineView's shape via `ts(as)`; both
        // are explicit roots because that as-dependency is transitive only — it never
        // visits LineView itself, so LineView must be rooted to emit LineView.ts.
        LiveRead<StatusReport>, LiveRead<TopRead>, LiveRead<PlatformReport>, ReadId,
        // D.6: the row exports its distinct AppListHealth and BundleHealth dependencies.
        // WI-1057 roots the named registration's whole typed answer beside it — the
        // envelope's concrete read and the answer type, whose dependency closure
        // (RegistrationStatus, the workload/sibling/child facts) renders each into
        // its own file. WI-1065 roots the application-logs operation's outcome —
        // AppLogs pulls its own closure (NoLogsRead, LogsEnd, LogsCounts) each into
        // its own file. WI-1070 roots the application-open operation's typed
        // outcome beside it — AppOpen pulls its own closure (NoOpenRead,
        // OpenResolution, ForwardEnd, ServiceInfo) each into its own file, the
        // readiness fact OpenReady arrives through OpEvent's Ready arm's closure,
        // and the typed unhealthy acknowledgment is rooted because the command's
        // arguments carry it while no exported type references it.
        AppListRow, LiveRead<NamedRegistration>, NamedRegistration, AppLogs, AppOpen, UnhealthyAck,
        // D.7 (WI-1180) roots the Approvals wire beside them: the all-phase plan row,
        // and the exact plan's whole typed answer, whose dependency closure
        // (MigrationPlanDetail, PlanScopeFacts, PlanAppRef, PlanRef, PlanTriggerFacts,
        // PlanRiskFacts, PlanChange, PlanStep) renders each into its own file. The
        // rows' from/to halves are optional JsonValues — an omitted property stays
        // absent on the wire, an explicit JSON null stays null.
        MigrationPlanRow, NamedPlan,
        // WI-1081 roots the Add wizard's one local source inspection beside them:
        // the report's two halves (Git beside manifest), whose dependency closures
        // (CheckoutSource, SourceSuggestion, SourceUnavailable, SelectedManifestRead,
        // UnreadableWhy, ManifestFacts, ManifestReadUnavailable) render each into
        // their own file. WI-1085 roots the Add wizard's registration wire beside
        // them: the form the page fills, its typed refusals, the prepare answer's
        // dependency closure (CoverageGate, NoRegistration, ProbeUnavailable) and
        // the confirmed execution's outcome (RegistrationApplied, whose closure
        // carries RegistrationNotice) each into their own file.
        AddSourceRead, AddSourceManifest,
        AppAddForm, AppAddFormRefusal, AppAddPrepared, RegistrationApplied,
        // WI-1163 roots the Add form's two best-effort target hints beside them:
        // the typed answer whose two halves (default environment, namespaces)
        // render into their own files, each with its honest
        // declared/unset/denied/unknown arms — an unobserved default is
        // `unknown`, never a claimed unset.
        AddHints, DefaultEnvironmentHint, NamespaceHint,
        // WI-1099 roots the Remove wire beside them: the four-choice form
        // (explicit retention, unknown fields refused), the scope choice, the
        // prepare answer's dependency closure (the core review's typed
        // refusals and the missing identity fact), and the confirmed
        // execution's typed outcome with its per-member receipts.
        AppRemoveForm, AppRemoveScope, AppRemovePrepared, NoRemovePlan, RemoveApplied,
        RemovalReceipt,
        // WI-1110 roots the Restart wire beside them: the three-choice form
        // (unknown fields refused at the form and at the scope variant),
        // the prepare answer's dependency closure (the core prepare's
        // typed refusals, the restart review and its per-workload facts),
        // and the confirmed execution's typed outcome with its
        // per-workload receipts (the roll and record facts).
        AppRestartForm, AppRestartScope, AppRestartPrepared, NoRestartPlan, RestartApplied,
        AppRotateCredentialsForm, AppRotateCredentialsPrepared, RotationClaimTarget,
        NoRotateCredentialsPlan, RotateClaimOutcome, RotateClaimReceipt,
        RotateCredentialsExecuted,
        // WI-1116 roots the Rollback wire beside them: the four-choice form
        // (unknown fields refused at the form and at each choice's own
        // variant), the prepare answer's dependency closure (the core
        // prepare's typed refusals, with the object and widen causes they
        // name), and the confirmed execution's typed receipt with the ONE
        // write's fact (the patch or the pin apply).
        AppRollbackForm, AppRollbackScope, AppRollbackDestination, AppRollbackPrepared,
        NoRollbackPlan, RollbackExecuted,
        // WI-1123 roots the Unpin wire beside them: the three-choice form
        // (the workload REQUIRED, unknown fields refused at the form), the
        // prepare answer's dependency closure (the core prepare's typed
        // refusals, with the object they name), and the confirmed
        // execution's typed receipt with the ONE write's release fact
        // (UnpinReleaseFact) and the stale-review refusal (NoUnpinExecution),
        // each into its own file through the closure.
        AppUnpinForm, AppUnpinPrepared, NoUnpinPlan, UnpinExecuted,
        // WI-1185 roots the MigrationPlan approval wire beside them: the
        // three-choice form (the exact row address REQUIRED, unknown fields
        // refused at the form), the prepare answer (the plan's whole typed
        // detail beside the held review, the OS gesture pinned on the
        // wire) and its dependency closure (the core prepare's typed
        // refusals, with the observed phase they name or explicitly
        // omit), and the confirmed execution's typed receipt with the ONE
        // write's fact (MigrationApprovalFact) and the stale-review
        // refusal (NoMigrationApprovalExecution), each into its own file
        // through the closure.
        MigrationApproveForm, MigrationApprovePrepared, NoMigrationApproval,
        MigrationApproveExecuted, MigrationApprovalFact, NoMigrationApprovalExecution,
        // WI-1182: platform-scope rejection wire and closure.
        MigrationRejectForm, MigrationRejectPrepared, NoMigrationRejection,
        MigrationRejectExecuted, MigrationRejectionFact, NoMigrationRejectionExecution,
        // D.8a (WI-1194): SharedDatabase wire and closure.
        BoundClaimRef,
        SharedDatabaseRow, SharedDatabaseDetail, NamedSharedDatabase,
        DbCreateForm, DbCreatePrepared, DbCreateExecuted, NoDbCreate,
        DbRemoveForm, DbRemovePrepared, DbRemoveExecuted, NoDbRemove,
        // D.8b (WI-1195): SharedVolume wire and closure.
        SharedVolumeRow, SharedVolumeDetail, NamedSharedVolume,
        VolumeCreateForm, VolumeCreatePrepared, VolumeCreateExecuted, NoVolumeCreate,
        VolumeRemoveForm, VolumeRemovePrepared, VolumeRemoveExecuted, NoVolumeRemove,
        // D.8c (WI-1196): SealedSecret wire and closure.
        SealedSecretRow,
        SecretSealEntryForm, SecretSealForm, SecretSealPrepared, SecretSealExecuted, NoSecretSeal,
        SecretRemoveForm, SecretRemovePrepared, SecretRemoveExecuted, NoSecretRemove,
        // D.8d (WI-1197): SourceCredential wire and closure.
        SourceCredentialCondition, SourceCredentialRow, SourceCredentialDetail, NamedSourceCredential,
        RepoCredsAddForm, RepoCredsAddPrepared, RepoCredsAddExecuted, NoRepoCredsAdd,
        RepoCredsRotateForm, RepoCredsRotatePrepared, RepoCredsRotateExecuted, NoRepoCredsRotate,
        RepoCredsRemoveForm, RepoCredsRemovePrepared, RepoCredsRemoveExecuted, NoRepoCredsRemove,
        // D.9 (WI-1200): Networking wire and closure.
        CertExpiryKind, DomainRow, ImportedCertRow, FirewallPosture, NetworkingDomainsReport,
        DomainAddForm, DomainAddPrepared, DomainAddExecuted, NoDomainAdd,
        DomainRemoveForm, DomainRemovePrepared, DomainRemoveExecuted, NoDomainRemove,
        CertImportForm, CertImportPrepared, CertImportExecuted, NoCertImport,
        EgressProfile, EgressStatus, EgressSetForm, EgressSetPrepared, EgressSetExecuted,
        TargetPublicIpState, TargetPublicIpReport,
        FirewallToggleForm, FirewallTogglePrepared, FirewallToggleOutcome, NoFirewallToggle,
        // D.10 (WI-1203): Platform operations & rescue wire and closure.
        AutoscaleMode, RecheckOutcome, PlatformRecheckArgs, PlatformRecheckExecuted,
        PlatformUpgradeForm, PlatformUpgradePrepared, PlatformUpgradeExecuted,
        PlatformFreezeForm, PlatformFreezePrepared, PlatformFreezeExecuted,
        PlatformUnfreezeForm, PlatformUnfreezePrepared, PlatformUnfreezeExecuted,
        PlatformRescueForm, PlatformRescuePrepared, RescueExecuted,
        PlatformAutoscaleSetForm, PlatformAutoscaleSetPrepared, PlatformAutoscaleExecuted,
        PlatformEnvSetForm, PlatformEnvSetPrepared, PlatformEnvExecuted,
        // D.11 (WI-1207): Backups, export, and restore wire and closure.
        BackupJobKind, BackupJobOutcomeKind, BackupScheduleConfig, BackupJobSummary,
        BackupRunnerStatus, BackupConditionView, BackupStatusReport, LiveRead<BackupStatusReport>,
        BackupRepoSource, BackupListForm, SnapshotOriginKind,
        BackupSnapshotSummaryMeta, BackupSnapshotRow, BackupListReport,
        BackupShowForm, SnapshotUnfinishedRun, SnapshotManifestResource, BackupSnapshotDetail,
        BackupEnableForm, BackupEnablePrepared, BackupEnableExecuted, NoBackupEnable,
        BackupDisableForm, BackupDisablePrepared, BackupDisableExecuted, NoBackupDisable,
        BackupSetForm, BackupSetPrepared, BackupSetExecuted, NoBackupSet,
        BackupRunForm, BackupRunPrepared, BackupRunExecuted, NoBackupRun,
        BackupStagingMode, BackupCreateForm, BackupCreatePrepared, BackupCreateExecuted,
        NoBackupCreate,
        BackupExportForm, BackupExportPrepared, BackupExportExecuted, NoBackupExport,
        BackupCheckForm, BackupCheckPrepared, BackupCheckExecuted, NoBackupMaintenance,
        BackupUnlockForm, BackupUnlockPrepared, BackupUnlockExecuted,
        BackupPruneForm, BackupPrunePrepared, BackupPruneExecuted, NoBackupPrune,
        RestoreSchedulePolicy, BackupRestoreForm, BackupRestorePrepared, BackupRestoreExecuted,
        NoBackupRestore,
        // D.12 (WI-440): Cluster & node lifecycle wire and closure.
        ClusterAccessStatus, SecretFetchSource, TargetAccessForm,
        NoUp, UpExecuted, LifecycleUpForm, LifecycleUpPrepared,
        NoApply, ApplyExecuted, LifecycleApplyForm, LifecycleApplyPrepared,
        DestroyResourceSummary, NoDestroy, DestroyExecuted, LifecycleDestroyForm, LifecycleDestroyPrepared,
        NoImport, ImportExecuted, LifecycleImportForm, LifecycleImportPrepared,
        ClusterBootstrapExecuted, LifecycleBootstrapForm, LifecycleBootstrapPrepared,
        LifecycleKubeconfigForm, LifecycleKubeconfigOutcome,
        LifecycleArgocdCredsForm, LifecycleArgocdCredsOutcome,
        ArgocdOpenOutcome, LifecycleOpenArgocdForm,
        NoNodePrep, NodePrepExecuted, NodePrepForm, NodePrepPrepared,
        // WI-1131 roots the Validate door's whole typed verdict beside them:
        // the selection's scope facts and the roster beside the exact
        // diagnostics, whose dependency closure (ValidationScope,
        // ValidationScopeKind, ValidationWorkload and the Add read's shared
        // UnreadableWhy) renders each into its own file.
        SelectedValidation,
        // WI-1089 roots the Add wizard's LOCAL Generate wire beside them: the
        // request, the suggestions DTO (whose detection/confidence/choice
        // closure renders each into its own file), the held ready answer and
        // the typed refusals, and the execute outcome — the review, the core
        // refusal and the gitignore effects are the CORE's own types, rooted
        // so each keeps its file.
        LocalScaffoldArgs, LocalScaffoldSuggestions, LocalScaffoldPlanned, LocalScaffoldRefusal,
        HeldLocalScaffold, ExtraWhy, LocalScaffoldDetection, LocalScaffoldConfidence,
        LocalScaffoldRuntimeChoice, LocalScaffoldGenerated, LocalScaffoldReview, NoLocalManifest,
        GitignorePlan, GitignoreDone, LocalScaffoldOutcome,
        // WI-1134 roots the STANDALONE scaffold wire beside them: the request
        // with its closed Create/Replace intent, the held ready answer and
        // the typed refusals, and the confirmed execution's outcome — the
        // review, the core refusal, the reviewed replacement, the reviewed
        // legacy module's paths and the manifest/cleanup receipts are the
        // CORE's own types, rooted so each keeps its file.
        StandaloneScaffoldArgs, StandaloneScaffoldIntent, StandaloneScaffoldPlanned,
        StandaloneScaffoldRefusal, HeldStandaloneScaffold, NoStandaloneScaffold,
        StandaloneScaffoldReview, ReplacedManifest, LegacyModuleCleanup,
        StandaloneScaffoldGenerated, StandaloneScaffoldOutcome, ManifestDone,
        LegacyCleanupDone,
        Outcome<NodeStatus>, NodeStatus, ClusterReach, Health, StatusReport, TopRead,
        PlatformReport, Line, LineView, NotifierState, NotifierInfo, TargetPulse, InboxId,
        InboxKind, GapReason, CheckGap, InboxItem, NavigationSection, WindowVisibility, Navigate,
        // tray.rs (WI-905): the tray capability and first-close notice contracts. `TrayInfo`
        // pulls the capability and the notice as dependencies; all four are rooted so each
        // keeps its own file even after a dependency change. The readiness registration's
        // identity (WI-953) is rooted beside them.
        TrayCapability, TrayCloseNotice, TrayInfo, TrayNoticeChoice, TrayNoticeRegistration,
        // notice_permission.rs (WI-993): the honest authorization read's answer and the
        // explicit ask's outcome, both rooted so each keeps its own file. The
        // introduction's once-per-installation offer (WI-997) is rooted beside them.
        NoticePermission, NoticePermissionIntroduction, NoticePermissionOutcome,
        // updater.rs: lock-gated in-app update check and install contracts.
        UpdateCheck, UpdateInstallArgs, UpdateInstallResult,
        // The test-only fixture packs (WI-663, WI-665, WI-670, WI-685, WI-689): the
        // types the paired `fixtures/d5-reports.ts`, `fixtures/h1-access.ts`,
        // `fixtures/h1-screens.ts`, `fixtures/d5-matrix.ts` and `fixtures/d5-reach.ts`
        // literals `satisfies`-check against.
        d5_fixtures::D5FixturePack,
        h1_access_fixtures::H1AccessFixtures,
        h1_screen_fixtures::H1ScreenFixtures,
        d5_matrix_fixtures::D5MatrixFixtures,
        d5_reach_fixtures::D5ReachFixtures,
    );
    fs::write(dir.join("commands.ts"), commands_ts()).unwrap();
    fs::write(dir.join("errors.ts"), errors_ts()).unwrap();
    fs::write(dir.join("events.ts"), events_ts()).unwrap();
    fs::write(dir.join("core-errors.ts"), core_errors_ts()).unwrap();
    fs::write(dir.join("target.ts"), target_ts()).unwrap();
    fs::write(dir.join("lock.ts"), lock_ts()).unwrap();
    fs::create_dir_all(dir.join("fixtures")).unwrap();
    fs::write(dir.join("fixtures/target-names.json"), target_names_json()).unwrap();
    fs::write(dir.join("fixtures/ui-errors.json"), ui_errors_json()).unwrap();
    // The D.5 fixture pack (WI-663): both artifacts cut from one serialized `Value` —
    // `paired_artifacts` returns the pair, never two separately authored truths.
    let (d5_reports_json, d5_reports_ts) = d5_fixtures::paired_artifacts();
    fs::write(dir.join("fixtures/d5-reports.json"), d5_reports_json).unwrap();
    fs::write(dir.join("fixtures/d5-reports.ts"), d5_reports_ts).unwrap();
    // The H1 access-state pack (WI-665): both artifacts cut from one serialized `Value`,
    // the same one-pair discipline as the D.5 pack above.
    let (h1_access_json, h1_access_ts) = h1_access_fixtures::paired_artifacts();
    fs::write(dir.join("fixtures/h1-access.json"), h1_access_json).unwrap();
    fs::write(dir.join("fixtures/h1-access.ts"), h1_access_ts).unwrap();
    // The H1 screen pack (WI-670): both artifacts cut from one serialized `Value`, the
    // same one-pair discipline as the packs above.
    let (h1_screens_json, h1_screens_ts) = h1_screen_fixtures::paired_artifacts();
    fs::write(dir.join("fixtures/h1-screens.json"), h1_screens_json).unwrap();
    fs::write(dir.join("fixtures/h1-screens.ts"), h1_screens_ts).unwrap();
    // The strict Core matrix pack (WI-685): both artifacts cut from one serialized
    // `Value`, the same one-pair discipline as the packs above.
    let (d5_matrix_json, d5_matrix_ts) = d5_matrix_fixtures::paired_artifacts();
    fs::write(dir.join("fixtures/d5-matrix.json"), d5_matrix_json).unwrap();
    fs::write(dir.join("fixtures/d5-matrix.ts"), d5_matrix_ts).unwrap();
    // The owned-input reach pack (WI-689): both artifacts cut from one serialized
    // `Value`, the same one-pair discipline as the packs above.
    let (d5_reach_json, d5_reach_ts) = d5_reach_fixtures::paired_artifacts();
    fs::write(dir.join("fixtures/d5-reach.json"), d5_reach_json).unwrap();
    fs::write(dir.join("fixtures/d5-reach.ts"), d5_reach_ts).unwrap();

    let files = files_under(dir);
    check(dir, &files);
    // JSON has no comment syntax (scripts/check-spdx-headers.sh exempts it).
    for file in files
        .iter()
        .filter(|f| f.extension().is_none_or(|e| e != "json"))
    {
        let path = dir.join(file);
        let body = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{SPDX}{body}")).unwrap();
    }
    files
}

/// What the webview relies on, checked before anything is copied.
fn check(root: &Path, files: &BTreeSet<PathBuf>) {
    let mut lower = BTreeSet::new();
    for file in files {
        // macOS and Windows file systems ignore case: `Commands.ts` would overwrite `commands.ts`.
        let name = file.to_string_lossy().to_lowercase();
        assert!(lower.insert(name), "{} collides by case", file.display());
        let stem = file.file_stem().unwrap().to_string_lossy();
        // DOM and Node globals; a generated type of that name shadows them in every importer.
        assert!(
            !["Event", "Stream"].contains(&stem.as_ref()),
            "{}",
            file.display()
        );
        let body = fs::read_to_string(root.join(file)).unwrap();
        assert!(!body.contains("bigint"), "{}:\n{body}", file.display());
        for line in body.lines() {
            assert!(
                !line.starts_with("export type Event ") && !line.starts_with("export type Stream "),
                "{}: {line}",
                file.display()
            );
            // `import type { A } from "./B";`: the target must be one of the generated files.
            if let Some((_, from)) = line
                .strip_prefix("import ")
                .and_then(|l| l.split_once(" from "))
            {
                let target = from.trim_end_matches(';').trim_matches('"');
                let resolved = file.parent().unwrap().join(format!("{target}.ts"));
                let resolved = normalise(&resolved);
                assert!(
                    files.contains(&resolved),
                    "{}: {line} does not resolve ({})",
                    file.display(),
                    resolved.display()
                );
            }
        }
    }
}

/// `serde_json/../OpEvent.ts` → `OpEvent.ts`, without touching the file system.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => assert!(out.pop(), "{} escapes", path.display()),
            other => out.push(other),
        }
    }
    out
}

/// Every file below `root`, relative to it.
fn files_under(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_path_buf());
            }
        }
    }
    out
}

/// FNV-1a 64: a stable fingerprint for the preview manifest, not a security proof — the
/// parent re-hashes the retained bytes with SHA-256 later.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The preview manifest: one `relative path ⇥ byte length ⇥ FNV1a64 hex` line per file,
/// sorted by path (the set's own order). A sidecar for the retained preview root, never a
/// generated product output.
fn manifest_lines(root: &Path, files: &BTreeSet<PathBuf>) -> String {
    let mut out = String::new();
    for file in files {
        let bytes = fs::read(root.join(file)).unwrap();
        out.push_str(&format!(
            "{}\t{}\t{:016x}\n",
            file.display(),
            bytes.len(),
            fnv1a64(&bytes)
        ));
    }
    out
}

fn commands_ts() -> String {
    format!(
        "// Generated from desktop/ipc/src/commands.rs by `just desktop-ipc-types`. Do not edit.\n\
         \n\
         /** Every command the shell registers. */\n\
         {}\n\
         /** What a locked app still answers; everything else fails with `DESKTOP_ERROR_CODES.LOCKED`. */\n\
         {}",
        ts_array("COMMANDS", COMMANDS),
        ts_array("ALLOWED_WHILE_LOCKED", ALLOWED_WHILE_LOCKED),
    )
}

fn errors_ts() -> String {
    let mut codes: Vec<(String, &str)> = errors::ALL
        .iter()
        .map(|code| {
            let key = code
                .strip_prefix(ERROR_PREFIX)
                .unwrap_or_else(|| panic!("{code} lacks {ERROR_PREFIX}"))
                .to_ascii_uppercase();
            assert!(
                key.starts_with(|c: char| c.is_ascii_uppercase())
                    && key
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
                "{code} does not make a TypeScript key"
            );
            (key, *code)
        })
        .collect();
    codes.sort();
    let mut out = String::from(
        "// Generated from desktop/ipc/src/errors.rs by `just desktop-ipc-types`. Do not edit.\n\
         \n\
         /** The codes the desktop itself raises as `UiError.code`; core codes pass through. */\n\
         export const DESKTOP_ERROR_CODES = {\n",
    );
    for (key, code) in codes {
        out.push_str(&format!("  {key}: {},\n", ts_string(code)));
    }
    out.push_str("} as const;\n");
    out
}

/// `apprafter::target::not_found` → `TARGET_NOT_FOUND`: the prefix goes, `::` becomes `_`.
fn core_errors_ts() -> String {
    let mut pairs: Vec<(String, &str)> = codes::ALL
        .iter()
        .map(|code| {
            let key = code
                .strip_prefix("apprafter::")
                .unwrap_or_else(|| panic!("{code} lacks apprafter::"))
                .replace("::", "_")
                .to_ascii_uppercase();
            assert!(
                key.starts_with(|c: char| c.is_ascii_uppercase())
                    && key
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
                "{code} does not make a TypeScript key"
            );
            (key, *code)
        })
        .collect();
    pairs.sort();
    let keys: BTreeSet<&String> = pairs.iter().map(|(k, _)| k).collect();
    assert_eq!(keys.len(), pairs.len(), "two codes make one key");
    let mut out = String::from(
        "// Generated from apprafter-core's error::codes by `just desktop-ipc-types`. Do not edit.\n\
         \n\
         /** The codes the core raises or passes through as `UiError.code`. */\n\
         export const CORE_ERROR_CODES = {\n",
    );
    for (key, code) in pairs {
        out.push_str(&format!("  {key}: {},\n", ts_string(code)));
    }
    out.push_str("} as const;\n");
    out
}

/// Every tier, in order. The match stops compiling when cli-core gains a tier.
fn all_tiers() -> [Tier; 4] {
    let all = [Tier::Solo, Tier::Team, Tier::Prod, Tier::Regulated];
    for tier in all {
        match tier {
            Tier::Solo | Tier::Team | Tier::Prod | Tier::Regulated => {}
        }
    }
    all
}

/// D.3a's `apprafter_core::target::TARGET_NAME_MAX_LEN`, exported as is; the probe only
/// cross-checks it against `validate_name` (bytes: the rule is `len()`).
fn target_name_max_len() -> usize {
    let max = apprafter_core::target::TARGET_NAME_MAX_LEN;
    assert!(
        validate_name(&"a".repeat(max)).is_ok() && validate_name(&"a".repeat(max + 1)).is_err(),
        "TARGET_NAME_MAX_LEN is validate_name's limit"
    );
    max
}

/// D.3a's `cli_core::target::HETZNER_TOKEN_LEN`, exported as is; the probe only cross-checks it
/// against `validate_hetzner_token_format`.
fn hetzner_token_len() -> usize {
    let len = cli_core::target::HETZNER_TOKEN_LEN;
    for (n, ok) in [(len - 1, false), (len, true), (len + 1, false)] {
        assert_eq!(
            cli_core::validate_hetzner_token_format(&"a".repeat(n)).is_ok(),
            ok,
            "HETZNER_TOKEN_LEN vs {n}"
        );
    }
    len
}

fn target_ts() -> String {
    let tiers: String = all_tiers()
        .iter()
        .map(|t| {
            format!(
                "  {{ id: {}, level: {} }},\n",
                ts_string(&t.to_string()),
                t.level()
            )
        })
        .collect();
    format!(
        "// Generated from apprafter-core and cli-core by `just desktop-ipc-types`. Do not edit.\n\
         \n\
         /** The providers `target add` accepts. */\n\
         {}\n\
         /** The default-tier hints, in order, with the hardware tier each names. */\n\
         export const TIERS = [\n{tiers}] as const;\n\
         \n\
         /** The longest target name the core accepts, in UTF-8 bytes. */\n\
         export const TARGET_NAME_MAX_LEN = {};\n\
         \n\
         /** A Hetzner Cloud API token's length. */\n\
         export const HETZNER_TOKEN_LEN = {};\n\
         \n\
         /** Where a Hetzner Cloud API token is created, in the console's own labels: the CLI's wording. */\n\
         export const HETZNER_API_TOKENS_PAGE = {};\n\
         \n\
         /**\n \
         * The rebuild of the provisioned target `name` on another machine, one command per line:\n \
         * the CLI's own recipe (`apprafter_core::target::rebuild_recipe`).\n \
         */\n\
         {}",
        ts_array("SUPPORTED_PROVIDERS", SUPPORTED_PROVIDERS),
        target_name_max_len(),
        hetzner_token_len(),
        ts_text(cli_core::target::HETZNER_API_TOKENS_PAGE),
        rebuild_recipe_ts(),
    )
}

/// apprafter-core's lock constants: the length below which a new lock password is warned about
/// (D.4a O2), so the page's live warning counts as the core does.
fn lock_ts() -> String {
    format!(
        "// Generated from apprafter-core's lock module by `just desktop-ipc-types`. Do not edit.\n\
         \n\
         /** Below this many Unicode code points a new lock password is warned about, never refused (D.4a O2). */\n\
         export const RECOMMENDED_PASSWORD_CHARS = {RECOMMENDED_PASSWORD_CHARS};\n"
    )
}

/// `apprafter_core::target::rebuild_recipe` as a TypeScript function of the target's name: the
/// core's lines, rendered once with a marker for the name, each a template literal with the
/// marker as `${name}` — so the desktop shows the CLI's text and never a copy of it.
fn rebuild_recipe_ts() -> String {
    const MARK: &str = "\u{0}";
    let lines: String = apprafter_core::target::rebuild_recipe(MARK)
        .iter()
        .map(|line| {
            assert!(
                !line.contains('`') && !line.contains("${") && !line.contains('\\'),
                "{line:?} does not fit a template literal"
            );
            format!("  `{}`,\n", line.replace(MARK, "${name}"))
        })
        .collect();
    format!("export const rebuildRecipe = (name: string): readonly string[] => [\n{lines}];\n")
}

/// `validate_name` over cases that pin its order (length, then characters, then dashes) and its
/// unit (bytes): the frontend's rule answers each the same (rules.test.ts).
fn target_names_json() -> String {
    let max = target_name_max_len();
    let mut cases: Vec<String> = [
        "prod",
        "prod-eu-1",
        "A-1",
        "",
        "a b",
        "a_b",
        "a/b",
        "../x",
        "-prod",
        "prod-",
        "-",
        "pröd",
        "-a b",
    ]
    .map(String::from)
    .to_vec();
    cases.push("a".repeat(max));
    cases.push("a".repeat(max + 1));
    cases.push("ö".repeat(max / 2 + 1)); // over the limit in bytes, under it in UTF-16 units
    cases.push(format!("{} ", "a".repeat(max))); // too long and invalid: length first
    let rows: Vec<serde_json::Value> = cases
        .into_iter()
        .map(|name| {
            let problem = match validate_name(&name) {
                Ok(()) => serde_json::Value::Null,
                Err(problem) => UiError::from(&CoreError::InvalidTargetName {
                    name: name.clone(),
                    problem,
                })
                .fields["problem"]
                    .clone(),
            };
            serde_json::json!({ "name": name, "problem": problem })
        })
        .collect();
    format!("{}\n", serde_json::to_string_pretty(&rows).unwrap())
}

/// Real projections (`UiError::from(&CoreError)`) of the errors the UI maps to actions, from the
/// core's own list (`samples::ui_fixtures`, which the core's guard checks for CLI wording in the
/// help): the frontend's rules are tested on these, never on hand-made objects (bug 11).
fn ui_errors_json() -> String {
    let map: serde_json::Map<String, serde_json::Value> =
        apprafter_core::error::samples::ui_fixtures()
            .into_iter()
            .map(|(name, e)| {
                (
                    name.to_string(),
                    serde_json::to_value(UiError::from(&e)).unwrap(),
                )
            })
            .collect();
    format!("{}\n", serde_json::to_string_pretty(&map).unwrap())
}

fn events_ts() -> String {
    format!(
        "// Generated from desktop/ipc/src/lock.rs, app_info.rs, quit.rs, notifier.rs and tray.rs \
         by `just \
         desktop-ipc-types`. Do not edit.\n\
         \n\
         /** Emitted on every lock transition, with the new `LockState`. */\n\
         export const LOCK_CHANGED = {} as const;\n\
         \n\
         /** Emitted when a re-read finds the target store changed; no payload: read `app_info` \
         again. */\n\
         export const STORE_CHANGED = {} as const;\n\
         \n\
         /** Emitted when a quit begins with operations running, with `Quitting`. */\n\
         export const QUITTING = {} as const;\n\
         \n\
         /** The notifier re-read its targets' pulses; no payload: read `notifier_info` when its \
         handler lands. Dormant: the name is frozen; nothing emits it yet. */\n\
         export const PULSE_CHANGED = {} as const;\n\
         \n\
         /** The notifier appended to or changed the inbox; no payload: read `inbox_list` when \
         its handler lands. Dormant: the name is frozen; nothing emits it yet. */\n\
         export const INBOX_CHANGED = {} as const;\n\
         \n\
         /** The window's visibility changed, with `WindowVisibility`. Dormant: the name is \
         frozen; nothing emits it yet. */\n\
         export const WINDOW_VISIBILITY = {} as const;\n\
         \n\
         /** The shell should navigate, with `Navigate`. Dormant: the name is frozen; nothing \
         emits it yet. */\n\
         export const NAVIGATE = {} as const;\n\
         \n\
         /** The tray's cached state changed; no payload: read `tray_info` when its handler \
         lands. Dormant: the name is frozen; no publisher exists yet. */\n\
         export const TRAY_CHANGED = {} as const;\n",
        ts_string(LOCK_CHANGED),
        ts_string(STORE_CHANGED),
        ts_string(QUITTING),
        ts_string(PULSE_CHANGED),
        ts_string(INBOX_CHANGED),
        ts_string(WINDOW_VISIBILITY),
        ts_string(NAVIGATE),
        ts_string(TRAY_CHANGED),
    )
}

/// `export const NAME = [...] as const;`, sorted (the lists are sets), laid out as Biome would.
fn ts_array(name: &str, items: &[&str]) -> String {
    let mut items: Vec<&str> = items.to_vec();
    items.sort_unstable();
    let quoted: Vec<String> = items.into_iter().map(ts_string).collect();
    let one_line = format!("export const {name} = [{}] as const;", quoted.join(", "));
    if one_line.len() <= LINE_WIDTH {
        return format!("{one_line}\n");
    }
    let mut out = format!("export const {name} = [\n");
    for item in quoted {
        out.push_str(&format!("  {item},\n"));
    }
    out.push_str("] as const;\n");
    out
}

/// A single-quoted TypeScript string (desktop/biome.json `quoteStyle`). The names are plain
/// identifiers; anything that would need escaping is refused rather than escaped.
/// `value` as a single-quoted TypeScript string, for prose: spaces and non-ASCII letters pass,
/// anything that would need escaping does not.
fn ts_text(value: &str) -> String {
    assert!(
        !value.is_empty()
            && !value
                .chars()
                .any(|c| c.is_control() || c == '\'' || c == '\\' || c == '`'),
        "{value:?} needs escaping"
    );
    format!("'{value}'")
}

fn ts_string(value: &str) -> String {
    assert!(
        !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_graphic() && c != '\'' && c != '\\'),
        "{value:?} needs escaping"
    );
    format!("'{value}'")
}
