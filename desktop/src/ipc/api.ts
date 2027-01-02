// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One typed function per Rust command (generated/commands.ts). Arguments are camelCase, which
// Tauri maps onto the Rust parameters. Every rejection is an IpcError carrying a UiError; an
// authentication refusal is also heard by onAuthRefusal, whichever command it came from.
import { type Channel, type InvokeArgs, invoke } from '@tauri-apps/api/core';
import type { AppLogsArgs, AppOpenArgs } from './d6-contracts';
import type { AddHints } from './generated/AddHints';
import type { AddSourceRead } from './generated/AddSourceRead';
import type { AppAddForm } from './generated/AppAddForm';
import type { AppInfo } from './generated/AppInfo';
import type { AppListRow } from './generated/AppListRow';
import type { AppRemoveForm } from './generated/AppRemoveForm';
import type { AppRestartForm } from './generated/AppRestartForm';
import type { AppRollbackForm } from './generated/AppRollbackForm';
import type { AppRotateCredentialsForm } from './generated/AppRotateCredentialsForm';
import type { AppUnpinForm } from './generated/AppUnpinForm';
import type { BackupCheckForm } from './generated/BackupCheckForm';
import type { BackupCreateForm } from './generated/BackupCreateForm';
import type { BackupDisableForm } from './generated/BackupDisableForm';
import type { BackupEnableForm } from './generated/BackupEnableForm';
import type { BackupExportForm } from './generated/BackupExportForm';
import type { BackupListForm } from './generated/BackupListForm';
import type { BackupPruneForm } from './generated/BackupPruneForm';
import type { BackupRestoreForm } from './generated/BackupRestoreForm';
import type { BackupRunForm } from './generated/BackupRunForm';
import type { BackupSetForm } from './generated/BackupSetForm';
import type { BackupShowForm } from './generated/BackupShowForm';
import type { BackupStatusReport } from './generated/BackupStatusReport';
import type { BackupUnlockForm } from './generated/BackupUnlockForm';
import type { CatalogueSourceArg } from './generated/CatalogueSourceArg';
import type { CertImportForm } from './generated/CertImportForm';
import type { ClusterAccessStatus } from './generated/ClusterAccessStatus';
import type { COMMANDS } from './generated/commands';
import type { DbCreateForm } from './generated/DbCreateForm';
import type { DbRemoveForm } from './generated/DbRemoveForm';
import type { DomainAddForm } from './generated/DomainAddForm';
import type { DomainRemoveForm } from './generated/DomainRemoveForm';
import type { DraftId } from './generated/DraftId';
import type { EgressSetForm } from './generated/EgressSetForm';
import type { EgressStatus } from './generated/EgressStatus';
import { DESKTOP_ERROR_CODES } from './generated/errors';
import type { FirewallToggleForm } from './generated/FirewallToggleForm';
import type { InboxId } from './generated/InboxId';
import type { InboxItem } from './generated/InboxItem';
import type { LifecycleApplyForm } from './generated/LifecycleApplyForm';
import type { LifecycleArgocdCredsForm } from './generated/LifecycleArgocdCredsForm';
import type { LifecycleBootstrapForm } from './generated/LifecycleBootstrapForm';
import type { LifecycleDestroyForm } from './generated/LifecycleDestroyForm';
import type { LifecycleImportForm } from './generated/LifecycleImportForm';
import type { LifecycleKubeconfigForm } from './generated/LifecycleKubeconfigForm';
import type { LifecycleOpenArgocdForm } from './generated/LifecycleOpenArgocdForm';
import type { LifecycleUpForm } from './generated/LifecycleUpForm';
import type { LiveRead } from './generated/LiveRead';
import type { LocalScaffoldArgs } from './generated/LocalScaffoldArgs';
import type { LocalScaffoldPlanned } from './generated/LocalScaffoldPlanned';
import type { LocalScaffoldSuggestions } from './generated/LocalScaffoldSuggestions';
import type { LockOffPlan } from './generated/LockOffPlan';
import type { LockOnPlan } from './generated/LockOnPlan';
import type { LockOnWayArg } from './generated/LockOnWayArg';
import type { LockOnWays } from './generated/LockOnWays';
import type { LockSectionInfo } from './generated/LockSectionInfo';
import type { LockSlotKind } from './generated/LockSlotKind';
import type { LockState } from './generated/LockState';
import type { MigrationApproveForm } from './generated/MigrationApproveForm';
import type { MigrationPlanRow } from './generated/MigrationPlanRow';
import type { MigrationRejectForm } from './generated/MigrationRejectForm';
import type { NamedPlan } from './generated/NamedPlan';
import type { NamedRegistration } from './generated/NamedRegistration';
import type { NamedSharedDatabase } from './generated/NamedSharedDatabase';
import type { NamedSharedVolume } from './generated/NamedSharedVolume';
import type { NamedSourceCredential } from './generated/NamedSourceCredential';
import type { NetworkingDomainsReport } from './generated/NetworkingDomainsReport';
import type { NodePrepForm } from './generated/NodePrepForm';
import type { NoticePermission } from './generated/NoticePermission';
import type { NoticePermissionIntroduction } from './generated/NoticePermissionIntroduction';
import type { NoticePermissionOutcome } from './generated/NoticePermissionOutcome';
import type { NotifierInfo } from './generated/NotifierInfo';
import type { OpEvent } from './generated/OpEvent';
import type { OpId } from './generated/OpId';
import type { OpSummary } from './generated/OpSummary';
import type { PasswordAdvice } from './generated/PasswordAdvice';
import type { PlanView } from './generated/PlanView';
import type { PlatformAutoscaleSetForm } from './generated/PlatformAutoscaleSetForm';
import type { PlatformEnvSetForm } from './generated/PlatformEnvSetForm';
import type { PlatformFreezeForm } from './generated/PlatformFreezeForm';
import type { PlatformRecheckArgs } from './generated/PlatformRecheckArgs';
import type { PlatformReport } from './generated/PlatformReport';
import type { PlatformRescueForm } from './generated/PlatformRescueForm';
import type { PlatformUnfreezeForm } from './generated/PlatformUnfreezeForm';
import type { PlatformUpgradeForm } from './generated/PlatformUpgradeForm';
import type { ReadId } from './generated/ReadId';
import type { RepoCredsAddForm } from './generated/RepoCredsAddForm';
import type { RepoCredsRemoveForm } from './generated/RepoCredsRemoveForm';
import type { RepoCredsRotateForm } from './generated/RepoCredsRotateForm';
import type { RotateAnswered } from './generated/RotateAnswered';
import type { RotatePlan } from './generated/RotatePlan';
import type { RotateQuestionView } from './generated/RotateQuestionView';
import type { SealedSecretRow } from './generated/SealedSecretRow';
import type { SecretRemoveForm } from './generated/SecretRemoveForm';
import type { SecretSealForm } from './generated/SecretSealForm';
import type { SelectedValidation } from './generated/SelectedValidation';
import type { Settings } from './generated/Settings';
import type { SharedDatabaseRow } from './generated/SharedDatabaseRow';
import type { SharedVolumeRow } from './generated/SharedVolumeRow';
import type { SlotAddPlan } from './generated/SlotAddPlan';
import type { SourceCredentialRow } from './generated/SourceCredentialRow';
import type { SshKeyCandidate } from './generated/SshKeyCandidate';
import type { SshKeyInfo } from './generated/SshKeyInfo';
import type { StandaloneScaffoldArgs } from './generated/StandaloneScaffoldArgs';
import type { StandaloneScaffoldPlanned } from './generated/StandaloneScaffoldPlanned';
import type { StatusReport } from './generated/StatusReport';
import type { Subscribed } from './generated/Subscribed';
import type { SubscriptionId } from './generated/SubscriptionId';
import type { TargetAccessForm } from './generated/TargetAccessForm';
import type { TargetAddArgs } from './generated/TargetAddArgs';
import type { TargetListReport } from './generated/TargetListReport';
import type { TargetPublicIpReport } from './generated/TargetPublicIpReport';
import type { TargetReport } from './generated/TargetReport';
import type { Theme } from './generated/Theme';
import type { ToolchainReport } from './generated/ToolchainReport';
import type { TopRead } from './generated/TopRead';
import type { TrayInfo } from './generated/TrayInfo';
import type { TrayNoticeChoice } from './generated/TrayNoticeChoice';
import type { TrayNoticeRegistration } from './generated/TrayNoticeRegistration';
import type { UiError } from './generated/UiError';
import type { UpdateCheck } from './generated/UpdateCheck';
import type { UpdateInstallArgs } from './generated/UpdateInstallArgs';
import type { UpdateInstallResult } from './generated/UpdateInstallResult';
import type { VolumeCreateForm } from './generated/VolumeCreateForm';
import type { VolumeRemoveForm } from './generated/VolumeRemoveForm';
import type { WhoamiReport } from './generated/WhoamiReport';

/** The commands the functions below call; api.test.ts holds it equal to Rust's COMMANDS. */
export const API_COMMANDS = [
  'app_info',
  'settings_get',
  'settings_set',
  'lock_status',
  'lock_now',
  'unlock',
  'unlock_with_password',
  'activity',
  'quit',
  'op_list',
  'op_subscribe',
  'op_unsubscribe',
  'op_cancel',
  'op_discard',
  'op_execute',
  'window_ready',
  'theme_apply',
  // D.3: targets, doctor, whoami.
  'target_list',
  'target_show',
  'ssh_key_candidates',
  'ssh_key_inspect',
  'toolchain_status',
  'whoami',
  'op_start_verify_token',
  'op_start_machine_catalogue',
  'op_start_region_latencies',
  'op_start_doctor',
  'op_start_whoami',
  'op_plan_target_add',
  'op_plan_target_renew',
  'op_plan_target_use',
  'op_plan_target_rename',
  'op_plan_target_remove',
  'op_plan_target_machine',
  'target_draft_discard',
  // D.4a: the Security page.
  'lock_info',
  'op_plan_lock_on',
  'op_confirm_recovery_key',
  'copy_recovery_key',
  'op_recovery_key_saved',
  'op_plan_lock_finish',
  'op_plan_lock_off',
  'op_plan_slot_remove',
  'lock_on_ways',
  'op_plan_slot_add',
  'op_slot_material',
  'op_plan_rekey',
  'op_plan_recovery',
  'op_key_change_open',
  'op_key_change_answer',
  // D.5: live reads, node status, notifier and inbox (overview §4.12; WI-813).
  'cluster_status',
  'cluster_top',
  'platform_show',
  // D.6 (WI-1053): the Applications tab's read-only list, the same live-read path.
  'app_list',
  // D.6 (WI-1057): one exact registration's status, an optional workload pick beside it.
  'app_status',
  // D.6 (WI-1081): the Add wizard's one local source inspection — the chosen
  // folder (and its optional remote) over the same live-read path, Git beside
  // manifest, answered about no cluster.
  'add_source_inspect',
  // D.6 (WI-1163): the Add form's one target-hints read — the named target over
  // the same live-read path, the typed answer whole (each half its own honest
  // arm), best-effort beside the prepare and never its prerequisite.
  'app_add_hints',
  // D.6 (WI-1131): the Validate door's one local read — the explicitly
  // selected folder or `.cue` file over the same live-read path, the typed
  // verdict whole, answered about no cluster.
  'app_validate',
  // D.7 (WI-1180): the Approvals tab's two read-only reads — the whole
  // MigrationPlans list (every phase, every namespace), and one exact plan's
  // detail at its exact namespace+name. No decision command exists here.
  'migration_plans',
  'migration_plan',
  // D.8a (WI-1194): SharedDatabase reads and prepare operations.
  'data_db_list',
  'data_db_status',
  // D.8b (WI-1195): SharedVolume reads and prepare operations.
  'data_volume_list',
  'data_volume_status',
  // D.8c (WI-1196): SealedSecret reads and prepare operations.
  'data_secret_list',
  // D.8d (WI-1197): SourceCredential reads in `apprafter-system`.
  'data_repo_creds_list',
  'data_repo_creds_show',
  // D.9 (WI-1200): Networking reads.
  'network_ip',
  'network_domains_list',
  'network_egress_show',
  // D.11 (WI-1207): Backups status live read.
  'backup_status',
  'read_cancel',
  'op_start_node_status',
  // D.6 (WI-1065): one exact registration's streamed logs, the operation lifecycle.
  'op_start_app_logs',
  // D.6 (WI-1070): one exact registration's managed port-forward, the same
  // operation lifecycle, its typed ready fact and the browser-on-ready choice.
  'op_start_app_open',
  // D.6 (WI-1085): the Add wizard's registration prepare — the exact
  // user-editable form rides as `args`, the answer's OpId is followed to the
  // typed AppAddPrepared, and a ready answer's held plan runs once by opExecute.
  'op_start_app_add_prepare',
  // D.6 (WI-1099): the Remove confirmation's prepare — the four user-facing
  // choices ride as `args` (explicit retention required), the answer's OpId
  // is followed to the typed AppRemovePrepared, and a ready answer's held
  // DESTRUCTIVE plan runs once by opExecute, whose gesture asks the OS (or
  // the store's secret) before anything writes.
  'op_start_app_remove_prepare',
  // D.6 (WI-1110): the Restart confirmation's prepare — the three user-facing
  // choices ride as `args` (the every-vs-one scope REQUIRED, never
  // defaulted), the answer's OpId is followed to the typed
  // AppRestartPrepared, and a ready answer's held BOUNDED plan runs once by
  // opExecute — a restart replaces pods and loses nothing, so no
  // destructive gesture is asked.
  'op_start_app_restart_prepare',
  'op_start_app_rotate_credentials_prepare',
  // D.6 (WI-1116): the Rollback confirmation's prepare — the four
  // user-facing choices ride as `args` (both closed choices REQUIRED,
  // never defaulted), the answer's OpId is followed to the typed
  // AppRollbackPrepared, and a ready answer's held BOUNDED plan runs once
  // by opExecute — one conditional patch or one pin apply, so no
  // destructive gesture is asked.
  'op_start_app_rollback_prepare',
  // D.6 (WI-1123): the Unpin confirmation's prepare — the three
  // user-facing choices ride as `args` (the workload REQUIRED, never
  // defaulted; an omitted or null child is a refused argument and a blank
  // one the core's typed refusal), the answer's OpId is followed to the
  // typed AppUnpinPrepared, and a ready answer's held BOUNDED plan runs
  // once by opExecute — ONE guarded sparse apply, so no destructive
  // gesture is asked; the measured no-op and every refusal hold nothing
  // runnable.
  'op_start_app_unpin_prepare',
  // D.7 (WI-1185): the MigrationPlan approval's prepare — the explicitly
  // selected target and the selected row's exact namespace+name ride as `args`,
  // and a ready answer holds a bounded plan whose gesture is `'os'`, confirmed
  // once by opExecute.
  'op_start_migration_approve_prepare',
  // D.7 (WI-1182): platform-scope MigrationPlan rejection prepare — refuses
  // non-platform scopes natively and asks OS confirmation before writing.
  'op_start_migration_reject_prepare',
  // D.8a (WI-1194): SharedDatabase creation & removal prepare.
  'op_start_db_create_prepare',
  'op_start_db_remove_prepare',
  // D.8b (WI-1195): SharedVolume creation & removal prepare.
  'op_start_volume_create_prepare',
  'op_start_volume_remove_prepare',
  // D.8c (WI-1196): SealedSecret seal & removal prepare.
  'op_start_secret_seal_prepare',
  'op_start_secret_remove_prepare',
  // D.8d (WI-1197): SourceCredential add, rotate & removal prepare.
  'op_start_repo_creds_add_prepare',
  'op_start_repo_creds_rotate_prepare',
  'op_start_repo_creds_remove_prepare',
  // D.9 (WI-1200): Networking mutation prepares.
  'op_start_domain_add_prepare',
  'op_start_domain_remove_prepare',
  'op_start_cert_import_prepare',
  'op_start_firewall_toggle_prepare',
  'op_start_egress_set_prepare',
  // D.10 (WI-1203): Platform control-plane operations and upstream recheck.
  'op_start_platform_recheck',
  'op_start_platform_upgrade_prepare',
  'op_start_platform_freeze_prepare',
  'op_start_platform_unfreeze_prepare',
  'op_start_platform_rescue_prepare',
  'op_start_platform_autoscale_set_prepare',
  'op_start_platform_env_set_prepare',
  // D.11 (WI-1207): Backups, export, and restore operations.
  'op_start_backup_list',
  'op_start_backup_show',
  'op_start_backup_enable_prepare',
  'op_start_backup_disable_prepare',
  'op_start_backup_set_prepare',
  'op_start_backup_run_prepare',
  'op_start_backup_create_prepare',
  'op_start_backup_export_prepare',
  'op_start_backup_check_prepare',
  'op_start_backup_unlock_prepare',
  'op_start_backup_prune_prepare',
  'op_start_backup_restore_prepare',
  // D.6 (WI-1089): the Add wizard's LOCAL Generate surface — the one shared
  // runtime detection of the chosen folder beside the registry's closed
  // choices, and the local manifest preparation holding the reviewed
  // Generate plan the page confirms once by opExecute. Both carry the
  // page's own readId (the owner of the ask, like addSourceInspect) and
  // answer about a folder, never a cluster.
  'add_scaffold_suggest',
  'add_scaffold_prepare',
  // D.6 (WI-1134): the STANDALONE scaffold's prepare — the desktop twin of
  // `apprafter app scaffold`: the explicitly chosen folder, the closed
  // Create/Replace intent and the runtime/name/namespace/needs choices ride
  // the arguments, and the typed answer holds the BOUNDED review the page
  // confirms once by opExecute (the standalone result or partial outcome is
  // preserved there). It carries the page's own readId (the owner of the
  // ask, like addScaffoldPrepare) and answers about a folder, never a
  // cluster; it is a separate door from the Add wizard's LOCAL Generate
  // surface above, which gains nothing from it.
  'scaffold_prepare',
  'notifier_info',
  'notifier_set_target',
  'inbox_list',
  'inbox_mark',
  'inbox_mark_all_read',
  // The tray (WI-951): the cached read and the first-close notice's reply.
  'tray_info',
  'tray_notice_reply',
  // The mounted Notice consumer's readiness handshake (WI-953).
  'tray_notice_prepare',
  'tray_notice_ready',
  'tray_notice_revoke',
  // The foreground notification-authorization pair (WI-993).
  'notice_permission_read',
  'notice_permission_request',
  // The first-unlock introduction's once-per-installation offer (WI-997).
  'notice_permission_introduction_take',
  // D.12 (WI-440): Cluster & node lifecycle.
  'target_access_status',
  'op_start_lifecycle_up_prepare',
  'op_start_lifecycle_apply_prepare',
  'op_start_lifecycle_destroy_prepare',
  'op_start_lifecycle_import_prepare',
  'op_start_lifecycle_bootstrap_prepare',
  'op_start_lifecycle_kubeconfig',
  'op_start_lifecycle_argocd_creds',
  'op_start_lifecycle_open_argocd',
  'op_start_node_prep_prepare',
  'clear_secret_clipboard',
  'update_check',
  'update_install',
] as const satisfies readonly (typeof COMMANDS)[number][];

export type ApiCommand = (typeof API_COMMANDS)[number];

/** A command that rejected; `error` is what the UI shows and maps to an action. */
export class IpcError extends Error {
  readonly command: ApiCommand;
  readonly error: UiError;

  constructor(command: ApiCommand, error: UiError) {
    super(error.message);
    this.name = 'IpcError';
    this.command = command;
    this.error = error;
  }
}

function isUiError(value: unknown): value is UiError {
  if (typeof value !== 'object' || value === null) return false;
  const v = value as Record<string, unknown>;
  return (
    (typeof v.code === 'string' || v.code === null) &&
    typeof v.message === 'string' &&
    Array.isArray(v.causes)
  );
}

/**
 * Whatever a call or a callback rejected with, as the UiError the UI shows: an IpcError's own,
 * a UiError as it is (a command answers with one), and anything else — Tauri's own refusals (the
 * ACL, bad arguments) are text — as a message with no code.
 */
export function uiErrorOf(reason: unknown): UiError {
  if (reason instanceof IpcError) return reason.error;
  if (isUiError(reason)) return reason;
  const message = reason instanceof Error ? reason.message : String(reason);
  return { code: null, message, help: null, causes: [], fields: {} };
}

/**
 * The refusals after which what app_info says of authentication may have changed: Linux shows
 * the password field once polkit finds no agent, and stops where the OS prompts after all.
 */
const AUTH_REFUSALS: ReadonlySet<string | null> = new Set([
  DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
  DESKTOP_ERROR_CODES.AUTH_FAILED,
  DESKTOP_ERROR_CODES.AUTH_BUSY,
]);

const authRefusalListeners = new Set<(error: UiError) => void>();

/**
 * Hear every authentication refusal (`auth_unavailable`, `auth_failed`, `auth_busy`) from any
 * command, before its caller does; the returned function stops it.
 */
export function onAuthRefusal(listener: (error: UiError) => void): () => void {
  authRefusalListeners.add(listener);
  return () => {
    authRefusalListeners.delete(listener);
  };
}

async function call<T>(command: ApiCommand, args?: InvokeArgs): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (reason) {
    const error = uiErrorOf(reason);
    if (AUTH_REFUSALS.has(error.code)) {
      for (const listener of authRefusalListeners) {
        try {
          listener(error);
        } catch (failure) {
          console.error('an authentication refusal listener failed:', failure);
        }
      }
    }
    throw new IpcError(command, error);
  }
}

export const appInfo = () => call<AppInfo>('app_info');
export const settingsGet = () => call<Settings>('settings_get');
/** Save and apply; the settings now in use. */
export const settingsSet = (settings: Settings) => call<Settings>('settings_set', { settings });
export const lockStatus = () => call<LockState>('lock_status');
/** Lock now; the resulting state (unlocked when the lock is off). */
export const lockNow = () => call<LockState>('lock_now');
/** Rust asks the OS for the owner; the resulting state. */
export const unlock = () => call<LockState>('unlock');
/**
 * The lock screen's own password field, shown where the OS cannot prompt
 * (`AuthInfo.passwordField`): Rust checks the password as `unlock` asks the OS; the resulting
 * state. A refusal may carry what the OS said (PAM's messages) in `error.fields.messages`.
 */
export const unlockWithPassword = (password: string) =>
  call<LockState>('unlock_with_password', { password });
/** The owner did something: the idle time starts again. */
export const activity = () => call<void>('activity');
export const quit = () => call<void>('quit');
/** Running and recently ended operations, the latest started first. */
export const opList = () => call<OpSummary[]>('op_list');
/** The events so far, and every later one on `onEvent`. */
export const opSubscribe = (opId: OpId, onEvent: Channel<OpEvent>) =>
  call<Subscribed>('op_subscribe', { opId, onEvent });
export const opUnsubscribe = (opId: OpId, subscription: SubscriptionId) =>
  call<void>('op_unsubscribe', { opId, subscription });
export const opCancel = (opId: OpId) => call<void>('op_cancel', { opId });
export const opDiscard = (opId: OpId) => call<void>('op_discard', { opId });
/**
 * Run a confirmed plan; `onEvent` follows it. When the plan needs the owner's gesture Rust asks
 * the OS — or, given `password` (the confirm dialog's own field, shown where
 * `AuthInfo.passwordField`), checks it instead; a refusal may then carry what the OS said in
 * `error.fields.messages`. A failed gesture (`auth_failed`), a busy prompt, a gesture asked the
 * way that is not there (`auth_unavailable` with `no_agent`, `use_password_field` or
 * `use_system_prompt`) and an
 * expired password (`password_expired`) keep the plan: the same `opId` can be executed again.
 */
export const opExecute = (opId: OpId, onEvent: Channel<OpEvent>, password?: string) =>
  call<SubscriptionId>(
    'op_execute',
    password === undefined ? { opId, onEvent } : { opId, onEvent, password },
  );
/** The page has painted: the window, created hidden, shows. */
export const windowReady = () => call<void>('window_ready');
/**
 * The native window follows the theme setting: Light and Dark as they are; System left to the
 * OS on macOS and Windows, and on Linux resolved by Rust from the desktop's colour scheme and
 * followed while it stays System. Answered while locked.
 */
export const themeApply = (theme: Theme) => call<void>('theme_apply', { theme });

// D.3: targets, doctor, whoami. A read (`opStart*`) answers with the id of an operation to follow
// (`opSubscribe`) and cancel (`opCancel`); a plan (`opPlanTarget*`) with the view to confirm and
// then execute (`opExecute`). Every target is named: none of these acts on the CLI's default.

/** Every target in the store, the unreadable ones listed apart. */
export const targetList = () => call<TargetListReport>('target_list');
/** One target in full; an unknown name is `TARGET_NOT_FOUND` with the names there are. */
export const targetShow = (name: string) => call<TargetReport>('target_show', { name });
/** The public keys under `~/.ssh` the key picker offers. */
export const sshKeyCandidates = () => call<SshKeyCandidate[]>('ssh_key_candidates');
export const sshKeyInspect = (path: string) => call<SshKeyInfo>('ssh_key_inspect', { path });
/** Each tool the app runs and where it was looked for. */
export const toolchainStatus = () => call<ToolchainReport>('toolchain_status');
/** The About row: no ping (its verification is `skipped`); `opStartWhoami` verifies. */
export const whoami = () => call<WhoamiReport>('whoami');
/** The token crosses IPC here, once; the read's result (TokenVerified) names its draft. */
export const opStartVerifyToken = (provider: string, token: string) =>
  call<OpId>('op_start_verify_token', { provider, token });
/** The regions and machines a picker offers, read with a draft's token or a stored target's. */
export const opStartMachineCatalogue = (source: CatalogueSourceArg) =>
  call<OpId>('op_start_machine_catalogue', { source });
export const opStartRegionLatencies = (regions: readonly string[]) =>
  call<OpId>('op_start_region_latencies', { regions });
/** Doctor on the target called `target` (`noPing` maps to `--no-ping`). */
export const opStartDoctor = (target: string, noPing?: boolean) =>
  call<OpId>('op_start_doctor', noPing ? { target, noPing: true } : { target });
/** whoami with a ping of the CLI default's stored token. */
export const opStartWhoami = () => call<OpId>('op_start_whoami');
/** Plan adding a target with a verified token's draft (bounded); the plan takes the draft. */
export const opPlanTargetAdd = (args: TargetAddArgs) =>
  call<PlanView>('op_plan_target_add', { args });
/**
 * Plan renewing a target (bounded): a new token, a new SSH key path (as `sshKeyInspect` answers
 * it), or both — `target add <name> --renew [--token] [--ssh-key <path>]`. A token crosses IPC
 * here, once per attempt; `token: null` changes the key alone and keeps the credentials. The core
 * refuses a renewal that would change nothing.
 */
export const opPlanTargetRenew = (name: string, token: string | null, sshKey: string | null) =>
  call<PlanView>('op_plan_target_renew', { name, token, sshKey });
/** Plan making `name` the CLI's default (reversible: execute it at once). */
export const opPlanTargetUse = (name: string) => call<PlanView>('op_plan_target_use', { name });
export const opPlanTargetRename = (from: string, to: string) =>
  call<PlanView>('op_plan_target_rename', { from, to });
/** Plan removing `name` from this computer (destructive: the OS gesture runs in `opExecute`). */
export const opPlanTargetRemove = (name: string) =>
  call<PlanView>('op_plan_target_remove', { name });
/** Plan changing the machine of `name` (bounded); a provisioned target is refused. */
export const opPlanTargetMachine = (name: string, sku: string, region: string | null) =>
  call<PlanView>('op_plan_target_machine', { name, sku, region });
/** The add wizard closed: its draft goes. An unknown draft is no error. */
export const targetDraftDiscard = (draftId: DraftId) =>
  call<void>('target_draft_discard', { draftId });

// D.4a: the Security page. Every secret goes to Rust as a command argument and is never kept here;
// the recovery key comes back once, in `LockOnPlan`, for the Protect dialog to show.

/** Where the store keeps its secrets, its slots, this computer's limits and the app's protections. */
export const lockInfo = () => call<LockSectionInfo>('lock_info');
/** What Protect's "How it opens" step offers before anything is asked (D.4b §7.2). */
export const lockOnWays = () => call<LockOnWays>('lock_on_ways');
/** Plan Protect: the chosen way's secret checked in Rust, a new recovery key shown once. */
export const opPlanLockOn = (way: LockOnWayArg, secret: string, timeoutMinutes: number | null) =>
  call<LockOnPlan>('op_plan_lock_on', { way, secret, timeoutMinutes });
/** The recovery key typed back in full, compared in Rust; the plan runs only once it matches. */
export const opConfirmRecoveryKey = (opId: OpId, typed: string) =>
  call<void>('op_confirm_recovery_key', { opId, typed });
/** Rust copies the plan's recovery key, marked to stay out of clipboard history, and clears it after 60 s. */
export const copyRecoveryKey = (opId: OpId) => call<void>('copy_recovery_key', { opId });
/** "I saved it": Rust takes the key off the clipboard, copies it no more, and only now takes it typed back. */
export const opRecoveryKeySaved = (opId: OpId) => call<void>('op_recovery_key_saved', { opId });
/** Plan finishing an interrupted Protect: both secrets open their slots first. */
export const opPlanLockFinish = (password: string, recovery: string) =>
  call<PlanView>('op_plan_lock_finish', { password, recovery });
/**
 * Plan Stop protecting: destructive; its gesture is the store's secret (`opExecute`'s password);
 * `needsKey` whether it uses the shared age key (only for a cache).
 */
export const opPlanLockOff = () => call<LockOffPlan>('op_plan_lock_off');

/**
 * Plan removing one way to open a locked store (Destructive; D.4b-g1b): its gesture is a fresh
 * secret of the store (`StoreSecret`).
 */
export const opPlanSlotRemove = (given: string) => call<PlanView>('op_plan_slot_remove', { given });

/**
 * Plan adding a way to open a locked store (`password` or `os_password`; Bounded + `StoreSecret`).
 */
export const opPlanSlotAdd = (kind: LockSlotKind) =>
  call<SlotAddPlan>('op_plan_slot_add', { kind });

/**
 * Supply and check the new slot's secret for a pending `op_plan_slot_add` plan.
 */
export const opSlotMaterial = (opId: OpId, secret: string) =>
  call<PasswordAdvice | null>('op_slot_material', { opId, secret });

/** Plan `lock rekey` (or finishing an interrupted key change on a `rotating` store). */
export const opPlanRekey = () => call<RotatePlan>('op_plan_rekey');

/** Plan `lock recovery` (new recovery key, or finishing an interrupted key change). */
export const opPlanRecovery = () => call<RotatePlan>('op_plan_recovery');

/** Open a pending key-change plan with one fresh secret of the store. */
export const opKeyChangeOpen = (opId: OpId, typed: string) =>
  call<RotateQuestionView | null>('op_key_change_open', { opId, typed });

/** Answer the current question of a pending key-change plan. */
export const opKeyChangeAnswer = (opId: OpId, typed: string) =>
  call<RotateAnswered>('op_key_change_answer', { opId, typed });

// D.5: live reads, node status, notifier and inbox (overview §4.12, §4.6). A live read names its
// target and its own `readId`, and answers the read's `LiveRead` — a read that failed (an
// unknown target among them) is an ANSWER: its Core-classified reach with no report. Only a
// command refusal is a rejection: the lock (`locked`), a quitting app (`closing`), the startup
// fence (`outside_sandbox`), a read id that is not an owned read (`internal`), or a cancel —
// which is the cancelled error, never a failed reach. `readCancel` gives one of the page's own
// reads up; an ended or unknown id is no error. `opStartNodeStatus` keeps the operation
// lifecycle: follow the answer's OpId with `opSubscribe` and a `Channel<OpEvent>`; the finished
// Outcome carries the NodeStatus, or the operation ends `failed` with the store's own refusal.
// The notifier's and inbox's answers come from Rust's one notifier runtime; the hints
// `pulse-changed`/`inbox-changed` say when to read again.

/** One target's whole status read, owned by the page's `readId`. */
export const clusterStatus = (target: string, readId: ReadId) =>
  call<LiveRead<StatusReport>>('cluster_status', { target, readId });
/** One target's whole `top` read, buckets and node lines included. */
export const clusterTop = (target: string, readId: ReadId) =>
  call<LiveRead<TopRead>>('cluster_top', { target, readId });
/** One target's platform stack read; `report.stack` is null before a stack is bootstrapped. */
export const platformShow = (target: string, readId: ReadId) =>
  call<LiveRead<PlatformReport>>('platform_show', { target, readId });
/**
 * One target's whole `app list` read (D.6; WI-1158), owned by the page's `readId`:
 * the registration rows the named READ scope answers — the AppProject allow-list
 * (`project`, Rust's `apps` default when omitted), the all-projects drop
 * (`allProjects`) and the managed-label drop (`allManaged`) — whole and in cluster
 * list order. An empty list is `[]`, never null; a failed read is an ANSWER — its
 * Core-classified reach with no report, never an empty table. Only a command refusal
 * is a rejection: the lock, a quitting app, the startup fence, an unowned read id,
 * or a cancel.
 */
export const appList = (
  target: string,
  project: string | undefined,
  allProjects: boolean | undefined,
  allManaged: boolean | undefined,
  readId: ReadId,
) => call<LiveRead<AppListRow[]>>('app_list', { target, project, allProjects, allManaged, readId });
/**
 * One target's status read of one exact named registration (D.6, WI-1057; WI-1158),
 * owned by the page's `readId`: the registration's whole typed answer — `missing` is
 * a reached answer (the exact get answered and found nothing, never an error), and a
 * partial child read rides inside the report. `workload` is `null` when the screen
 * asks for the registration alone, and the optional scope arguments name the
 * visibility the row's list was read under — the drill-in runs under the SAME
 * filters, never another scope's. A failed read is an ANSWER — its Core-classified
 * reach with no report; only a command refusal is a rejection: the lock, a quitting
 * app, the startup fence, an unowned read id, or a cancel.
 */
export const appStatus = (
  target: string,
  registration: string,
  workload: string | null,
  project: string | undefined,
  allProjects: boolean | undefined,
  allManaged: boolean | undefined,
  readId: ReadId,
) =>
  call<LiveRead<NamedRegistration>>('app_status', {
    target,
    registration,
    workload,
    project,
    allProjects,
    allManaged,
    readId,
  });
/**
 * The Add wizard's one local source inspection (D.6, WI-1081), owned by the
 * page's `readId`: the chosen folder and its optional remote select the read
 * (`null` asks Rust's `origin` default), and the two halves answer side by
 * side — `git`'s suggestion or why none was possible, beside the manifest's
 * typed verdict or why it could not run at all. This read answers about a
 * folder, never a cluster: there is no reach and no receipt on the answer.
 * Only a command refusal is a rejection: the lock, a quitting app, the startup
 * fence, an unowned read id, or a cancel — which is the cancelled error.
 */
export const addSourceInspect = (path: string, remote: string | null, readId: ReadId) =>
  call<AddSourceRead>('add_source_inspect', { path, remote, readId });
/**
 * The Validate door's one local read (D.6, WI-1131), owned by the page's
 * `readId`: the explicitly selected folder or `.cue` file is the whole ask —
 * no target, no remote, no manifest body — and the typed verdict moves back
 * whole: `missing`, `unreadable` with its typed why, `valid` with the
 * selection's scope facts and the workload roster, or `invalid` with the
 * exact diagnostics, one element per finding. This read answers about a
 * folder, never a cluster: no reach, no receipt, and nothing is written
 * outside Rust's own scratch. Only a command refusal is a rejection: the
 * lock, a quitting app, the startup fence, an unowned read id, or a cancel —
 * which is the cancelled error; a missing `cue` is the established
 * toolchain refusal, never an invalid verdict.
 */
export const appValidate = (path: string, readId: ReadId) =>
  call<SelectedValidation>('app_validate', { path, readId });
/**
 * One target's whole MigrationPlans list read (D.7, WI-1180), owned by the page's
 * `readId`: EVERY plan in EVERY namespace, every phase, in cluster order — the same
 * rows `apprafter migration list` prints. An empty list is `[]`, never null; a
 * failed read is an ANSWER — its Core-classified reach with no report, never an
 * empty table (a refusal is its own state, never "no plans"). Read-only: no
 * decision command exists beside it. Only a command refusal is a rejection: the
 * lock, a quitting app, the startup fence, an unowned read id, or a cancel.
 */
export const migrationPlans = (target: string, readId: ReadId) =>
  call<LiveRead<MigrationPlanRow[]>>('migration_plans', { target, readId });
/**
 * One target's read-only detail read of ONE exact MigrationPlan (D.7, WI-1180),
 * owned by the page's `readId`: the exact `namespace`+`name` the list row carried
 * ARE the read's identity — a point GET at that address, never a bare-name search,
 * so two equal names in different namespaces never share an answer. `missing` is a
 * reached answer (the exact get answered and found nothing — a plan pruned between
 * the list and the drill-in), and a found plan's `from`/`to` halves distinguish an
 * explicit JSON `null` from an omitted property; a failed read is its
 * Core-classified reach with no report. Read-only: approve/reject stay CLI-only.
 * Only a command refusal is a rejection: the lock, a quitting app, the startup
 * fence, an unowned read id, or a cancel — which is the cancelled error.
 */
export const migrationPlan = (target: string, namespace: string, name: string, readId: ReadId) =>
  call<LiveRead<NamedPlan>>('migration_plan', { target, namespace, name, readId });
/** List SharedDatabases on the named target (all namespaces unless `namespace` is provided). */
export const dataDbList = (target: string, readId: ReadId, namespace?: string | null) => {
  const ns = namespace?.trim();
  return call<LiveRead<SharedDatabaseRow[]>>(
    'data_db_list',
    ns ? { target, readId, namespace: ns } : { target, readId },
  );
};
/** Read one SharedDatabase's full status by exact namespace + name (D.8a, WI-1194). */
export const dataDbStatus = (target: string, namespace: string, name: string, readId: ReadId) =>
  call<LiveRead<NamedSharedDatabase>>('data_db_status', { target, namespace, name, readId });
/** List SharedVolumes on the named target (all namespaces unless `namespace` is provided). */
export const dataVolumeList = (target: string, readId: ReadId, namespace?: string | null) => {
  const ns = namespace?.trim();
  return call<LiveRead<SharedVolumeRow[]>>(
    'data_volume_list',
    ns ? { target, readId, namespace: ns } : { target, readId },
  );
};
/** Read one SharedVolume's full status by exact namespace + name (D.8b, WI-1195). */
export const dataVolumeStatus = (target: string, namespace: string, name: string, readId: ReadId) =>
  call<LiveRead<NamedSharedVolume>>('data_volume_status', { target, namespace, name, readId });
/** List SealedSecrets on the named target (across all namespaces unless `namespace` is set). */
export const dataSecretList = (target: string, readId: ReadId, namespace?: string | null) =>
  call<LiveRead<SealedSecretRow[]>>('data_secret_list', {
    target,
    readId,
    ...(namespace !== undefined && namespace !== null && namespace.trim() !== ''
      ? { namespace: namespace.trim() }
      : {}),
  });
/** List all SourceCredentials in `apprafter-system` on the named target (D.8d, WI-1197). */
export const dataRepoCredsList = (target: string, readId: ReadId) =>
  call<LiveRead<SourceCredentialRow[]>>('data_repo_creds_list', { target, readId });
/** Read one SourceCredential's full status in `apprafter-system` (D.8d, WI-1197). */
export const dataRepoCredsShow = (target: string, name: string, readId: ReadId) =>
  call<LiveRead<NamedSourceCredential>>('data_repo_creds_show', { target, name, readId });
/** Read target public IPv4/IPv6 + local Cloudflare-origin posture (`target ip`, D.9 / WI-1200). */
export const networkIp = (target: string, readId: ReadId) =>
  call<TargetPublicIpReport>('network_ip', { target, readId });
/** Read allowed domains, imported certificates, and firewall posture (`target domain list`, D.9 / WI-1200). */
export const networkDomainsList = (target: string, readId: ReadId) =>
  call<LiveRead<NetworkingDomainsReport>>('network_domains_list', { target, readId });
/** Read platform egress profile + Git-managed ownership (`platform egress show`, D.9 / WI-1200). */
export const networkEgressShow = (target: string, readId: ReadId) =>
  call<LiveRead<EgressStatus>>('network_egress_show', { target, readId });
/** Read backup schedule, jobs, runner stats, and conditions (`backup status`, D.11 / WI-1207). */
export const backupStatus = (target: string, readId: ReadId) =>
  call<LiveRead<BackupStatusReport>>('backup_status', { target, readId });
/**
 * The Add form's one target-hints read (D.6, WI-1163), owned by the page's
 * `readId`: the named target is the whole ask, and the typed answer moves back
 * whole — each half its own honest arm (the PlatformStack's default environment
 * declared/unset/denied/unknown; the existing namespace names listed/denied/
 * unknown). An unavailable half is part of the answer, never a rejection; the
 * hints ride beside the Add prepare — the form edits freely with no hints at
 * all, and nothing here is a prerequisite of registering. Only a command
 * refusal is a rejection: the lock, a quitting app, the startup fence, an
 * unowned read id, or a cancel — which is the cancelled error.
 */
export const appAddHints = (target: string, readId: ReadId) =>
  call<AddHints>('app_add_hints', { target, readId });
/** Cancel one of the page's own reads by its id; an ended or unknown id is no error. */
export const readCancel = (readId: ReadId) => call<void>('read_cancel', { readId });
/** Start `node status` on one named target; follow the OpId through `opSubscribe`. */
export const opStartNodeStatus = (target: string) => call<OpId>('op_start_node_status', { target });
/**
 * Stream one exact named registration's logs on one named target (D.6, WI-1065):
 * the operation lifecycle — the answer is the OpId to follow with `opSubscribe`
 * and stop with `opCancel` (the stop ends the operation cancelled). The bytes
 * arrive as per-stream Output events on the subscription; the finished outcome
 * carries the typed `AppLogs` (generated/AppLogs), a refused start a completed
 * typed answer and a nonzero child exit a `failed` end.
 */
export const opStartAppLogs = (args: AppLogsArgs) => call<OpId>('op_start_app_logs', { ...args });
/**
 * Open (forward) one exact named registration on one named target (D.6, WI-1070):
 * the operation lifecycle — the answer is the OpId to follow with `opSubscribe`
 * and stop with `opCancel` (the stop ends the operation cancelled). The ONE
 * readiness fact arrives as the typed `ready` event (generated/OpenReady, the
 * numeric loopback port actually bound); no URL crosses this call in either
 * direction, and `openBrowser` only asks Rust to open it natively on that fact.
 */
export const opStartAppOpen = (args: AppOpenArgs) => call<OpId>('op_start_app_open', { ...args });
/**
 * Prepare the Add wizard's registration on one exact named target (D.6,
 * WI-1085): the operation lifecycle — the answer is the OpId to follow with
 * `opSubscribe`; its finished outcome carries the typed `AppAddPrepared`
 * (generated/AppAddPrepared): `ready` holds the bounded review the page
 * confirms ONCE by `opExecute` on `plan.opId`, and the other arms are typed
 * refusals. The arguments are exactly the user-editable form
 * (generated/AppAddForm) — no manifest, plan, provenance or Argo name exists
 * on this wire; a form the native gate refuses answers typed and starts
 * nothing beyond the read.
 */
export const opStartAppAddPrepare = (args: AppAddForm) =>
  call<OpId>('op_start_app_add_prepare', { args });
/**
 * Prepare the Remove confirmation's reviewed removal on one exact named
 * target (D.6, WI-1099): the operation lifecycle — the answer is the OpId to
 * follow with `opSubscribe`; its finished outcome carries the typed
 * `AppRemovePrepared` (generated/AppRemovePrepared): `ready` holds the
 * DESTRUCTIVE review the page confirms ONCE by `opExecute` on `plan.opId`
 * (the OS — or the store's secret — asked inside it, before anything
 * writes), and `refused` is the core's typed why. The arguments are exactly
 * the four user-facing choices (generated/AppRemoveForm): the explicitly
 * selected target, the selected row's exact `metadata.name`, the
 * single-vs-group scope, and the retention choice — REQUIRED, never
 * defaulted: a missing `keepData` is refused, the caller always sends its
 * choice explicitly (the UI's default sends `false`). No group member array,
 * UID, resourceVersion, finalizers, patch or finished plan exists on this
 * wire; the logical group is derived from the row's own label, and the whole
 * validated payload stays under the held plan's one OpId.
 */
export const opStartAppRemovePrepare = (args: AppRemoveForm) =>
  call<OpId>('op_start_app_remove_prepare', { args });
/**
 * Prepare the Restart confirmation's reviewed restart on one exact named
 * target (D.6, WI-1110): the operation lifecycle — the answer is the OpId
 * to follow with `opSubscribe`; its finished outcome carries the typed
 * `AppRestartPrepared` (generated/AppRestartPrepared): `ready` holds the
 * BOUNDED review the page confirms ONCE by `opExecute` on `plan.opId` — a
 * restart replaces pods and loses nothing, so its `gesture` is `none` and
 * no owner password is asked — and `refused` is the core's typed why. The
 * arguments are exactly the three user-facing choices
 * (generated/AppRestartForm): the explicitly selected target, the selected
 * row's exact `metadata.name`, and the REQUIRED every-vs-one scope
 * (generated/AppRestartScope) — an omitted or malformed scope is a refused
 * argument, never a silent every-workload roll. No namespace, no manifest,
 * no timestamp, no workload array, no replica count and no finished plan
 * exists on this wire; the workload set is derived from the registration's
 * own refs, and the whole validated payload stays under the held plan's
 * one OpId. Neither a receipt nor the review ever claims the rollout
 * completed — the pods are replaced by a controller afterwards.
 */
export const opStartAppRestartPrepare = (args: AppRestartForm) =>
  call<OpId>('op_start_app_restart_prepare', { args });
/**
 * Prepare a bounded credential rotation review for one named registration (WI-1253 / D.6).
 */
export const opStartAppRotateCredentialsPrepare = (args: AppRotateCredentialsForm) =>
  call<OpId>('op_start_app_rotate_credentials_prepare', { args });
/**
 * Prepare the Rollback confirmation's reviewed rollback on one exact named
 * target (D.6, WI-1116): the operation lifecycle — the answer is the OpId
 * to follow with `opSubscribe`; its finished outcome carries the typed
 * `AppRollbackPrepared` (generated/AppRollbackPrepared): `ready` holds the
 * BOUNDED review the page confirms ONCE by `opExecute` on `plan.opId` —
 * one conditional patch or one pin apply, so its `gesture` is `none` and
 * no owner password is asked — and `refused` is the core's typed why. The
 * arguments are exactly the four user-facing choices
 * (generated/AppRollbackForm): the explicitly selected target, the
 * selected row's exact `metadata.name`, and the two REQUIRED closed
 * choices — WHAT it covers (generated/AppRollbackScope:
 * `registration`, or exactly one `workload`) and TO WHERE
 * (generated/AppRollbackDestination, whose inner tag is exactly `to`:
 * `previous`, or `explicit` with its `value`) — an omitted or malformed
 * choice is a refused argument, never a silent whole-registration roll or
 * a silent "previous". No namespace, no manager, no manifest, no UID, no
 * resourceVersion, no pin reference and no resolved mode exists on this
 * wire; the whole validated payload stays under the held plan's one OpId.
 * A receipt names the write's fact — the patch REQUESTED, the pin PLACED —
 * and never a completed sync or a moved workload.
 */
export const opStartAppRollbackPrepare = (args: AppRollbackForm) =>
  call<OpId>('op_start_app_rollback_prepare', { args });
/**
 * Prepare the Unpin confirmation's reviewed release on one exact named
 * target (D.6, WI-1123): the operation lifecycle — the answer is the OpId
 * to follow with `opSubscribe`; its finished outcome carries the typed
 * `AppUnpinPrepared` (generated/AppUnpinPrepared): `ready` holds the
 * BOUNDED release review the page confirms ONCE by `opExecute` on
 * `plan.opId` — ONE identity-guarded sparse apply, so its `gesture` is
 * `none` and no owner password is asked; `already_unpinned` is the
 * measured no-op — the checked workload and namespace, nothing runnable,
 * no handle —; and `refused` is the core's typed why. The arguments are
 * exactly the three user-facing choices (generated/AppUnpinForm): the
 * explicitly selected target, the selected row's exact `metadata.name`,
 * and the REQUIRED workload the row's drill-in named (a placed sole
 * choice included) — an omitted or null child is a refused argument, and
 * a blank one is the core's typed refusal, never a defaulted sole pick.
 * No namespace, no manager, no old pin, no annotations, no UID, no
 * resourceVersion and no resolved mode exists on this wire; the whole
 * validated payload stays under the held plan's one OpId. A receipt names
 * the write's fact — the release REQUESTED, a lost reply honestly
 * `unknown` — and never a claim that the annotation disappeared or the
 * images rolled forward.
 */
export const opStartAppUnpinPrepare = (args: AppUnpinForm) =>
  call<OpId>('op_start_app_unpin_prepare', { args });
/**
 * Prepare the MigrationPlan approval review on one selected target and exact
 * `namespace`/`name` (D.7, WI-1185): the returned OpId completes with
 * `MigrationApprovePrepared` (`ready` with full `detail` + `plan` whose
 * `gesture` is `os`, or `refused` with `NoMigrationApproval` and no runnable
 * plan). Confirming runs once via `opExecute` and asks the OS gesture even when
 * the store secret is present.
 */
export const opStartMigrationApprovePrepare = (args: MigrationApproveForm) =>
  call<OpId>('op_start_migration_approve_prepare', { args });
/**
 * Prepare the platform-scope MigrationPlan rejection review on one selected target
 * and exact `namespace`/`name` (D.7, WI-1182): refuses non-platform scopes natively
 * (`unsupported_scope`), holds a `ready` review only for pending `platform` plans,
 * and asks the OS gesture on `opExecute`.
 */
export const opStartMigrationRejectPrepare = (args: MigrationRejectForm) =>
  call<OpId>('op_start_migration_reject_prepare', { args });
/** Prepare a SharedDatabase creation on the named target (D.8a, WI-1194). */
export const opStartDbCreatePrepare = (args: DbCreateForm) =>
  call<OpId>('op_start_db_create_prepare', { args });
/** Prepare a SharedDatabase removal on the named target (D.8a, WI-1194). */
export const opStartDbRemovePrepare = (args: DbRemoveForm) =>
  call<OpId>('op_start_db_remove_prepare', { args });
/** Prepare a SharedVolume creation on the named target (D.8b, WI-1195). */
export const opStartVolumeCreatePrepare = (args: VolumeCreateForm) =>
  call<OpId>('op_start_volume_create_prepare', { args });
/** Prepare a SharedVolume removal on the named target (D.8b, WI-1195). */
export const opStartVolumeRemovePrepare = (args: VolumeRemoveForm) =>
  call<OpId>('op_start_volume_remove_prepare', { args });
/** Prepare a SealedSecret sealing operation on the named target (D.8c, WI-1196). */
export const opStartSecretSealPrepare = (args: SecretSealForm) =>
  call<OpId>('op_start_secret_seal_prepare', { args });
/** Prepare a SealedSecret removal on the named target (D.8c, WI-1196). */
export const opStartSecretRemovePrepare = (args: SecretRemoveForm) =>
  call<OpId>('op_start_secret_remove_prepare', { args });
/** Prepare adding a SourceCredential with client-side sealed material (D.8d, WI-1197). */
export const opStartRepoCredsAddPrepare = (args: RepoCredsAddForm, token: string) =>
  call<OpId>('op_start_repo_creds_add_prepare', { args, token });
/** Prepare rotating a SourceCredential's sealed material in place (D.8d, WI-1197). */
export const opStartRepoCredsRotatePrepare = (args: RepoCredsRotateForm, token: string) =>
  call<OpId>('op_start_repo_creds_rotate_prepare', { args, token });
/** Prepare removing a SourceCredential and its sealed material (D.8d, WI-1197). */
export const opStartRepoCredsRemovePrepare = (args: RepoCredsRemoveForm) =>
  call<OpId>('op_start_repo_creds_remove_prepare', { args });
/** Prepare registering an apex domain on the PlatformStack Gateway (D.9, WI-1200). */
export const opStartDomainAddPrepare = (args: DomainAddForm) =>
  call<OpId>('op_start_domain_add_prepare', { args });
/** Prepare removing a registered domain from the PlatformStack Gateway (D.9, WI-1200). */
export const opStartDomainRemovePrepare = (args: DomainRemoveForm) =>
  call<OpId>('op_start_domain_remove_prepare', { args });
/** Prepare importing or replacing a TLS Secret with zeroized key handling (D.9, WI-1200). */
export const opStartCertImportPrepare = (args: CertImportForm, certPem: string, keyPem: string) =>
  call<OpId>('op_start_cert_import_prepare', { args, certPem, keyPem });
/** Prepare toggling the Cloudflare origin firewall rule set (D.9, WI-1200). */
export const opStartFirewallTogglePrepare = (args: FirewallToggleForm) =>
  call<OpId>('op_start_firewall_toggle_prepare', { args });
/** Prepare updating the platform egress profile (D.9, WI-1200). */
export const opStartEgressSetPrepare = (args: EgressSetForm) =>
  call<OpId>('op_start_egress_set_prepare', { args });
/** Trigger an upstream chart index recheck on PlatformStack/default (D.10, WI-1203). */
export const opStartPlatformRecheck = (args: PlatformRecheckArgs) =>
  call<OpId>('op_start_platform_recheck', { args });
/** Prepare pinning or auto-upgrading PlatformStack/default (D.10, WI-1203). */
export const opStartPlatformUpgradePrepare = (args: PlatformUpgradeForm) =>
  call<OpId>('op_start_platform_upgrade_prepare', { args });
/** Prepare freezing a platform component version (D.10, WI-1203). */
export const opStartPlatformFreezePrepare = (args: PlatformFreezeForm) =>
  call<OpId>('op_start_platform_freeze_prepare', { args });
/** Prepare removing a component pin override (D.10, WI-1203). */
export const opStartPlatformUnfreezePrepare = (args: PlatformUnfreezeForm) =>
  call<OpId>('op_start_platform_unfreeze_prepare', { args });
/** Prepare destructive platform rescue bootstrap (D.10, WI-1203). */
export const opStartPlatformRescuePrepare = (args: PlatformRescueForm) =>
  call<OpId>('op_start_platform_rescue_prepare', { args });
/** Prepare setting platform autoscale mode (D.10, WI-1203). */
export const opStartPlatformAutoscaleSetPrepare = (args: PlatformAutoscaleSetForm) =>
  call<OpId>('op_start_platform_autoscale_set_prepare', { args });
/** Prepare setting PlatformStack defaultEnvironment (D.10, WI-1203). */
export const opStartPlatformEnvSetPrepare = (args: PlatformEnvSetForm) =>
  call<OpId>('op_start_platform_env_set_prepare', { args });
/**
 * Inbound restic/S3 credential override (D.11, WI-1207). Passed outside generated form types
 * directly into Rust zeroized holders (`ZeroizedBackupCreds`) and never echoed by IPC.
 */
export interface BackupCredsParam {
  readonly passphrase: string | null;
  readonly s3AccessKeyId: string | null;
  readonly s3SecretAccessKey: string | null;
  readonly s3Region: string | null;
  readonly credentialFile: string | null;
}

/** Start listing restic backup snapshots (D.11, WI-1207). */
export const opStartBackupList = (args: BackupListForm, creds?: BackupCredsParam | null) =>
  call<OpId>('op_start_backup_list', { args, creds: creds ?? null });
/** Start inspecting a single restic backup snapshot (D.11, WI-1207). */
export const opStartBackupShow = (args: BackupShowForm, creds?: BackupCredsParam | null) =>
  call<OpId>('op_start_backup_show', { args, creds: creds ?? null });
/** Prepare enabling scheduled backups (D.11, WI-1207). */
export const opStartBackupEnablePrepare = (
  args: BackupEnableForm,
  creds?: BackupCredsParam | null,
) => call<OpId>('op_start_backup_enable_prepare', { args, creds: creds ?? null });
/** Prepare disabling scheduled backups (D.11, WI-1207). */
export const opStartBackupDisablePrepare = (args: BackupDisableForm) =>
  call<OpId>('op_start_backup_disable_prepare', { args });
/** Prepare updating one backup schedule/retention field (D.11, WI-1207). */
export const opStartBackupSetPrepare = (args: BackupSetForm) =>
  call<OpId>('op_start_backup_set_prepare', { args });
/** Prepare triggering an immediate scheduled backup run (D.11, WI-1207). */
export const opStartBackupRunPrepare = (args: BackupRunForm) =>
  call<OpId>('op_start_backup_run_prepare', { args });
/** Prepare creating an on-demand local or custom restic snapshot (D.11, WI-1207). */
export const opStartBackupCreatePrepare = (
  args: BackupCreateForm,
  creds?: BackupCredsParam | null,
) => call<OpId>('op_start_backup_create_prepare', { args, creds: creds ?? null });
/** Prepare exporting unencrypted manifests and data dumps (D.11, WI-1207). */
export const opStartBackupExportPrepare = (args: BackupExportForm) =>
  call<OpId>('op_start_backup_export_prepare', { args });
/** Prepare verifying repository integrity (D.11, WI-1207). */
export const opStartBackupCheckPrepare = (args: BackupCheckForm, creds?: BackupCredsParam | null) =>
  call<OpId>('op_start_backup_check_prepare', { args, creds: creds ?? null });
/** Prepare removing stale restic locks (D.11, WI-1207). */
export const opStartBackupUnlockPrepare = (
  args: BackupUnlockForm,
  creds?: BackupCredsParam | null,
) => call<OpId>('op_start_backup_unlock_prepare', { args, creds: creds ?? null });
/** Prepare destructive retention pruning (D.11, WI-1207). */
export const opStartBackupPrunePrepare = (args: BackupPruneForm, creds?: BackupCredsParam | null) =>
  call<OpId>('op_start_backup_prune_prepare', { args, creds: creds ?? null });
/** Prepare destructive cluster or data-only restore (D.11, WI-1207). */
export const opStartBackupRestorePrepare = (
  args: BackupRestoreForm,
  creds?: BackupCredsParam | null,
) => call<OpId>('op_start_backup_restore_prepare', { args, creds: creds ?? null });

// D.12 (WI-440): Cluster & node lifecycle.

/** Read-only local metadata summary for a target's provisioning & cache state. */
export const targetAccessStatus = (args: TargetAccessForm) =>
  call<ClusterAccessStatus>('target_access_status', { args });
/** Prepare 3-phase provisioning & bootstrap (`up`). */
export const opStartLifecycleUpPrepare = (args: LifecycleUpForm) =>
  call<OpId>('op_start_lifecycle_up_prepare', { args });
/** Prepare Hetzner Cloud infrastructure reconciliation (`apply`). */
export const opStartLifecycleApplyPrepare = (args: LifecycleApplyForm) =>
  call<OpId>('op_start_lifecycle_apply_prepare', { args });
/** Prepare project-wide destructive Hetzner Cloud teardown (`destroy`). */
export const opStartLifecycleDestroyPrepare = (args: LifecycleDestroyForm) =>
  call<OpId>('op_start_lifecycle_destroy_prepare', { args });
/** Prepare rebuilding local state from live `apprafter=true` Hetzner resources (`import`). */
export const opStartLifecycleImportPrepare = (args: LifecycleImportForm) =>
  call<OpId>('op_start_lifecycle_import_prepare', { args });
/** Prepare 6-stage GitOps control-plane bootstrap (`cluster-bootstrap`). */
export const opStartLifecycleBootstrapPrepare = (args: LifecycleBootstrapForm) =>
  call<OpId>('op_start_lifecycle_bootstrap_prepare', { args });
/** Fetch or read cached kubeconfig and copy directly into Rust concealed clipboard. */
export const opStartLifecycleKubeconfig = (args: LifecycleKubeconfigForm) =>
  call<OpId>('op_start_lifecycle_kubeconfig', { args });
/** Fetch or read cached Argo CD admin password and copy directly into Rust concealed clipboard. */
export const opStartLifecycleArgocdCreds = (args: LifecycleArgocdCredsForm) =>
  call<OpId>('op_start_lifecycle_argocd_creds', { args });
/** Start loopback `kubectl port-forward` for Argo CD UI (`open argocd`). */
export const opStartLifecycleOpenArgocd = (args: LifecycleOpenArgocdForm) =>
  call<OpId>('op_start_lifecycle_open_argocd', { args });
/** Prepare node reservations & conditional NoSwap swap retrofit (`node prep`). */
export const opStartNodePrepPrepare = (args: NodePrepForm) =>
  call<OpId>('op_start_node_prep_prepare', { args });
/** Immediately clear any secret copied to AppRafter's concealed clipboard. */
export const clearSecretClipboard = () => call<void>('clear_secret_clipboard');
/**
 * The Add wizard's ONE shared runtime detection of the chosen folder beside
 * the shared registry's closed choices (D.6, WI-1089): what the folder's own
 * markers detected (slug, confidence, the marker that matched) beside every
 * preset the registry can render (slug and display, the picker's stable
 * order) and the closed `--needs` set — one answer, so the page's choices and
 * the detection cannot drift apart. Read-only filesystem facts about a
 * folder, never a cluster; `readId` names the ask's owner, as
 * `addSourceInspect`'s does. A folder that holds nothing detects the blank
 * fallback — planning it is `addScaffoldPrepare`'s typed refusal by name.
 */
export const addScaffoldSuggest = (folder: string, readId: ReadId) =>
  call<LocalScaffoldSuggestions>('add_scaffold_suggest', { folder, readId });
/**
 * Prepare the LOCAL Generate against ONE selected folder (D.6, WI-1089) and
 * HOLD it: the typed answer is `ready` — the held review (the exact
 * destination, the exact bytes, the reviewed `.gitignore` effect) beside the
 * held plan whose `plan.view.opId` the page confirms ONCE through
 * `opExecute` — or a typed refusal (`unknown_runtime`, or Core's own
 * `project_missing` / `manifest_exists` / …), decided before any plan exists
 * and nothing touched. Nothing is written before that confirmation, and a
 * lock, a cancel or a discard of the held id means no byte is ever written.
 * The arguments are exactly the page's wizard choices
 * (generated/LocalScaffoldArgs) plus the ask's owner `readId`; the manifest
 * body, the destination paths and the gitignore effect are never inputs —
 * Rust renders and binds them.
 */
export const addScaffoldPrepare = (args: LocalScaffoldArgs, readId: ReadId) =>
  call<LocalScaffoldPlanned>('add_scaffold_prepare', { args, readId });
/**
 * Prepare the STANDALONE scaffold against ONE explicitly chosen folder (D.6,
 * WI-1134) — the desktop twin of `apprafter app scaffold` — and HOLD it: the
 * typed answer is `ready` — the held review (the exact NEW bytes, the exact
 * destinations, the reviewed replacement's path and size, the reviewed legacy
 * module's relative paths, the reviewed `.gitignore` effect) beside the held
 * plan whose `plan.view.opId` the page confirms ONCE through `opExecute` —
 * or a typed refusal (`unknown_runtime`, or Core's own `project_missing` /
 * `manifest_exists` against a Create / `nothing_to_replace` against a
 * Replace / `legacy_module_symlink` / …), decided before any plan exists and
 * nothing touched. The caller's closed Create/Replace intent rides the
 * arguments (`generated/StandaloneScaffoldIntent`) and is never widened:
 * neither arm silently becomes the other. Nothing is written, removed or
 * cleaned before that confirmation, the execute's typed outcome — the
 * verified receipt (`generated/StandaloneScaffoldOutcome`), the truthful
 * `writtenButUnverified` partial, or the stale-review refusal that preserves
 * what it found — crosses whole as the operation's result, and a lock, a
 * cancel or a discard of the held id means nothing is ever touched. The
 * arguments are exactly the page's choices
 * (generated/StandaloneScaffoldArgs) plus the ask's owner `readId`; the
 * manifest body, the destination paths, the replacement's facts and the
 * gitignore effect are never inputs — Rust renders and binds them, and no
 * old-file bytes, identities or digests ever cross.
 */
export const scaffoldPrepare = (args: StandaloneScaffoldArgs, readId: ReadId) =>
  call<StandaloneScaffoldPlanned>('scaffold_prepare', { args, readId });
/** The notifier's own state and one pulse per target it knows about. */
export const notifierInfo = () => call<NotifierInfo>('notifier_info');
/** Enable or disable one notifier target; the page hears `pulse-changed` on the real change. */
export const notifierSetTarget = (target: string, enabled: boolean) =>
  call<void>('notifier_set_target', { target, enabled });
/** The whole inbox, read entries included; takes no target or filter argument. */
export const inboxList = () => call<InboxItem[]>('inbox_list');
/** Mark the named entries read or unread; ids are the store's own opaque strings. */
export const inboxMark = (ids: InboxId[], read: boolean) => call<void>('inbox_mark', { ids, read });
/** Mark every retained entry read; takes no target argument. */
export const inboxMarkAllRead = () => call<void>('inbox_mark_all_read');

// The tray (WI-951). The read answers the cache only — no probe — and the
// reply answers once the one acknowledged write actually settled: a failed
// save is the retryable `settings_io` error, and a request that is no longer
// pending is refused with a codeless safe error. `tray-changed` says when to
// re-read.

/** The tray's cached state: the capability and the pending first-close request, if any. */
export const trayInfo = () => call<TrayInfo>('tray_info');
/**
 * The user's answer to a first-close notice: `'continue'` asks close-to-tray
 * (Rust re-probes before hiding), `'cancel'` takes the close back. The
 * `requestId` is the native answer's own; a stale or unknown one is refused.
 */
export const trayNoticeReply = (requestId: number, choice: TrayNoticeChoice) =>
  call<void>('tray_notice_reply', { requestId, choice });

// The readiness handshake (WI-953): the native shell mints the ONE current
// registration (prepare), the mounted, listening, renderable consumer
// announces itself (ready), and the episode is retired (revoke). MAIN-only
// commands, answered while locked; a stale or foreign registration is
// refused without mutation and never alters a successor.

/** The shell's fresh readiness registration: the opaque native-minted id. */
export const trayNoticePrepare = () => call<TrayNoticeRegistration>('tray_notice_prepare');
/** Announce the mounted consumer ready for its registration. */
export const trayNoticeReady = (registration: number) =>
  call<void>('tray_notice_ready', { registration });
/** Retire a registration's readiness episode (idempotent, stale-safe). */
export const trayNoticeRevoke = (registration: number) =>
  call<void>('tray_notice_revoke', { registration });

// The foreground notification authorization (WI-993). MAIN-only commands
// for the UNLOCKED window: the lock refuses both while it holds. The read
// is the honest, non-prompting record of what the OS allows — it never
// asks. Only the explicit ask may prompt the OS, and only then when the
// app's own facts allow it (the unlocked, visible main window, the
// current `osNotify` preference on, the platform route eligible, the
// state actually undetermined); every refusal answers the actual state
// with `asked: false`, and no failure ever becomes a grant.

/** What the OS records about this app's notification permission — read, never asked. */
export const noticePermissionRead = (): Promise<NoticePermission> =>
  call<NoticePermission>('notice_permission_read');
/**
 * One explicit ask: whether the OS prompt actually went out (`asked`), and
 * the honest state the OS records now. A refused ask answers `asked: false`
 * with the actual state it read instead.
 */
export const noticePermissionRequest = (): Promise<NoticePermissionOutcome> =>
  call<NoticePermissionOutcome>('notice_permission_request');
/**
 * The first-unlock introduction's once-per-installation offer (WI-997),
 * decided NATIVELY: `showIntroduction` is true only when THIS call
 * durably claimed the offer — every eligibility fact (route and bundle,
 * the visible unlocked MAIN window, the `osNotify` preference re-read
 * inside the store's writer lock, the OS record still `not_determined`)
 * held and the claim persisted — so the page may introduce once now.
 * `false` on any refusal or an already claimed installation: show
 * nothing. Persistence beside the app's own settings, never an
 * authorization fact: the honest state stays `noticePermissionRead`'s
 * answer, and a claim that errors is the error it is — the page stays
 * silent either way.
 */
export const noticePermissionIntroductionTake = (): Promise<NoticePermissionIntroduction> =>
  call<NoticePermissionIntroduction>('notice_permission_introduction_take');

/** Check GitHub Releases' `desktop-latest/latest.json` feed for a newer Desktop version. */
export const updateCheck = (): Promise<UpdateCheck> => call<UpdateCheck>('update_check');

/** Download, signature-verify, and install the confirmed Desktop release version. */
export const updateInstall = (args: UpdateInstallArgs): Promise<UpdateInstallResult> =>
  call<UpdateInstallResult>('update_install', { args });
